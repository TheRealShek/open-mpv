//! Video playback (FR-10.1): one `playbin3` pipeline rendering into a
//! `gtk4paintablesink`, whose `GdkPaintable` the viewer displays like
//! any other paintable.
//!
//! This is the resource-minimal path on this machine: preferred Intel QSV
//! decoders use the iGPU and frames reach GTK as dmabufs — no CPU pixel
//! copies. GStreamer is initialized lazily on the first video so
//! image-only sessions keep their cold-start and footprint (NFR-1.1,
//! NFR-2.1). The pipeline is reused across videos; `stop` drops it to
//! `Null`, freeing decoder state while an image is shown. Each startup prepares
//! the GTK sink in Ready on the main thread before playbin starts streaming.
//!
//! Private child modules own decoder policy, the focused playback model, and
//! window-facing track values. `FocusedPlayback` owns the complete active
//! session, including stream selection and sidecar recovery, while `Player`
//! remains the window-facing and GStreamer-effects adapter.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gstreamer as gst;
use gstreamer::prelude::*;

use gtk4::{gdk, glib};

mod decoder;
mod playback;
mod tracks;
use decoder::{
    DecoderFallback, lock_decoder_fallback, missing_subtitle_decoder, missing_video_decoder,
    prefer_intel_video_decoders, video_stream_summary,
};
pub(crate) use playback::PlaybackRateError;
use playback::{FocusedPlayback, ResumeAction, SeekRequest, issue_seek, same_rate};
#[allow(unused_imports)]
pub(crate) use tracks::AudioTrack;
pub(crate) use tracks::{
    AudioChoice, AudioSnapshot, SubtitleChoice, SubtitleSnapshot, SubtitleTrack, ValidatedSubtitle,
    matching_sidecar_cancellable,
};

const VOLUME_MAX: f64 = 1.5;
pub(crate) const PLAYBACK_RATES: &[f64] = &[0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
/// Pipeline happenings the window reacts to; delivered on the main loop.
pub(crate) enum Event {
    EndOfStream,
    Error(glib::Error),
    MissingVideoDecoder(String),
    SubtitleError(String),
    AudioChanged(AudioSnapshot),
    SubtitlesChanged(SubtitleSnapshot),
    PlaybackRateError(PlaybackRateError),
    StateError(PlayerError),
    SeekRefused,
    SeekTimedOut,
}

#[derive(Debug)]
pub(crate) enum PlayerError {
    Init(glib::Error),
    SinkUnavailable(glib::BoolError),
    PlaybinUnavailable(glib::BoolError),
    MissingBus,
    State {
        operation: &'static str,
        source: gst::StateChangeError,
    },
    SeekRefused,
    BusWatch(glib::BoolError),
    Uri {
        path: PathBuf,
        source: glib::Error,
    },
    Playback {
        path: PathBuf,
        source: gst::StateChangeError,
    },
    SubtitleFile {
        path: PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for PlayerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlayerError::Init(source) => write!(f, "GStreamer init failed: {source}"),
            PlayerError::SinkUnavailable(source) => {
                write!(f, "gtk4paintablesink unavailable: {source}")
            }
            PlayerError::PlaybinUnavailable(source) => {
                write!(f, "playbin3 unavailable: {source}")
            }
            PlayerError::MissingBus => f.write_str("playbin has no bus"),
            PlayerError::State { operation, source } => write!(f, "cannot {operation}: {source}"),
            PlayerError::SeekRefused => f.write_str("restart seek was refused"),
            PlayerError::BusWatch(source) => write!(f, "cannot watch pipeline bus: {source}"),
            PlayerError::Uri { path, source } => {
                write!(f, "cannot build uri for {}: {source}", path.display())
            }
            PlayerError::Playback { path, source } => {
                write!(f, "cannot start playback of {}: {source}", path.display())
            }
            PlayerError::SubtitleFile { path, source } => {
                write!(f, "cannot read subtitle {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for PlayerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PlayerError::Init(source) | PlayerError::Uri { source, .. } => Some(source),
            PlayerError::SinkUnavailable(source)
            | PlayerError::PlaybinUnavailable(source)
            | PlayerError::BusWatch(source) => Some(source),
            PlayerError::Playback { source, .. } | PlayerError::State { source, .. } => {
                Some(source)
            }
            PlayerError::SubtitleFile { source, .. } => Some(source),
            PlayerError::MissingBus | PlayerError::SeekRefused => None,
        }
    }
}

pub(crate) struct Player {
    playbin: gst::Element,
    seek_target: gst::Element,
    paintable: gdk::Paintable,
    playback: Rc<RefCell<FocusedPlayback>>,
    pitch_preserving: bool,
    subtitles_default_on: Cell<bool>,
    decoder_fallback: Arc<Mutex<DecoderFallback>>,
    /// Keeps the bus watch alive; dropping it detaches the watch.
    _bus_watch: gst::bus::BusWatchGuard,
    on_event: Rc<dyn Fn(Event)>,
    seek_watch: Option<glib::SourceId>,
}

/// Transient recovery point captured before releasing a video for Trash.
#[derive(Clone, Debug)]
pub struct PlaybackRecovery {
    position: f64,
    rate: f64,
    playing: bool,
    subtitle: Option<PathBuf>,
}

impl Player {
    /// Build the pipeline. `on_event` fires on the GTK main loop.
    pub(crate) fn new(on_event: impl Fn(Event) + 'static) -> Result<Player, PlayerError> {
        gst::init().map_err(PlayerError::Init)?;
        prefer_intel_video_decoders();
        let on_event: Rc<dyn Fn(Event)> = Rc::new(on_event);
        let sink = gst::ElementFactory::make("gtk4paintablesink")
            .build()
            .map_err(PlayerError::SinkUnavailable)?;
        // The sink's paintable must be pulled from the main thread.
        let paintable = sink.property::<gdk::Paintable>("paintable");
        let playbin = gst::ElementFactory::make("playbin3")
            .property("video-sink", &sink)
            .build()
            .map_err(PlayerError::PlaybinUnavailable)?;
        // Player construction is already the lazy GStreamer boundary. Keep
        // image-only startup untouched, and make non-1x playback unavailable
        // rather than changing voice pitch when the Fedora Good plug-ins are
        // missing.
        let pitch_preserving = match gst::ElementFactory::make("scaletempo").build() {
            Ok(filter) => {
                playbin.set_property("audio-filter", &filter);
                crate::applog!("player: pitch-preserving scaletempo enabled");
                true
            }
            Err(error) => {
                crate::applog!("player: scaletempo unavailable: {error}");
                false
            }
        };

        let playback = Rc::new(RefCell::new(FocusedPlayback::default()));
        let decoder_fallback = Arc::new(Mutex::new(DecoderFallback::default()));
        playbin.connect_closure(
            "element-setup",
            false,
            glib::closure!(
                #[strong]
                decoder_fallback,
                move |_playbin: gst::Element, element: gst::Element| {
                    let Some(factory) = element.factory() else {
                        return;
                    };
                    if factory.name() == "avdec_h264" {
                        lock_decoder_fallback(&decoder_fallback).restore();
                    }
                    if factory.has_type(
                        gst::ElementFactoryType::DECODER | gst::ElementFactoryType::MEDIA_VIDEO,
                    ) {
                        let kind = if factory.has_type(gst::ElementFactoryType::HARDWARE) {
                            "hardware"
                        } else {
                            "software"
                        };
                        crate::applog!(
                            "player: selected decoder {}: {} ({kind}, rank {})",
                            factory.name(),
                            factory.longname(),
                            factory.rank()
                        );
                    }
                }
            ),
        );

        let bus = playbin.bus().ok_or(PlayerError::MissingBus)?;
        bus.set_sync_handler({
            let decoder_fallback = decoder_fallback.clone();
            move |_bus, msg| {
                if let gst::MessageView::StreamCollection(streams) = msg.view() {
                    let collection = streams.stream_collection();
                    for index in 0..collection.size() {
                        let Some(stream) = collection.stream(index) else {
                            continue;
                        };
                        if !stream.stream_type().contains(gst::StreamType::VIDEO) {
                            continue;
                        }
                        let Some(caps) = stream.caps() else {
                            continue;
                        };
                        if let Some(summary) = video_stream_summary(&caps) {
                            crate::applog!("player: video stream {summary}");
                        }
                        if let Some(fallback) =
                            lock_decoder_fallback(&decoder_fallback).bypass_qsv_h264(&caps)
                        {
                            crate::applog!(
                                "player: stream exceeds its H.264 level; bypassing qsvh264dec for {fallback}"
                            );
                            break;
                        }
                    }
                }
                gst::BusSyncReply::Pass
            }
        });
        let bus_watch = bus
            .add_watch_local({
                // The pipeline holds the bus, which holds this closure —
                // the guard below detaches the watch on drop, so the
                // cycle ends with the `Player`.
                let playbin = playbin.clone();
                let seek_target = sink.clone();
                let playback = playback.clone();
                let decoder_fallback = decoder_fallback.clone();
                let on_event = on_event.clone();
                move |_bus, msg| {
                    match msg.view() {
                        gst::MessageView::Eos(_) => {
                            let context = playback.borrow().context();
                            let playbin = playbin.clone();
                            let playback = playback.clone();
                            let on_event = on_event.clone();
                            glib::idle_add_local_once(move || {
                                let current = playback.borrow().error_is_current(&context);
                                if current {
                                    match change_playing(&playbin, &playback, false) {
                                        Ok(()) => {
                                            playback.borrow_mut().mark_ended();
                                            on_event(Event::EndOfStream);
                                        }
                                        Err(error) => on_event(Event::StateError(error)),
                                    }
                                }
                            });
                        }
                        gst::MessageView::Error(message) => {
                            crate::applog!(
                                "player: error from {:?}: {} ({:?})",
                                message.src().map(|source| source.path_string()),
                                message.error(),
                                message.debug()
                            );
                            lock_decoder_fallback(&decoder_fallback).restore();
                            let Some(error_context) = playback.borrow_mut().begin_error() else {
                                crate::applog!(
                                    "player: ignoring error queued behind pending recovery"
                                );
                                return glib::ControlFlow::Continue;
                            };
                            let error = message.error();
                            let playbin = playbin.clone();
                            let seek_target = seek_target.clone();
                            let playback = playback.clone();
                            let on_event = on_event.clone();
                            // Returning from the bus watch before changing
                            // state is mandatory: tearing a failed pipeline
                            // down from inside its Error callback can wait on
                            // the streaming thread that posted this message.
                            glib::idle_add_local_once(move || {
                                let still_current =
                                    playback.borrow().error_is_current(&error_context);
                                if !still_current {
                                    crate::applog!("player: stale pipeline error superseded");
                                    playback.borrow_mut().finish_error(&error_context);
                                    return;
                                }
                                let recovered =
                                    recover_without_external(&playbin, &seek_target, &playback);
                                playback.borrow_mut().finish_error(&error_context);
                                if recovered {
                                    on_event(Event::SubtitleError(error.to_string()));
                                } else {
                                    on_event(Event::Error(error));
                                }
                            });
                        }
                        gst::MessageView::Element(message) => {
                            let structure = message.structure();
                            if let Some(description) = structure.and_then(missing_video_decoder) {
                                crate::applog!("player: missing video decoder: {description}");
                                let context = playback.borrow().context();
                                let playback = playback.clone();
                                let on_event = on_event.clone();
                                glib::idle_add_local_once(move || {
                                    if playback.borrow().error_is_current(&context) {
                                        on_event(Event::MissingVideoDecoder(description));
                                    }
                                });
                            } else if let Some(description) =
                                structure.and_then(missing_subtitle_decoder)
                            {
                                crate::applog!("player: missing subtitle decoder: {description}");
                                on_event(Event::SubtitleError(format!(
                                    "subtitle decoder unavailable: {description}"
                                )));
                            }
                        }
                        gst::MessageView::AsyncDone(_) => {
                            finish_async(&playbin, &seek_target, &playback, &on_event);
                        }
                        gst::MessageView::StreamCollection(message) => {
                            let collection = message.stream_collection();
                            let update =
                                playback.borrow_mut().observe_stream_collection(collection);
                            crate::applog!(
                                "player: discovered {} audio and {} subtitle track(s)",
                                update.audio_count,
                                update.subtitle_count
                            );
                            if let Some(selection) = update.selection {
                                send_stream_selection(&playbin, &selection);
                            }
                            on_event(Event::AudioChanged(update.audio));
                            on_event(Event::SubtitlesChanged(update.subtitles));
                        }
                        gst::MessageView::StreamsSelected(message) => {
                            let selected = message
                                .streams()
                                .filter_map(|stream| stream.stream_id().map(|id| id.to_string()))
                                .collect();
                            let (audio, subtitles) =
                                playback.borrow_mut().observe_streams_selected(selected);
                            on_event(Event::AudioChanged(audio));
                            on_event(Event::SubtitlesChanged(subtitles));
                        }
                        gst::MessageView::DurationChanged(_) => {
                            playback.borrow_mut().invalidate_duration();
                        }
                        _ => {}
                    }
                    glib::ControlFlow::Continue
                }
            })
            .map_err(PlayerError::BusWatch)?;

        let seek_watch = glib::timeout_add_local(std::time::Duration::from_millis(100), {
            let playbin = playbin.clone();
            let playback = playback.clone();
            let on_event = on_event.clone();
            move || {
                expire_seek(&playbin, &playback, &on_event);
                glib::ControlFlow::Continue
            }
        });

        Ok(Player {
            playbin,
            seek_target: sink,
            paintable,
            playback,
            pitch_preserving,
            subtitles_default_on: Cell::new(true),
            decoder_fallback,
            _bus_watch: bus_watch,
            on_event,
            seek_watch: Some(seek_watch),
        })
    }

    pub(crate) fn paintable(&self) -> gdk::Paintable {
        self.paintable.clone()
    }

    /// Whether a media session survived setup or subtitle recovery.
    pub(crate) fn has_video(&self) -> bool {
        self.playback.borrow().current_video().is_some()
    }

    pub(crate) fn has_external_subtitle(&self) -> bool {
        self.playback.borrow().has_external_subtitle()
    }

    /// Start playing `path` from the beginning, replacing any current
    /// video, using the sidecar already discovered off GTK. The pipeline
    /// object is reused; only its state cycles.
    pub(crate) fn play(&self, path: &Path, subtitle: Option<PathBuf>) -> Result<(), PlayerError> {
        self.play_from(path, subtitle, None)
    }

    pub(crate) fn recovery_point(&self) -> Option<PlaybackRecovery> {
        let (resume_position, resuming, rate, playing, subtitle) = {
            let playback = self.playback.borrow();
            playback.current_video()?;
            let (position, rate, playing) = playback.resume_point();
            (
                position,
                playback.is_resuming(),
                if playback.is_resuming() {
                    rate
                } else {
                    playback.requested_rate()
                },
                if playback.is_resuming() {
                    playing
                } else {
                    playback.is_playing()
                },
                playback.external_subtitle().map(Path::to_path_buf),
            )
        };
        Some(PlaybackRecovery {
            position: if resuming {
                resume_position
            } else {
                self.progress().map_or_else(
                    || {
                        self.playbin
                            .query_position::<gst::ClockTime>()
                            .map_or(resume_position, gst::ClockTime::seconds_f64)
                    },
                    |(position, _)| position,
                )
            },
            rate,
            playing,
            subtitle,
        })
    }

    pub(crate) fn restore_playback(
        &self,
        path: &Path,
        recovery: &PlaybackRecovery,
    ) -> Result<(), PlayerError> {
        self.play_from(path, recovery.subtitle.clone(), Some(recovery))
    }

    fn play_from(
        &self,
        path: &Path,
        subtitle: Option<PathBuf>,
        recovery: Option<&PlaybackRecovery>,
    ) -> Result<(), PlayerError> {
        if let Some(subtitle) = subtitle.as_ref() {
            crate::applog!("player: matched subtitle {}", subtitle.display());
        }
        let uri = file_uri(path)?;
        let suburi = subtitle.as_deref().map(file_uri).transpose()?;
        self.teardown()?;
        lock_decoder_fallback(&self.decoder_fallback).restore();
        self.playback.borrow_mut().start_video(
            path,
            subtitle.clone(),
            self.subtitles_default_on.get(),
        );
        if let Some(recovery) = recovery {
            self.playback.borrow_mut().prepare_subtitle_rebuild(
                recovery.position,
                recovery.rate,
                recovery.playing,
                subtitle,
            );
            self.playback.borrow_mut().set_playing(recovery.playing);
        }
        configure_uris(&self.playbin, &uri, suburi.as_deref());
        start_pipeline_in_state(
            &self.playbin,
            &self.seek_target,
            if recovery.is_some() {
                gst::State::Paused
            } else {
                gst::State::Playing
            },
        )
        .map_err(|source| {
            lock_decoder_fallback(&self.decoder_fallback).restore();
            PlayerError::Playback {
                path: path.to_path_buf(),
                source,
            }
        })?;
        if recovery.is_none() {
            self.playback.borrow_mut().playback_started();
        }
        Ok(())
    }

    /// Drop to `Null`: stops playback and frees decoder state.
    pub(crate) fn stop(&self) -> Result<(), PlayerError> {
        let (_, current, _) = self.playbin.state(gst::ClockTime::ZERO);
        let result = self.teardown();
        self.forget_stream();
        result?;
        if current != gst::State::Null {
            crate::applog!("player: stopped, pipeline released");
        }
        Ok(())
    }

    fn teardown(&self) -> Result<(), PlayerError> {
        teardown_pipeline(&self.playbin, &self.seek_target).map_err(|source| {
            self.forget_stream();
            PlayerError::State {
                operation: "stop the previous video",
                source,
            }
        })
    }

    /// Drop everything that describes the outgoing stream so the next
    /// video never reports the previous one's duration or seek target.
    fn forget_stream(&self) {
        lock_decoder_fallback(&self.decoder_fallback).restore();
        self.playback
            .borrow_mut()
            .reset(self.subtitles_default_on.get());
    }

    /// Set the initial subtitle policy applied independently to every
    /// newly opened video (FR-8.2/10.7).
    pub(crate) fn set_subtitles_default(&self, enabled: bool) {
        self.subtitles_default_on.set(enabled);
        if self.playback.borrow().current_video().is_none() {
            self.playback.borrow_mut().set_default_subtitles(enabled);
        }
    }

    /// Attach a worker-validated local SRT/WebVTT file to the current video. `playbin3`
    /// consumes one external `suburi`, so a later drop replaces it. The
    /// pipeline is re-prerolled asynchronously and resumes at the same
    /// position and play/pause state (FR-10.7).
    pub(crate) fn attach_subtitle(&self, subtitle: &ValidatedSubtitle) -> Result<(), PlayerError> {
        let path = subtitle.path();
        let video = self
            .playback
            .borrow()
            .current_video()
            .map(Path::to_path_buf)
            .ok_or_else(|| PlayerError::SubtitleFile {
                path: path.to_path_buf(),
                source: io::Error::new(io::ErrorKind::InvalidInput, "no video is playing"),
            })?;
        let already_attached = self.playback.borrow().external_subtitle() == Some(path);
        if already_attached {
            crate::applog!(
                "player: subtitle {} already attached; selecting existing track",
                path.display()
            );
            if !self.choose_subtitle(SubtitleChoice::Automatic) {
                self.playback.borrow_mut().reset_subtitle_choice();
            }
            return Ok(());
        }
        let uri = file_uri(&video)?;
        let suburi = file_uri(path)?;
        let position = self.progress().map_or_else(
            || {
                self.playbin
                    .query_position::<gst::ClockTime>()
                    .map_or(0.0, gst::ClockTime::seconds_f64)
            },
            |(position, _)| position,
        );
        let play_after_seek = self.is_playing();
        let rate = self.playback_rate();

        crate::applog!(
            "player: replacing external subtitle at {position:.1}s ({})",
            if play_after_seek { "playing" } else { "paused" }
        );
        // A full teardown matters here. READY can retain the old playsink
        // pads, so the new text pad may reach it before the replacement
        // video pad and fail with "Have text pad but no video pad".
        self.teardown()?;
        crate::applog!("player: subtitle rebuild reached null");
        lock_decoder_fallback(&self.decoder_fallback).restore();
        self.playback.borrow_mut().prepare_subtitle_rebuild(
            position,
            rate,
            play_after_seek,
            Some(path.to_path_buf()),
        );
        configure_uris(&self.playbin, &uri, Some(&suburi));
        crate::applog!("player: attached subtitle {}", path.display());
        if let Err(source) = start_pipeline(&self.playbin, &self.seek_target) {
            self.playback.borrow_mut().cancel_resume();
            if !recover_without_external(&self.playbin, &self.seek_target, &self.playback)
                && let Err(error) = self.stop()
            {
                eprintln!("kina: subtitle recovery cleanup: {error}");
            }
            return Err(PlayerError::Playback {
                path: video,
                source,
            });
        }
        Ok(())
    }

    pub(crate) fn subtitle_snapshot(&self) -> SubtitleSnapshot {
        self.playback.borrow().subtitle_snapshot()
    }

    pub(crate) fn audio_snapshot(&self) -> AudioSnapshot {
        self.playback.borrow().audio_snapshot()
    }

    pub(crate) fn choose_audio(&self, choice: AudioChoice) -> bool {
        let Some(selection) = self.playback.borrow().requested_audio_choice(&choice) else {
            return false;
        };
        let sent = send_stream_selection(&self.playbin, &selection);
        if sent {
            crate::applog!("player: audio selection {}", choice.action_target());
            self.playback.borrow_mut().set_audio_choice(choice);
        }
        sent
    }

    pub(crate) fn choose_subtitle(&self, choice: SubtitleChoice) -> bool {
        let Some(selection) = self.playback.borrow().requested_subtitle_choice(&choice) else {
            return false;
        };
        let sent = send_stream_selection(&self.playbin, &selection);
        if sent {
            crate::applog!("player: subtitle selection {}", choice.action_target());
            self.playback.borrow_mut().set_subtitle_choice(choice);
        }
        sent
    }

    pub(crate) fn toggle_subtitles(&self) -> SubtitleSnapshot {
        let Some(choice) = self.playback.borrow().subtitle_toggle_choice() else {
            return self.subtitle_snapshot();
        };
        self.choose_subtitle(choice);
        self.subtitle_snapshot()
    }

    pub(crate) fn cycle_subtitles(&self) -> SubtitleSnapshot {
        let Some(choice) = self.playback.borrow().subtitle_cycle_choice() else {
            return self.subtitle_snapshot();
        };
        self.choose_subtitle(choice);
        self.subtitle_snapshot()
    }

    /// True when playback is running or the user has asked it to run.
    pub(crate) fn is_playing(&self) -> bool {
        self.playback.borrow().is_playing()
    }

    pub(crate) fn is_muted(&self) -> bool {
        self.playbin.property::<bool>("mute")
    }

    /// Toggle pause; only report the requested state after acceptance.
    pub(crate) fn toggle_pause(&self) -> Result<bool, PlayerError> {
        if self.playback.borrow().is_ended() {
            self.rewind()?;
            return Ok(true);
        }
        let playing = !self.is_playing();
        change_playing(&self.playbin, &self.playback, playing)?;
        Ok(playing)
    }

    /// Position and duration in seconds, once the pipeline knows them.
    /// While a seek is in flight the position is its target, so the UI
    /// tracks the user instead of the pipeline's catch-up.
    pub(crate) fn progress(&self) -> Option<(f64, f64)> {
        let duration = self.duration()?;
        let playback = self.playback.borrow();
        let position = match playback.pending_seek_position() {
            Some(position) => position,
            None if playback.is_ended() => duration,
            None => self
                .playbin
                .query_position::<gst::ClockTime>()?
                .seconds_f64(),
        };
        Some((position.clamp(0.0, duration), duration))
    }

    /// Stream duration in seconds, cached once the demuxer reports it.
    pub(crate) fn duration(&self) -> Option<f64> {
        if let Some(duration) = self.playback.borrow().cached_duration() {
            return Some(duration);
        }
        let duration = self
            .playbin
            .query_duration::<gst::ClockTime>()?
            .seconds_f64();
        if duration <= 0.0 {
            return None;
        }
        self.playback.borrow_mut().cache_duration(duration);
        Some(duration)
    }

    /// Seek by `delta` seconds, clamped to the stream. Deltas stack: they
    /// are measured from the pending target, so hammering the seek key
    /// moves the full distance instead of repeating one 5-second jump.
    pub(crate) fn seek_by(&self, delta: f64) {
        expire_seek(&self.playbin, &self.playback, &self.on_event);
        let Some((position, duration)) = self.progress() else {
            return;
        };
        self.seek_to((position + delta).clamp(0.0, duration));
    }

    /// Seek to `fraction` (0..1) of the duration.
    pub(crate) fn seek_fraction(&self, fraction: f64) {
        expire_seek(&self.playbin, &self.playback, &self.on_event);
        let Some(duration) = self.duration() else {
            return;
        };
        self.seek_to(duration * fraction.clamp(0.0, 1.0));
    }

    /// Keeps at most one seek in flight; a request that arrives during
    /// one supersedes any other waiting request (see `SeekState`).
    fn seek_to(&self, seconds: f64) {
        expire_seek(&self.playbin, &self.playback, &self.on_event);
        let request = SeekRequest::new(seconds, self.playback_rate());
        let issue_now = self.playback.borrow_mut().request_seek(request);
        if issue_now {
            issue_seek_with_feedback(&self.seek_target, &self.playback, request, &self.on_event);
        }
    }

    /// The requested playback rate, including a coalesced change waiting
    /// behind an accurate seek.
    pub(crate) fn playback_rate(&self) -> f64 {
        self.playback.borrow().requested_rate()
    }

    /// Change playback rate without moving the visible position. This uses
    /// the same bounded flushing-seek queue as scrubbing. GStreamer 1.28's
    /// playbin3/scaletempo path accepts an instant-rate request but leaves its
    /// audio segment unable to handle the next time-format seek, so that path
    /// is not compatible with the required seeking and looping behavior.
    pub(crate) fn set_playback_rate(&self, rate: f64) -> Result<f64, PlaybackRateError> {
        expire_seek(&self.playbin, &self.playback, &self.on_event);
        if !PLAYBACK_RATES
            .iter()
            .any(|candidate| same_rate(*candidate, rate))
        {
            return Err(PlaybackRateError::SeekRefused);
        }
        if same_rate(rate, self.playback_rate()) {
            return Ok(rate);
        }
        if !self.pitch_preserving && !same_rate(rate, 1.0) {
            return Err(PlaybackRateError::PitchFilterUnavailable);
        }

        let position = self
            .progress()
            .map(|(position, _)| position)
            .or_else(|| {
                self.playbin
                    .query_position::<gst::ClockTime>()
                    .map(gst::ClockTime::seconds_f64)
            })
            .ok_or(PlaybackRateError::PositionUnavailable)?;
        let request = SeekRequest::new(position, rate);
        let issue_now = self.playback.borrow_mut().request_seek(request);
        if !issue_now {
            return Ok(rate);
        }

        if issue_seek(&self.seek_target, &self.playback, request) {
            Ok(rate)
        } else {
            Err(PlaybackRateError::SeekRefused)
        }
    }

    /// Restart from the beginning (EOS loop, FR-10.3).
    pub(crate) fn rewind(&self) -> Result<(), PlayerError> {
        expire_seek(&self.playbin, &self.playback, &self.on_event);
        // EOS has stopped advancing, even if the pipeline still says Playing.
        self.playback.borrow_mut().set_playing(false);
        let request = SeekRequest::new(0.0, self.playback_rate());
        if !issue_seek(&self.seek_target, &self.playback, request) {
            return Err(PlayerError::SeekRefused);
        }
        change_playing(&self.playbin, &self.playback, true)
    }

    /// Current playback volume (0.0..=1.5).
    pub(crate) fn volume(&self) -> f64 {
        self.playbin
            .property::<f64>("volume")
            .clamp(0.0, VOLUME_MAX)
    }

    /// Set the starting volume from config (FR-8.2). The pipeline is
    /// reused across videos, so this only needs applying once.
    pub(crate) fn set_volume(&self, volume: f64) {
        let volume = volume.clamp(0.0, VOLUME_MAX);
        self.playbin.set_property("volume", volume);
        crate::applog!("player: volume {:.0}%", volume * 100.0);
    }

    /// Change volume by `delta`; returns the new volume (0..=1.5).
    pub(crate) fn add_volume(&self, delta: f64) -> f64 {
        let vol = (self.playbin.property::<f64>("volume") + delta).clamp(0.0, VOLUME_MAX);
        self.playbin.set_property("volume", vol);
        vol
    }

    /// Toggle mute; returns true when now muted.
    pub(crate) fn toggle_mute(&self) -> bool {
        let muted = !self.playbin.property::<bool>("mute");
        self.playbin.set_property("mute", muted);
        crate::applog!("player: mute {}", muted);
        muted
    }
}

fn finish_async(
    playbin: &gst::Element,
    seek_target: &gst::Element,
    playback: &Rc<RefCell<FocusedPlayback>>,
    on_event: &Rc<dyn Fn(Event)>,
) {
    // A late completion must not dispatch a queue that already expired.
    if expire_seek(playbin, playback, on_event) {
        return;
    }
    // Replacing an external sidecar rebuilds the
    // same URI, then restores position and
    // the former playback state without blocking the
    // GTK main loop (FR-10.7).
    let resume_action = playback.borrow_mut().observe_async_done();
    match resume_action {
        ResumeAction::Seek {
            position,
            rate,
            resume_playing,
        } => {
            let needs_seek =
                position > f64::EPSILON || !same_rate(rate, playback.borrow().accepted_rate());
            if !needs_seek || !issue_seek(seek_target, playback, SeekRequest::new(position, rate)) {
                playback.borrow_mut().cancel_resume();
                finish_resume(playbin, playback, on_event, resume_playing);
                if needs_seek {
                    report_seek_refusal(playback, SeekRequest::new(position, rate), on_event);
                }
            }
            return;
        }
        ResumeAction::Finish { resume_playing } => {
            finish_resume(playbin, playback, on_event, resume_playing);
        }
        ResumeAction::None => {}
    }

    // The seek landed: real positions are truthful
    // again, and the newest scrub position that piled
    // up behind it can go out now.
    let next = { playback.borrow_mut().finish_seek() };
    if let Some(request) = next {
        issue_seek_with_feedback(seek_target, playback, request, on_event);
    }
}

/// Report after releasing the model borrow: UI callbacks query progress and rate.
fn report_seek_refusal(
    playback: &RefCell<FocusedPlayback>,
    request: SeekRequest,
    on_event: &Rc<dyn Fn(Event)>,
) {
    let rate_change = !same_rate(request.rate(), playback.borrow().accepted_rate());
    if rate_change {
        on_event(Event::PlaybackRateError(PlaybackRateError::SeekRefused));
    } else {
        on_event(Event::SeekRefused);
    }
}

fn issue_seek_with_feedback(
    seek_target: &gst::Element,
    playback: &RefCell<FocusedPlayback>,
    request: SeekRequest,
    on_event: &Rc<dyn Fn(Event)>,
) {
    if !issue_seek(seek_target, playback, request) {
        report_seek_refusal(playback, request, on_event);
    }
}

fn expire_seek(
    playbin: &gst::Element,
    playback: &Rc<RefCell<FocusedPlayback>>,
    on_event: &Rc<dyn Fn(Event)>,
) -> bool {
    let expired = playback.borrow_mut().expire_seek();
    if !expired {
        return false;
    }
    crate::applog!("player: seek completion timed out; discarding pending targets");
    // A subtitle rebuild may also be waiting for this seek before resuming.
    let resume_action = playback.borrow_mut().observe_async_done();
    if let ResumeAction::Finish { resume_playing } = resume_action {
        finish_resume(playbin, playback, on_event, resume_playing);
    }
    on_event(Event::SeekTimedOut);
    true
}

fn finish_resume(
    playbin: &gst::Element,
    playback: &Rc<RefCell<FocusedPlayback>>,
    on_event: &Rc<dyn Fn(Event)>,
    playing: bool,
) {
    if let Err(error) = change_playing(playbin, playback, playing) {
        let context = playback.borrow().context();
        let playback = playback.clone();
        let on_event = on_event.clone();
        // Let the bus callback return before the window tears down the pipeline.
        glib::idle_add_local_once(move || {
            if playback.borrow().error_is_current(&context) {
                on_event(Event::StateError(error));
            }
        });
    }
}

/// All transport and subtitle-resume state requests commit through this boundary.
fn change_playing(
    playbin: &gst::Element,
    playback: &RefCell<FocusedPlayback>,
    playing: bool,
) -> Result<(), PlayerError> {
    let target = if playing {
        gst::State::Playing
    } else {
        gst::State::Paused
    };
    playbin
        .set_state(target)
        .map_err(|source| PlayerError::State {
            operation: if playing {
                "resume playback"
            } else {
                "pause playback"
            },
            source,
        })?;
    playback.borrow_mut().set_playing(playing);
    Ok(())
}

fn file_uri(path: &Path) -> Result<String, PlayerError> {
    glib::filename_to_uri(path, None)
        .map(String::from)
        .map_err(|source| PlayerError::Uri {
            path: path.to_path_buf(),
            source,
        })
}

/// `uri` and `suburi` are "next media" properties on playbin3. Clear both
/// before reusing the same pipeline so replaying identical paths is still a
/// fresh pair rather than a stale subtitle source attached to new video pads.
fn configure_uris(playbin: &gst::Element, uri: &str, suburi: Option<&str>) {
    playbin.set_property("suburi", Option::<&str>::None);
    playbin.set_property("uri", uri);
    playbin.set_property("suburi", suburi);
}

fn send_stream_selection(playbin: &gst::Element, selected: &[String]) -> bool {
    if selected.is_empty() {
        return false;
    }
    let event = gst::event::SelectStreams::new(selected.iter().map(String::as_str));
    playbin.send_event(event)
}

/// Run the GTK sink's Null → Ready setup on GTK before playbin can do it
/// from a streaming thread holding the playsink lock. Otherwise transport
/// queries on GTK can wait for that lock while the sink waits for GTK.
/// Every start after teardown, including subtitle recovery, uses this boundary.
fn start_pipeline(
    playbin: &gst::Element,
    sink: &gst::Element,
) -> Result<(), gst::StateChangeError> {
    start_pipeline_in_state(playbin, sink, gst::State::Playing)
}

fn start_pipeline_in_state(
    playbin: &gst::Element,
    sink: &gst::Element,
    state: gst::State,
) -> Result<(), gst::StateChangeError> {
    let result = sink
        .set_state(gst::State::Ready)
        .and_then(|_| playbin.set_state(state));
    if let Err(source) = result {
        if let Err(error) = teardown_pipeline(playbin, sink) {
            eprintln!("kina: failed playback startup cleanup: {error}");
        }
        return Err(source);
    }
    Ok(())
}

/// Wait for the downward transition before reusing `uri`/`suburi`. Although
/// `set_state(Null)` usually completes synchronously, playbin3 can still be
/// removing its old text/video pads; immediately setting the same pair again
/// then intermittently connects text to playsink before video (FR-10.7).
fn teardown_pipeline(
    playbin: &gst::Element,
    sink: &gst::Element,
) -> Result<(), gst::StateChangeError> {
    // GstPipeline flushes its bus while entering Null, so ordinary bus
    // observations from the outgoing URI cannot cross this completed
    // boundary. The error callbacks explicitly deferred to GLib idle carry a
    // FocusedPlayback generation because they have already left the bus.
    playbin.set_state(gst::State::Null)?;
    let (transition, current, pending) = playbin.state(gst::ClockTime::from_seconds(1));
    transition?;
    if current == gst::State::Null && pending == gst::State::VoidPending {
        // Startup can fail before playbin adopts its explicitly prepared sink.
        sink.set_state(gst::State::Null)?;
        Ok(())
    } else {
        eprintln!("kina: pipeline teardown timed out: current={current:?}, pending={pending:?}");
        Err(gst::StateChangeError)
    }
}

/// If an external subtitle makes an otherwise-working pipeline fail, remove
/// only that auxiliary URI and asynchronously restore the video. The external
/// marker is cleared before retrying, so a genuine video failure on the retry
/// follows the normal fatal path instead of looping (FR-10.7).
fn recover_without_external(
    playbin: &gst::Element,
    sink: &gst::Element,
    playback: &RefCell<FocusedPlayback>,
) -> bool {
    if !playback.borrow().has_external_subtitle() {
        return false;
    }
    let Some(video) = playback.borrow().current_video().map(Path::to_path_buf) else {
        return false;
    };
    let uri = match file_uri(&video) {
        Ok(uri) => uri,
        Err(error) => {
            eprintln!("kina: subtitle recovery: {error}");
            return false;
        }
    };
    // Never query a failed pipeline here. Some sinks answer position/state
    // synchronously by waiting on the streaming thread that just errored.
    // Replacement already owns an exact resume point; an automatic sidecar
    // failing during initial playback safely falls back to the beginning.
    let (position, rate, play_after_seek) = playback.borrow().resume_point();

    crate::applog!("player: subtitle recovery tearing pipeline down");
    if let Err(error) = teardown_pipeline(playbin, sink) {
        playback.borrow_mut().reset(true);
        eprintln!(
            "kina: subtitle recovery for {} could not reach null: {error}",
            video.display()
        );
        return false;
    }
    playback
        .borrow_mut()
        .prepare_subtitle_rebuild(position, rate, play_after_seek, None);
    configure_uris(playbin, &uri, None);
    if let Err(error) = start_pipeline(playbin, sink) {
        playback.borrow_mut().cancel_resume();
        playback.borrow_mut().set_playing(false);
        eprintln!(
            "kina: subtitle recovery could not restart {}: {error}",
            video.display()
        );
        return false;
    }
    crate::applog!("player: external subtitle failed; restoring video without it");
    true
}

impl Drop for Player {
    fn drop(&mut self) {
        if let Some(source) = self.seek_watch.take() {
            source.remove();
        }
        // NFR-2.2: nothing keeps running once the window is gone.
        if let Err(error) = self.stop() {
            eprintln!("kina: player cleanup: {error}");
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
