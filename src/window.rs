//! Workspace/UI orchestration: displayed-media state, source operations,
//! overlays, and the single typed action layer every input goes through.
//! Private child modules own widget assembly, folder-monitor adaptation,
//! and the image-animation playback gate.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk4 as gtk;

use gtk::glib::clone;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::annotation::{MAX_SHAPES, Status as MarkupStatus, Tool as MarkupTool};
use crate::config::{self, Config, FitMode, SubtitleMode};
use crate::fileops;
use crate::folder::{Destination, FileSnapshot, Folder, Navigation, RemovalOutcome, SnapshotKind};
use crate::loader::{self, Decoded};
use crate::player::{
    self, AudioChoice, AudioSnapshot, PLAYBACK_RATES, Player, SubtitleChoice, SubtitleSnapshot,
    SubtitleTrack,
};
use crate::viewer::ImageView;

#[cfg(test)]
mod decode_tests;

mod action;
mod animation;
mod assembly;
mod error;
mod handoff;
mod idle;
mod monitor;
mod open;
mod operation;
use crate::folder::TargetOutcome as OpenOutcome;
use action::{Action, Command, Media, WorkspaceState};
use monitor::FsQueryVersions;
use open::{ScanJob, ScanQueue};
use operation::{Coordinator as OperationCoordinator, UndoDisposition, UndoEffect, UndoId};

const SEEK_STEP_SECONDS: f64 = 10.0;
const MAX_FORWARDED_KEYS: usize = 32;

/// Seek bar width when the window has room for it: wide enough that a
/// pixel is a usable unit of time (a ten-minute video scrubs in ~2 s
/// steps) without turning the compact control bar into a strip.
const SEEK_BAR_MAX_WIDTH: i32 = 320;
/// Floor for narrow windows; below this the bar stops being aimable.
const SEEK_BAR_MIN_WIDTH: i32 = 120;
/// Minimum window width where image controls keep Rotate Left inline.
const IMAGE_NARROW_WIDTH: i32 = 600;
/// Minimum window width where video keeps seek inline before wrapping it above.
const VIDEO_WRAP_WIDTH: i32 = 700;

/// Invisible resize border along the window edges. Frameless means no
/// client-side decorations, and the decorations are what normally carry
/// the resize handles — so the app draws its own border (FR-6.4).
const RESIZE_MARGIN: f64 = 8.0;

/// Consecutive undecodable files navigation will step over before it
/// gives up and shows the error. A folder of unreadable files must not
/// spin, and with wrap on it would otherwise loop forever.
const SKIP_BUDGET: u32 = 32;

/// How far one arrow-key press moves a zoomed image, in logical pixels.
const PAN_STEP: f64 = 64.0;

/// Why an image is being shown, which decides what a decode failure
/// means: a file the user opened explicitly shows its error, while one
/// merely stepped over on the way through a folder is skipped (FR-2.5).
#[derive(Clone, Copy)]
enum Direction {
    Previous,
    Next,
}

#[derive(Clone, Copy)]
enum Arrival {
    Direct,
    Refresh,
    Step { direction: Direction, budget: u32 },
}

enum DecodeTarget {
    Opening,
    Selected(u64, Arrival),
}

type DecodeResult = Result<(Rc<Decoded>, String), loader::DecodeError>;

struct Opening {
    path: PathBuf,
    result: Option<DecodeResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveBlockReason {
    Detached,
    UnsupportedMime,
    Svg,
    Animated,
    Video,
    NothingToSave,
}

/// The mutually exclusive states of the media area. Keeping the path,
/// decoded image and MIME type in one enum makes mismatched combinations
/// unrepresentable while the reusable video pipeline remains lazy.
enum MediaState {
    Empty,
    Loading {
        path: PathBuf,
        snapshot: Option<StaticSnapshot>,
    },
    Image {
        path: PathBuf,
        decoded: Rc<Decoded>,
        mime: String,
        detached: bool,
    },
    Video(PathBuf),
    Error(PathBuf),
}

/// The one static image still visible while a background reload is pending.
#[derive(Clone)]
struct StaticSnapshot {
    decoded: Rc<Decoded>,
    mime: String,
}

impl MediaState {
    fn static_snapshot(&self, source: &Path) -> Option<StaticSnapshot> {
        match self {
            Self::Image {
                path,
                decoded,
                mime,
                detached: false,
            } if path == source && matches!(&**decoded, Decoded::Static { .. }) => {
                Some(StaticSnapshot {
                    decoded: decoded.clone(),
                    mime: mime.clone(),
                })
            }
            Self::Loading { path, snapshot } if path == source => snapshot.clone(),
            _ => None,
        }
    }

    fn detached(&self) -> bool {
        matches!(self, Self::Image { detached: true, .. })
    }

    /// A retained snapshot and a loading destination have no actionable source.
    fn source_path(&self) -> Option<&Path> {
        if self.detached() || matches!(self, Self::Loading { .. }) {
            None
        } else {
            self.path()
        }
    }

    fn path(&self) -> Option<&Path> {
        match self {
            MediaState::Loading { path, .. }
            | MediaState::Image { path, .. }
            | MediaState::Video(path)
            | MediaState::Error(path) => Some(path),
            MediaState::Empty => None,
        }
    }
}

const TOAST_TIMEOUT: Duration = Duration::from_secs(5);
const FLASH_TIMEOUT: Duration = Duration::from_millis(1200);
const LOADING_DELAY: Duration = Duration::from_millis(200);
const SVG_DEBOUNCE: Duration = Duration::from_millis(200);

struct SvgRequest {
    decoded: Rc<Decoded>,
    generation: u64,
    width: u32,
    height: u32,
}

#[derive(Clone)]
struct SubtitleRequest {
    path: PathBuf,
    video: PathBuf,
    generation: u64,
}

impl SubtitleRequest {
    fn is_current(&self, generation: u64, video: Option<&Path>, shutting_down: bool) -> bool {
        !shutting_down && self.generation == generation && video == Some(self.video.as_path())
    }
}

pub(crate) struct App {
    pub win: gtk::ApplicationWindow,
    cfg: Config,
    view: ImageView,
    navigation: RefCell<Navigation>,
    monitor: RefCell<Option<gio::FileMonitor>>,
    fs_queries: RefCell<FsQueryVersions>,
    handoff: RefCell<Option<gio::Cancellable>>,
    fs_refresh_timer: TimerSlot,
    open_scans: RefCell<ScanQueue<PathBuf>>,
    sidecar_scans: RefCell<ScanQueue<Destination>>,
    subtitle_attachments: RefCell<ScanQueue<SubtitleRequest>>,
    media: RefCell<MediaState>,
    animation: RefCell<Option<Rc<animation::Playback>>>,
    animation_btn: gtk::Button,
    cache: loader::Cache,
    decodes: RefCell<loader::Scheduler<DecodeTarget>>,
    opening: RefCell<Option<Opening>>,
    editable_mimes: RefCell<Option<BTreeSet<String>>>,
    /// Created on the first video (lazy GStreamer init, NFR-1.1) and
    /// reused; `None` also while videos have never been opened.
    player: RefCell<Option<Rc<Player>>>,
    operations: RefCell<OperationCoordinator>,
    presented: Cell<bool>,
    // Widgets and timers.
    status_area: gtk::Box,
    status: gtk::Label,
    status_hint: gtk::Label,
    info_bar: gtk::MenuButton,
    info_separator: gtk::Separator,
    name_label: gtk::Label,
    pos_label: gtk::Label,
    metadata_box: gtk::Box,
    metadata_position_value: RefCell<Option<gtk::Label>>,
    metadata_request_id: Cell<u64>,
    metadata_cancellable: RefCell<Option<gio::Cancellable>>,
    prev_btn: gtk::Button,
    next_btn: gtk::Button,
    controls_stack: gtk::Stack,
    normal_controls: gtk::Box,
    photo_controls: gtk::Box,
    animation_separator: gtk::Separator,
    zoom_label: gtk::Label,
    rotate_ccw_btn: gtk::Button,
    rotation_revealer: gtk::Revealer,
    rotation_controls: gtk::Box,
    rotation_controls_separator: gtk::Separator,
    rotation_status_label: gtk::Label,
    reset_rotation_btn: gtk::Button,
    markup_separator: gtk::Separator,
    markup_btn: gtk::Button,
    markup_hint_revealer: gtk::Revealer,
    markup_hint: gtk::Label,
    markup_controls: gtk::Box,
    markup_controls_separator: gtk::Separator,
    markup_box_btn: gtk::ToggleButton,
    markup_arrow_btn: gtk::ToggleButton,
    transport: gtk::Box,
    video_top_row: gtk::Box,
    video_main_row: gtk::Box,
    seek_group: gtk::Box,
    play_btn: gtk::Button,
    mute_btn: gtk::Button,
    volume_scale: gtk::Scale,
    volume_value_label: gtk::Label,
    updating_volume_scale: Cell<bool>,
    speed_btn: gtk::MenuButton,
    speed_label: gtk::Label,
    speed_menu: gio::Menu,
    displayed_rate: Cell<f64>,
    speed_action: gio::SimpleAction,
    tracks_btn: gtk::MenuButton,
    tracks_menu: gio::Menu,
    overflow_menu: gio::Menu,
    narrow_image: Cell<bool>,
    narrow_video_seek_wrapped: Cell<bool>,
    narrow_video_speed_overflow: Cell<bool>,
    narrow_video_tracks_overflow: Cell<bool>,
    markup_context_menu: gio::Menu,
    audio_menu: gio::Menu,
    audio_context_menu: gio::Menu,
    audio_action: gio::SimpleAction,
    subtitle_menu: gio::Menu,
    subtitle_context_menu: gio::Menu,
    subtitle_action: gio::SimpleAction,
    save_btn: gtk::Button,
    fitted_for: Cell<Option<(i32, bool, bool)>>,
    /// The bottom control container (markup hint + pill bar).
    control_bar: gtk::Box,
    seek_bar: gtk::Scale,
    time_label: gtk::Label,
    // While scrubbing the thumb and the playback clock can disagree.
    clock_seconds: Cell<Option<(u64, u64)>>,
    seek_seconds: Cell<Option<(u64, u64)>>,
    /// Frame-clock tick driving the seek bar; installed only while the
    /// transport is on screen so a hidden overlay costs nothing (NFR-2.1).
    transport_tick: RefCell<Option<gtk::TickCallbackId>>,
    /// True while the pointer holds the seek bar: playback positions must
    /// not write the thumb back under the user's hand.
    scrubbing: Cell<bool>,
    /// True while the pointer rests on the overlay controls, which must
    /// not fade out from under it (FR-6.2).
    pointer_on_chrome: Cell<bool>,
    /// The always-visible empty/error actions also hold the cursor, but are
    /// tracked separately so hiding that state cannot leave the hold stuck.
    pointer_on_status: Cell<bool>,
    /// Count of currently open popovers/menus that own the interaction.
    open_menus: Cell<u32>,
    /// Last known pointer position, so the cursor can be re-decided when
    /// the overlay fades on a timer rather than on movement.
    pointer: Cell<(f64, f64)>,
    /// Session idle-inhibit cookie; `None` when nothing is held.
    inhibit_cookie: Cell<Option<NonZeroU32>>,
    wayland_idle: RefCell<Option<idle::WaylandIdle>>,
    idle_probe_running: Cell<bool>,
    /// Set before the window is allowed to close. GTK can retain this `App`
    /// through signal closures until process exit, so `Drop` is too late to
    /// own GStreamer shutdown (FR-6.7/NFR-2.2).
    shutting_down: Cell<bool>,
    /// True once the window has been sized from the media on screen. A
    /// video presents before its dimensions are known, so its sizing
    /// arrives late and must still be applied once (FR-6.6).
    sized_from_media: Cell<bool>,
    pending_media_size: Cell<Option<(f64, f64)>>,
    indicator: gtk::Label,
    toast_revealer: gtk::Revealer,
    toast_label: gtk::Label,
    toast_undo: gtk::Button,
    toast_undo_id: Cell<Option<UndoId>>,
    overlay: gtk::Overlay,
    help: OnceCell<gtk::ScrolledWindow>,
    help_previous_focus: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
    forwarded_key_targets: RefCell<BTreeMap<u32, glib::WeakRef<gtk::Widget>>>,
    chrome: Vec<gtk::Widget>,
    chrome_timer: TimerSlot,
    indicator_timer: TimerSlot,
    toast_timer: TimerSlot,
    undo_timer: TimerSlot,
    loading_timer: TimerSlot,
    svg_timer: TimerSlot,
    svg_renders: RefCell<ScanQueue<SvgRequest>>,
    markup_action: gio::SimpleAction,
    markup_box_action: gio::SimpleAction,
    markup_arrow_action: gio::SimpleAction,
    markup_copy_action: gio::SimpleAction,
    markup_clear_action: gio::SimpleAction,
    save_action: gio::SimpleAction,
    undo_action: gio::SimpleAction,
}

impl App {
    // ----- opening ------------------------------------------------------

    /// Entry point for CLI, desktop launch, single-instance forwards and
    /// drag-and-drop (FR-1).
    pub(crate) fn open_path(self: &Rc<Self>, path: &Path) {
        crate::applog!("open: {}", path.display());
        if self.shutting_down.get() {
            return;
        }
        if self.media.borrow().detached() {
            self.clear_media();
        }
        self.present_default();
        self.cancel_open_decode();
        let Some(job) = self.open_scans.borrow_mut().request(path.to_path_buf()) else {
            return;
        };
        let weak = Rc::downgrade(self);
        let sort = self.cfg.sort;
        glib::spawn_future_local(async move {
            let mut job = job;
            loop {
                let requested_path = job.request.clone();
                let result = Self::scan_open(&weak, job, sort).await;
                let Some(app) = weak.upgrade() else { return };
                let (current, next) = app.open_scans.borrow_mut().finish();
                if app.shutting_down.get() {
                    return;
                }
                if current {
                    match result {
                        Ok((outcome, unchanged)) => {
                            if !unchanged {
                                app.cancel_open_decode();
                                if let OpenOutcome::File { path, .. } = &outcome {
                                    app.cache.invalidate(path);
                                }
                            }
                            app.apply_open_outcome(outcome);
                        }
                        Err(error) => {
                            eprintln!("kina: folder scan worker panicked: {error:?}");
                            app.show_error(
                                &requested_path,
                                "Could not read the folder. Try opening it again.",
                            );
                        }
                    }
                }
                let Some(next) = next else { break };
                job = next;
            }
        });
    }

    fn apply_open_outcome(self: &Rc<Self>, outcome: OpenOutcome) {
        match outcome {
            OpenOutcome::Cancelled => {}
            OpenOutcome::NoParent { path } => {
                self.show_error(&path, "path has no parent directory");
            }
            OpenOutcome::Error { path, error } => {
                self.show_error(&path, &format!("cannot read directory: {error}"));
            }
            OpenOutcome::Folder { dir, folder } => {
                if !folder.is_empty() {
                    self.install_folder(folder);
                    self.show_index(0, Arrival::Direct);
                } else {
                    self.install_folder(folder);
                    self.show_error(&dir, "no supported media in this folder");
                }
            }
            OpenOutcome::File { path, folder } => {
                let opening = self.opening.take().filter(|opening| opening.path == path);
                if opening.is_some() {
                    // Preserve the validated job for promotion by show_destination.
                    self.set_folder(folder);
                } else {
                    self.install_folder(folder);
                }

                let idx = self.navigation.borrow().index_of(&path);
                let Some(destination) =
                    idx.and_then(|idx| self.navigation.borrow_mut().select(idx))
                else {
                    self.show_error(&path, &excluded_path_message(&path));
                    return;
                };
                if let Some(result) = opening.and_then(|opening| opening.result) {
                    match result {
                        Ok((decoded, mime)) => self.cache.put_foreground(path, decoded, mime),
                        Err(error) => {
                            self.set_current_name(Some(&path));
                            self.update_pos_label();
                            self.image_decode_failed(&path, &error, Arrival::Direct);
                            return;
                        }
                    }
                }
                self.show_destination(destination, Arrival::Direct);
            }
        }
    }

    fn choose_media_file(self: &Rc<Self>) {
        let filter = supported_media_filter();
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);

        let dialog = gtk::FileDialog::new();
        dialog.set_title("Open File");
        dialog.set_accept_label(Some("Open"));
        dialog.set_modal(true);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&filter));
        if let Some(folder) = self.dialog_initial_folder() {
            dialog.set_initial_folder(Some(&folder));
        }
        dialog.open(
            Some(&self.win),
            gio::Cancellable::NONE,
            clone!(
                #[strong(rename_to = app)]
                self,
                move |result| match result {
                    Ok(file) => match file.path() {
                        Some(path) if config::is_supported(&path) => app.open_path(&path),
                        Some(_) => app.show_toast("Only supported media files can be opened"),
                        None => app.show_toast("Only local media files can be opened"),
                    },
                    Err(error) if dialog_was_cancelled(&error) => {}
                    Err(error) => {
                        app.show_toast(&format!("Cannot open file chooser: {error}"))
                    }
                }
            ),
        );
    }

    fn choose_folder(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Open Folder");
        dialog.set_accept_label(Some("Open"));
        dialog.set_modal(true);
        if let Some(folder) = self.dialog_initial_folder() {
            dialog.set_initial_folder(Some(&folder));
        }
        dialog.select_folder(
            Some(&self.win),
            gio::Cancellable::NONE,
            clone!(
                #[strong(rename_to = app)]
                self,
                move |result| match result {
                    Ok(folder) => match folder.path() {
                        Some(path) => app.open_path(&path),
                        None => app.show_toast("Only local folders can be opened"),
                    },
                    Err(error) if dialog_was_cancelled(&error) => {}
                    Err(error) => {
                        app.show_toast(&format!("Cannot open folder chooser: {error}"))
                    }
                }
            ),
        );
    }

    /// Start from the current media's directory. With no current path the
    /// initial folder stays unset, leaving location memory to the portal.
    fn dialog_initial_folder(&self) -> Option<gio::File> {
        let current = self.current_path();
        dialog_initial_folder_path(current.as_deref()).map(gio::File::for_path)
    }

    fn install_folder(self: &Rc<Self>, folder: Folder) {
        self.opening.take();
        self.decodes.borrow_mut().cancel_all();
        self.set_folder(folder);
    }

    fn set_folder(self: &Rc<Self>, folder: Folder) {
        self.fs_refresh_timer.cancel();
        self.sidecar_scans.borrow_mut().cancel_all();
        let len = folder.len();
        self.fs_queries.borrow_mut().cancel_all();
        let (directory, set) = {
            let mut navigation = self.navigation.borrow_mut();
            navigation.install(folder);
            (
                navigation.directory().map(Path::to_path_buf),
                navigation.set_id(),
            )
        };
        self.cache.retain_folder(directory.as_deref());
        let (Some(directory), Some(set)) = (directory, set) else {
            return;
        };
        crate::applog!("folder: {} with {} media files", directory.display(), len);
        let monitor = gio::File::for_path(&directory)
            .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE);
        let monitor = match monitor {
            Ok(monitor) => Some(monitor),
            Err(error) => {
                if !error.matches(gio::IOErrorEnum::Cancelled) {
                    eprintln!(
                        "kina: cannot monitor folder {}: {error}",
                        directory.display()
                    );
                }
                None
            }
        };
        if let Some(m) = &monitor {
            m.connect_changed(clone!(
                #[strong(rename_to = app)]
                self,
                move |_, file, other, event| app.on_fs_event(set, file, other, event)
            ));
        }
        // Dropping the previous monitor cancels it.
        *self.monitor.borrow_mut() = monitor;
    }

    /// Request activation only for startup and deliberate opens/activation.
    /// Async presentation updates may size the window but must never raise it.
    pub(crate) fn present_default(&self) {
        if !self.presented.get() {
            self.win.set_default_size(800, 600);
            self.presented.set(true);
        }
        self.win.present();
    }

    // ----- showing images ----------------------------------------------

    fn show_index(self: &Rc<Self>, idx: usize, arrival: Arrival) {
        let destination = self.navigation.borrow_mut().select(idx);
        if let Some(destination) = destination {
            self.show_destination(destination, arrival);
        } else if self.media.borrow().detached() {
            self.empty_state("No media left in this folder");
        }
    }

    fn show_destination(self: &Rc<Self>, destination: Destination, arrival: Arrival) {
        self.loading_timer.cancel();
        self.fs_refresh_timer.cancel();
        self.cancel_metadata_query(true);
        self.cancel_svg_renders();
        self.stop_animation();
        if self.view.cancel_markup() {
            self.update_cursor();
        }
        let was_video = self.is_video_showing();
        let idx = destination.index;
        let path = destination.path.clone();
        let generation = destination.generation;
        let snapshot = if matches!(arrival, Arrival::Refresh) {
            self.media.borrow().static_snapshot(&path)
        } else {
            None
        };
        let retaining_snapshot = snapshot.is_some();
        *self.media.borrow_mut() = MediaState::Loading {
            path: path.clone(),
            snapshot,
        };
        self.cache.pin(&path);
        let cached = self.cache.get(&path);
        if cached.is_some() {
            self.set_current_name(Some(&path));
            self.update_pos_label();
        } else {
            // Clear any outgoing "Loading…" cue so the new destination gets
            // its own grace period.
            self.hide_status();
            self.update_control_mode();
            self.schedule_loading_cue(path.clone(), generation, retaining_snapshot);
        }
        // Stop any active video playback immediately so sound and frames
        // do not continue while loading or discovering sidecars.
        if was_video
            || self
                .player
                .borrow()
                .as_ref()
                .is_some_and(|player| player.has_video())
        {
            self.stop_video();
        }
        if config::is_video(&path) {
            self.schedule_video(destination);
            self.schedule_decodes(idx, arrival, None);
            return;
        }
        self.sidecar_scans.borrow_mut().cancel_all();

        let foreground = if let Some((decoded, mime)) = cached {
            crate::applog!("show: {} (cache hit)", path.display());
            self.apply_decoded(path, decoded, mime, generation);
            None
        } else {
            Some((path, DecodeTarget::Selected(generation, arrival)))
        };
        self.schedule_decodes(idx, arrival, foreground);
    }

    /// Delay loading feedback so fast transitions neither flash "Loading…"
    /// nor pair the next filename with the previous image's pixels.
    fn schedule_loading_cue(
        self: &Rc<Self>,
        path: PathBuf,
        generation: u64,
        retaining_snapshot: bool,
    ) {
        reset_timer(
            &self.loading_timer,
            LOADING_DELAY,
            clone!(
                #[weak(rename_to = app)]
                self,
                move || {
                    if app.shutting_down.get()
                        || !app.navigation.borrow().is_current_generation(generation)
                    {
                        return;
                    }
                    let still_loading = matches!(
                        &*app.media.borrow(),
                        MediaState::Loading { path: current, .. } if current == &path
                    );
                    if !still_loading {
                        return;
                    }
                    if !retaining_snapshot {
                        app.view.clear();
                        app.set_current_name(Some(&path));
                        app.update_pos_label();
                    }
                    app.show_status("Loading…");
                    if app.info_bar.is_active() {
                        app.refresh_metadata_popover();
                    }
                }
            ),
        );
    }

    fn image_decode_failed(
        self: &Rc<Self>,
        path: &Path,
        error: &loader::DecodeError,
        arrival: Arrival,
    ) {
        eprintln!("kina: decode {}: {error}", path.display());
        self.on_decode_failed(
            path,
            &error::message(error, "Could not open the image."),
            arrival,
        );
    }

    /// A file did not decode. Stepping through a folder carries on in the
    /// direction of travel so one unreadable file is a hesitation rather
    /// than a wall; a file opened directly shows its error, so the user
    /// learns why nothing appeared (FR-2.5).
    fn on_decode_failed(self: &Rc<Self>, path: &Path, message: &str, arrival: Arrival) {
        let Arrival::Step { direction, budget } = arrival else {
            self.show_error(path, message);
            return;
        };
        let next = {
            let navigation = self.navigation.borrow();
            navigation
                .current_index()
                .and_then(|index| skip_target(&navigation, index, arrival, self.cfg.wrap))
        };
        match next {
            Some(next) => {
                crate::applog!("skip: {} ({message})", path.display());
                self.show_index(
                    next,
                    Arrival::Step {
                        direction,
                        budget: budget - 1,
                    },
                );
            }
            // Nowhere left to step, or the budget ran out.
            None => self.show_error(path, message),
        }
    }

    // ----- showing videos (FR-10) ---------------------------------------

    /// Lazily build the shared player; `Err` if the pipeline cannot be
    /// assembled (missing plugins) — a routine state, not a panic.
    fn player(self: &Rc<Self>) -> Result<Rc<Player>, player::PlayerError> {
        if let Some(p) = self.player.borrow().as_ref() {
            return Ok(p.clone());
        }
        let weak = Rc::downgrade(self);
        match Player::new(move |event| {
            if let Some(app) = weak.upgrade() {
                app.on_player_event(event);
            }
        }) {
            Ok(p) => {
                let p = Rc::new(p);
                p.set_volume(self.cfg.volume);
                p.set_subtitles_default(self.cfg.subtitles == SubtitleMode::Auto);
                *self.player.borrow_mut() = Some(p.clone());
                Ok(p)
            }
            Err(e) => Err(e),
        }
    }

    fn schedule_video(self: &Rc<Self>, destination: Destination) {
        let Some(job) = self.sidecar_scans.borrow_mut().request(destination) else {
            return;
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let mut job = job;
            loop {
                let destination = job.request.clone();
                let result = gio::spawn_blocking(move || {
                    player::matching_sidecar_cancellable(&job.request.path, &job.cancelled)
                })
                .await;
                let Some(app) = weak.upgrade() else { return };
                let (current, next) = app.sidecar_scans.borrow_mut().finish();
                if app.shutting_down.get() {
                    return;
                }
                if current
                    && app
                        .navigation
                        .borrow()
                        .is_current_generation(destination.generation)
                {
                    let subtitle = match result {
                        Ok(subtitle) => subtitle,
                        Err(error) => {
                            eprintln!("kina: subtitle scan worker panicked: {error:?}");
                            app.show_toast(
                                "Could not look for local subtitles. You can add them manually.",
                            );
                            None
                        }
                    };
                    app.show_video(&destination.path, subtitle);
                }
                let Some(next) = next else { break };
                job = next;
            }
        });
    }

    fn show_video(self: &Rc<Self>, path: &Path, subtitle: Option<PathBuf>) {
        self.start_video(path, subtitle, None);
    }

    /// Start or restore playback and reconcile transport, media identity and focus.
    fn start_video(
        self: &Rc<Self>,
        path: &Path,
        subtitle: Option<PathBuf>,
        recovery: Option<&player::PlaybackRecovery>,
    ) {
        // Reuse the shared pipeline for ordinary video navigation. External
        // text pads are the exception: playbin3 can retain their playsink
        // ownership across Null and intermittently connect the next text pad
        // before video. A fresh pipeline keeps FR-10.7 deterministic without
        // moving GStreamer initialization onto image startup.
        let replace_player = self
            .player
            .borrow()
            .as_ref()
            .is_some_and(|player| player.has_external_subtitle() || subtitle.is_some());
        if replace_player
            && let Some(player) = self.player.borrow_mut().take()
            && let Err(error) = player.stop()
        {
            eprintln!("kina: replacing player: {error}");
        }
        let player = match self.player() {
            Ok(player) => player,
            Err(e) => {
                eprintln!("kina: play {}: {e}", path.display());
                self.show_error(path, &error::message(&e, "Could not play the video."));
                return;
            }
        };
        self.loading_timer.cancel();
        self.hide_status();
        self.set_current_name(Some(path));
        self.update_pos_label();
        self.view.show_live_paintable(player.paintable());
        let result = match recovery {
            Some(recovery) => player.restore_playback(path, recovery),
            None => player.play(path, subtitle),
        };
        if let Err(e) = result {
            eprintln!("kina: play {}: {e}", path.display());
            self.show_error(path, &error::message(&e, "Could not play the video."));
            return;
        }
        self.update_subtitles(player.subtitle_snapshot());
        self.update_audio(player.audio_snapshot());
        self.update_playback_rate(player.playback_rate());
        *self.media.borrow_mut() = MediaState::Video(path.to_path_buf());
        self.update_control_mode();
        if self.info_bar.is_active() {
            self.refresh_metadata_popover();
        }
        crate::applog!("play: {}", path.display());
        if player.is_playing() {
            self.start_idle_inhibition();
        } else {
            self.set_idle_inhibited(false);
        }
        self.update_save_enabled();
        self.fit_seek_bar();
        // Blank rather than carry the previous video's numbers over the
        // moment before this one's duration is known.
        self.seek_bar.set_value(0.0);
        self.update_seek_value_text(0.0);
        self.clock_seconds.set(None);
        self.time_label.set_text("");
        self.fitted_for.set(None);
        self.update_transport();
        if self.chrome_visible() {
            self.start_transport_tick();
        }
    }

    fn stop_video(&self) {
        self.subtitle_attachments.borrow_mut().cancel_all();
        let mut discard_player = self
            .player
            .borrow()
            .as_ref()
            .is_some_and(|player| player.has_external_subtitle());
        let snapshots = if let Some(p) = self.player.borrow().as_ref() {
            if let Err(error) = p.stop() {
                eprintln!("kina: stopping video: {error}");
                discard_player = true;
            }
            Some((p.audio_snapshot(), p.subtitle_snapshot()))
        } else {
            None
        };
        if let Some((audio, subtitles)) = snapshots {
            self.update_audio(audio);
            self.update_subtitles(subtitles);
        }
        if discard_player {
            self.player.borrow_mut().take();
        }
        self.set_idle_inhibited(false);
        // Hiding the bar mid-drag means no button release reaches it.
        self.scrubbing.set(false);
        self.stop_transport_tick();
    }

    /// Finish session-owned work before GTK destroys the last window.
    ///
    /// `App` participates in GTK signal cycles, so its `Player` is not
    /// guaranteed to drop before C library finalizers run. An active
    /// GStreamer streaming thread racing those finalizers aborts in GLib or
    /// a GPU driver. Close-request is the last deterministic point at which
    /// the GTK main loop, bus watch and pipeline are all still usable.
    fn shutdown(&self) {
        if self.shutting_down.replace(true) {
            return;
        }

        let started = std::time::Instant::now();
        crate::applog!("shutdown: started");

        // Invalidate every outstanding media result before releasing its
        // sources, then prevent monitors and timers from scheduling more UI
        // work while the close request proceeds.
        self.open_scans.borrow_mut().cancel_all();
        self.opening.take();
        self.subtitle_attachments.borrow_mut().cancel_all();
        self.sidecar_scans.borrow_mut().cancel_all();
        self.navigation.borrow_mut().supersede();
        self.decodes.borrow_mut().cancel_all();
        self.stop_animation();
        self.monitor.borrow_mut().take();
        self.fs_queries.borrow_mut().cancel_all();
        if let Some(handoff) = self.handoff.borrow().as_ref() {
            handoff.cancel();
        }
        self.fs_refresh_timer.cancel();
        self.cancel_metadata_query(true);
        self.chrome_timer.cancel();
        self.indicator_timer.cancel();
        self.toast_timer.cancel();
        self.undo_timer.cancel();
        self.loading_timer.cancel();
        self.cancel_svg_renders();
        self.stop_transport_tick();
        self.operations.borrow_mut().clear();
        self.set_idle_inhibited(false);
        self.wayland_idle.borrow_mut().take();
        self.view.clear();
        *self.media.borrow_mut() = MediaState::Empty;
        self.cache.retain_folder(None);

        // Taking the player also drops its bus-watch guard after stop reaches
        // Null, so no streaming callback can outlive process shutdown.
        if let Some(player) = self.player.borrow_mut().take()
            && let Err(error) = player.stop()
        {
            eprintln!("kina: shutdown player: {error}");
        }

        crate::applog!(
            "shutdown: complete in {:.1} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }

    fn attach_subtitle(self: &Rc<Self>, path: &Path) {
        if self.shutting_down.get() {
            return;
        }
        let video = match &*self.media.borrow() {
            MediaState::Video(video) => video.clone(),
            _ => {
                self.show_toast("Open a video before adding subtitles");
                return;
            }
        };
        let request = SubtitleRequest {
            path: path.to_path_buf(),
            video,
            generation: self.navigation.borrow().generation(),
        };
        let Some(job) = self.subtitle_attachments.borrow_mut().request(request) else {
            return;
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let mut job = job;
            loop {
                let request = job.request.clone();
                let result = job
                    .run(|request, cancelled| {
                        player::ValidatedSubtitle::open(&request.path, cancelled)
                    })
                    .await;
                let Some(app) = weak.upgrade() else { return };
                let (current, next) = app.subtitle_attachments.borrow_mut().finish();
                let video = match &*app.media.borrow() {
                    MediaState::Video(video) => Some(video.clone()),
                    _ => None,
                };
                if current
                    && request.is_current(
                        app.navigation.borrow().generation(),
                        video.as_deref(),
                        app.shutting_down.get(),
                    )
                {
                    match result {
                        Ok(Ok(subtitle)) => app.apply_subtitle(&subtitle),
                        Ok(Err(source)) => {
                            let error = player::PlayerError::SubtitleFile {
                                path: request.path,
                                source,
                            };
                            eprintln!("kina: {error}");
                            if matches!(&error, player::PlayerError::SubtitleFile { source, .. }
                                if source.kind() == std::io::ErrorKind::InvalidInput)
                            {
                                app.show_toast("Could not add the subtitles. Choose a regular SRT or WebVTT file.");
                            } else {
                                app.show_toast(&error::message(
                                    &error,
                                    "Could not add the subtitles.",
                                ));
                            }
                        }
                        Err(error) => {
                            eprintln!("kina: subtitle attachment worker panicked: {error:?}");
                            app.show_toast("Could not check the subtitle file. Try another file.");
                        }
                    }
                }
                if app.shutting_down.get() {
                    return;
                }
                let Some(next) = next else { break };
                job = next;
            }
        });
    }

    fn apply_subtitle(self: &Rc<Self>, subtitle: &player::ValidatedSubtitle) {
        let path = subtitle.path();
        let Some(player) = self.player.borrow().clone() else {
            self.show_toast("Video player is unavailable");
            return;
        };
        match player.attach_subtitle(subtitle) {
            Ok(()) => {
                self.update_subtitles(player.subtitle_snapshot());
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.flash(&format!("Subtitles: {name}"));
            }
            Err(error) => {
                eprintln!("kina: attaching subtitle {}: {error}", path.display());
                if !player.has_video() {
                    if let Some(video) = self.current_path() {
                        self.show_error(
                            &video,
                            "Playback stopped while adding subtitles. Try opening the video again.",
                        );
                    }
                } else {
                    // Recovery may have removed the failed sidecar and reset
                    // stream choices even though attaching it returned an error.
                    self.update_subtitles(player.subtitle_snapshot());
                    self.update_audio(player.audio_snapshot());
                    self.update_playback_rate(player.playback_rate());
                    if player.is_playing() {
                        self.start_idle_inhibition();
                    } else {
                        self.set_idle_inhibited(false);
                    }
                    self.show_toast(&error::message(&error, "Could not add the subtitles."));
                }
            }
        }
    }

    fn choose_external_subtitle(self: &Rc<Self>) {
        let video = match &*self.media.borrow() {
            MediaState::Video(path) => path.clone(),
            _ => {
                self.show_toast("Open a video before adding subtitles");
                return;
            }
        };
        let generation = self.navigation.borrow().generation();
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("SRT and WebVTT subtitles"));
        filter.add_suffix("srt");
        filter.add_suffix("vtt");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);

        let dialog = gtk::FileDialog::new();
        dialog.set_title("Add External Subtitle");
        dialog.set_accept_label(Some("Add Subtitle"));
        dialog.set_modal(true);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&filter));
        if let Some(parent) = video.parent() {
            dialog.set_initial_folder(Some(&gio::File::for_path(parent)));
        }
        dialog.open(
            Some(&self.win),
            gio::Cancellable::NONE,
            clone!(
                #[strong(rename_to = app)]
                self,
                move |result| match result {
                    Ok(file) => match file.path() {
                        Some(path) if config::is_subtitle(&path) => {
                            if app.shutting_down.get()
                                || !app.navigation.borrow().is_current_generation(generation)
                                || !app.is_video_showing()
                                || app.current_path().as_deref() != Some(video.as_path())
                            {
                                app.show_toast("The video changed; choose its subtitle again");
                                return;
                            }
                            app.attach_subtitle(&path);
                        }
                        Some(_) => app.show_toast("Only SRT and WebVTT subtitles are supported"),
                        None => app.show_toast("Only local subtitle files are supported"),
                    },
                    Err(error) if dialog_was_cancelled(&error) => {}
                    Err(error) => app.show_toast(&format!("Cannot open subtitle: {error}")),
                }
            ),
        );
    }

    fn handle_dropped_files(self: &Rc<Self>, files: Vec<gio::File>) -> bool {
        if files.len() != 1 {
            self.show_toast("Drop one file at a time");
            return true;
        }
        let Some(path) = files[0].path() else {
            self.show_toast("Only local files can be dropped");
            return true;
        };
        if config::is_subtitle(&path) {
            self.attach_subtitle(&path);
        } else if looks_like_subtitle(&path) {
            self.show_toast("Only SRT and WebVTT subtitles are supported");
        } else {
            self.open_path(&path);
        }
        true
    }

    // ----- video transport (FR-10.5) ------------------------------------

    /// Keep controls inside the window without losing core playback or view
    /// actions. On narrow videos the timeline wraps above playback controls
    /// while time, mute, and play stay visible; speed and tracks move to
    /// `More -> Settings` dynamically. On narrow images Rotate Left overflows
    /// into `More`.
    fn fit_seek_bar(&self) {
        let width = self.win.width();
        let video = self.transport.is_visible();
        let photo = self.photo_controls.is_visible();
        let key = (width, video, photo);
        if self.fitted_for.get() == Some(key) {
            return;
        }
        self.fitted_for.set(Some(key));

        if photo && !video {
            let narrow_photo = width > 0 && width < IMAGE_NARROW_WIDTH;
            let rotated = self.view.rotation() > 0;
            let stack_photo = narrow_photo && rotated;
            self.photo_controls.set_orientation(if stack_photo {
                gtk::Orientation::Vertical
            } else {
                gtk::Orientation::Horizontal
            });
            let stack_rotation = rotated && width > 0 && width < 420;
            self.rotation_controls.set_orientation(if stack_rotation {
                gtk::Orientation::Vertical
            } else {
                gtk::Orientation::Horizontal
            });
            self.rotation_revealer.set_transition_type(if stack_photo {
                gtk::RevealerTransitionType::SlideDown
            } else {
                gtk::RevealerTransitionType::SlideRight
            });
            self.rotation_controls_separator
                .set_visible(!stack_photo && !stack_rotation);
            self.narrow_image.set(narrow_photo);
            self.set_control_visible(&self.rotate_ccw_btn, !narrow_photo);
            self.narrow_video_seek_wrapped.set(false);
            self.narrow_video_speed_overflow.set(false);
            self.narrow_video_tracks_overflow.set(false);
            self.rebuild_overflow_menu();
            return;
        }
        if self.controls_stack.visible_child_name().as_deref() == Some("markup") {
            let stack_markup = width > 0 && width < 520;
            self.markup_controls.set_orientation(if stack_markup {
                gtk::Orientation::Vertical
            } else {
                gtk::Orientation::Horizontal
            });
            self.markup_controls_separator.set_visible(!stack_markup);
            self.narrow_image.set(false);
            self.narrow_video_seek_wrapped.set(false);
            self.narrow_video_speed_overflow.set(false);
            self.narrow_video_tracks_overflow.set(false);
            self.rebuild_overflow_menu();
            return;
        }
        if !video {
            self.narrow_image.set(false);
            self.narrow_video_seek_wrapped.set(false);
            self.narrow_video_speed_overflow.set(false);
            self.narrow_video_tracks_overflow.set(false);
            self.rebuild_overflow_menu();
            return;
        }

        self.narrow_image.set(false);
        let wrap_seek = width > 0 && width < VIDEO_WRAP_WIDTH;
        // Avoid reparenting the seek bar mid-scrub so GTK never cancels or
        // strands an active drag gesture.
        if !self.scrubbing.get() {
            self.set_seek_wrapped(wrap_seek);
        } else if self.narrow_video_seek_wrapped.get() != wrap_seek {
            self.fitted_for.set(None);
        }

        if self.narrow_video_seek_wrapped.get() || (wrap_seek && !self.scrubbing.get()) {
            let ultra_narrow = width > 0 && width < 280;
            self.seek_group.set_orientation(if ultra_narrow {
                gtk::Orientation::Vertical
            } else {
                gtk::Orientation::Horizontal
            });
            let available = (width - 48).max(48);
            let time_width = if ultra_narrow {
                0
            } else {
                self.time_label.measure(gtk::Orientation::Horizontal, -1).0 + 12
            };
            let seek_width = (available - time_width).clamp(48, SEEK_BAR_MAX_WIDTH);
            self.seek_bar.set_size_request(seek_width, -1);

            // On wrapped narrow videos keep play, mute, and volume chevron visible;
            // shed speed first, then tracks into More -> Settings.
            self.set_control_visible(&self.time_label, true);
            self.set_control_visible(&self.mute_btn, true);
            self.set_control_visible(&self.speed_btn, true);
            self.set_control_visible(&self.tracks_btn, true);

            let mut overflow_speed = false;
            let mut overflow_tracks = false;
            let main_width =
                |s: &Self| s.video_main_row.measure(gtk::Orientation::Horizontal, -1).0;
            if width > 0 && main_width(self) > width - 36 {
                self.set_control_visible(&self.speed_btn, false);
                overflow_speed = true;
            }
            if width > 0 && main_width(self) > width - 36 {
                self.set_control_visible(&self.tracks_btn, false);
                overflow_tracks = true;
            }
            self.narrow_video_seek_wrapped.set(true);
            self.narrow_video_speed_overflow.set(overflow_speed);
            self.narrow_video_tracks_overflow.set(overflow_tracks);
            self.rebuild_overflow_menu();
            return;
        }

        // Wide single-row video layout.
        self.seek_group
            .set_orientation(gtk::Orientation::Horizontal);
        self.seek_bar.set_size_request(0, -1);
        self.set_control_visible(&self.time_label, true);
        self.set_control_visible(&self.mute_btn, true);
        self.set_control_visible(&self.speed_btn, true);
        self.set_control_visible(&self.tracks_btn, true);
        let others = |s: &Self| s.control_bar.measure(gtk::Orientation::Horizontal, -1).0;

        let mut overflow_speed = false;
        let mut overflow_tracks = false;
        let mut room = width - others(self);
        if room < SEEK_BAR_MIN_WIDTH {
            self.set_control_visible(&self.speed_btn, false);
            overflow_speed = true;
            room = width - others(self);
        }
        if room < SEEK_BAR_MIN_WIDTH {
            self.set_control_visible(&self.tracks_btn, false);
            overflow_tracks = true;
            room = width - others(self);
        }
        self.seek_bar
            .set_size_request(room.clamp(SEEK_BAR_MIN_WIDTH, SEEK_BAR_MAX_WIDTH), -1);
        self.narrow_video_seek_wrapped.set(false);
        self.narrow_video_speed_overflow.set(overflow_speed);
        self.narrow_video_tracks_overflow.set(overflow_tracks);
        self.rebuild_overflow_menu();
    }

    fn set_seek_wrapped(&self, wrapped: bool) {
        let target_parent = if wrapped {
            &self.video_top_row
        } else {
            &self.video_main_row
        };
        let already_in_target = self
            .seek_group
            .parent()
            .is_some_and(|parent| parent == *target_parent.upcast_ref::<gtk::Widget>());
        if !already_in_target {
            if let Some(parent) = self.seek_group.parent().and_downcast::<gtk::Box>() {
                parent.remove(&self.seek_group);
            }
            if wrapped {
                self.video_top_row.append(&self.seek_group);
            } else {
                self.video_main_row
                    .insert_child_after(&self.seek_group, Some(&self.play_btn));
            }
        }
        self.set_control_visible(&self.video_top_row, wrapped);
    }

    fn rebuild_overflow_menu(&self) {
        let video = self.is_video_showing() && !self.view.is_marking_up();
        let photo =
            matches!(*self.media.borrow(), MediaState::Image { .. }) && !self.view.is_marking_up();
        let audio_track_count = self
            .with_video(Player::audio_snapshot)
            .map_or(0, |snapshot| snapshot.tracks.len());
        rebuild_overflow_menu(
            &self.overflow_menu,
            photo && self.narrow_image.get(),
            video,
            self.narrow_video_speed_overflow.get(),
            self.narrow_video_tracks_overflow.get(),
            &self.speed_menu,
            &self.subtitle_menu,
            &self.audio_menu,
            audio_track_count,
        );
    }

    fn rebuild_tracks_menu(&self) {
        let audio_track_count = self
            .with_video(Player::audio_snapshot)
            .map_or(0, |snapshot| snapshot.tracks.len());
        rebuild_tracks_menu(
            &self.tracks_menu,
            &self.subtitle_menu,
            &self.audio_menu,
            audio_track_count,
        );
    }

    fn update_subtitles(&self, snapshot: SubtitleSnapshot) {
        rebuild_subtitle_menu(&self.subtitle_menu, &snapshot);
        self.rebuild_tracks_menu();
        self.subtitle_action
            .set_state(&snapshot.choice.action_target().to_variant());
        self.fitted_for.set(None);
        self.rebuild_overflow_menu();
    }

    fn update_audio(&self, snapshot: AudioSnapshot) {
        rebuild_audio_menu(&self.audio_menu, &snapshot);
        self.rebuild_tracks_menu();
        rebuild_audio_context(
            &self.audio_context_menu,
            &self.audio_menu,
            self.is_video_showing(),
            snapshot.tracks.len(),
        );
        self.audio_action
            .set_state(&snapshot.choice.action_target().to_variant());
        self.rebuild_overflow_menu();
    }

    fn flash_audio_choice(self: &Rc<Self>, snapshot: &AudioSnapshot) {
        let label = match &snapshot.choice {
            AudioChoice::Automatic => snapshot.active_label.as_deref().unwrap_or("Automatic"),
            AudioChoice::Track(id) => snapshot
                .tracks
                .iter()
                .find(|track| track.id == *id)
                .map_or("Audio changed", |track| track.label.as_str()),
        };
        self.flash(&format!("Audio: {label}"));
    }

    fn flash_subtitle_choice(self: &Rc<Self>, snapshot: &SubtitleSnapshot) {
        let text = match &snapshot.choice {
            SubtitleChoice::Off => "Subtitles off".to_string(),
            SubtitleChoice::Automatic => snapshot.active_label.as_ref().map_or_else(
                || "Subtitles: Automatic".to_string(),
                |label| format!("Subtitles: {label}"),
            ),
            SubtitleChoice::Track(id) => snapshot
                .tracks
                .iter()
                .find(|track| track.id == *id)
                .map_or_else(
                    || "Subtitles changed".to_string(),
                    |track| format!("Subtitles: {}", track.label),
                ),
        };
        self.flash(&text);
    }

    /// Refresh transport state while keeping the scrub target authoritative.
    fn update_transport(&self) {
        // Cheap to re-assert every tick: GTK ignores an unchanged
        // request, and this is the one place that sees every resize.
        self.fit_seek_bar();
        // Button icons before the progress bail-out below: a video whose
        // duration is not known yet still has a truthful play state.
        if let Some(player) = self.player.borrow().as_ref() {
            set_icon(
                &self.play_btn,
                if player.is_playing() {
                    "kina-media-playback-pause-symbolic"
                } else {
                    "kina-media-playback-start-symbolic"
                },
            );
            set_icon(
                &self.mute_btn,
                if player.is_muted() {
                    "kina-audio-volume-muted-symbolic"
                } else {
                    "kina-audio-volume-high-symbolic"
                },
            );
            self.update_playback_rate(player.playback_rate());
            self.sync_volume_controls(player.volume());
        }
        let progress = self
            .player
            .borrow()
            .as_ref()
            .and_then(|player| player.progress());
        let Some((position, duration)) = progress else {
            self.update_seek_value_text(0.0);
            return;
        };
        // While the pointer holds the thumb it owns the bar's value.
        if duration > 0.0 && !self.scrubbing.get() {
            self.seek_bar.set_value(position / duration);
        }
        self.update_time_label(position, duration);
        self.update_seek_value_text(duration);
    }

    fn update_time_label(&self, position: f64, duration: f64) {
        let seconds = (rounded_seconds(position), rounded_seconds(duration));
        if self.clock_seconds.replace(Some(seconds)) == Some(seconds) {
            return;
        }

        let time = format!(
            "{} / {}",
            format_seconds(seconds.0),
            format_seconds(seconds.1)
        );
        if self.time_label.text().len() != time.len() {
            self.fitted_for.set(None);
        }
        self.time_label.set_text(&time);
    }

    /// Expose the thumb target in time units rather than normalized fractions.
    fn update_seek_value_text(&self, duration: f64) {
        let seconds = (duration.is_finite() && duration > 0.0).then(|| {
            (
                rounded_seconds(self.seek_bar.value() * duration),
                rounded_seconds(duration),
            )
        });
        if self.seek_seconds.replace(seconds) == seconds {
            return;
        }

        let text = match seconds {
            Some((position, total)) => {
                format!("{} of {}", format_seconds(position), format_seconds(total))
            }
            None => "Duration unknown".to_string(),
        };
        self.seek_bar
            .update_property(&[gtk::accessible::Property::ValueText(&text)]);
    }

    /// Drive the bar from the frame clock: it advances with the frames the
    /// user is watching, instead of stepping once per polling interval.
    fn start_transport_tick(self: &Rc<Self>) {
        if self.transport_tick.borrow().is_some() || !self.is_video_showing() {
            return;
        }
        self.update_transport();
        let weak = Rc::downgrade(self);
        let id = self.seek_bar.add_tick_callback(move |_, _| {
            let Some(app) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            app.update_transport();
            glib::ControlFlow::Continue
        });
        *self.transport_tick.borrow_mut() = Some(id);
    }

    fn stop_transport_tick(&self) {
        if let Some(id) = self.transport_tick.borrow_mut().take() {
            id.remove();
        }
    }

    // ----- window edges (FR-6.4) ----------------------------------------

    /// The edge the pointer is close enough to grab, if any. Fullscreen
    /// has no edges to pull.
    fn resize_edge(&self, x: f64, y: f64) -> Option<gdk::SurfaceEdge> {
        if self.win.is_fullscreen() {
            return None;
        }
        resize_edge_at(
            x,
            y,
            f64::from(self.win.width()),
            f64::from(self.win.height()),
        )
    }

    /// Own cursor priority in one place so gestures, controls and idle hiding
    /// cannot overwrite one another's feedback.
    fn update_cursor(&self) {
        let (x, y) = self.pointer.get();
        // Hit-test the actual target, including transient overlays such as
        // the Undo toast, rather than maintaining a second list of controls.
        let on_canvas = self.win.pick(x, y, gtk::PickFlags::DEFAULT).as_ref()
            == Some(self.view.upcast_ref::<gtk::Widget>());
        let canvas_cursor = if self.view.is_panning() {
            Some("grabbing")
        } else if on_canvas && self.view.is_marking_up() {
            self.view.contains_image_point(x, y).then_some("crosshair")
        } else if on_canvas && self.view.is_pannable() {
            Some("grab")
        } else {
            None
        };
        let name = cursor_name(
            self.resize_edge(x, y),
            canvas_cursor,
            self.chrome_visible(),
            self.cfg.hide_cursor,
        );
        let current = self.win.cursor().and_then(|c| c.name());
        if current.as_deref() != name {
            self.win.set_cursor_from_name(name);
        }
    }

    /// Hold off the session's idle blanker while a video actually plays.
    /// Prefer the Wayland surface protocol when available, with GTK's session
    /// inhibit as a fallback. Pause and leaving the video release either one.
    fn start_idle_inhibition(self: &Rc<Self>) {
        self.set_idle_inhibited(true);
        if self.idle_probe_running.get()
            || !self.win.is_mapped()
            || !self
                .wayland_idle
                .borrow()
                .as_ref()
                .is_some_and(|idle| !idle.is_active())
        {
            return;
        }
        self.idle_probe_running.set(true);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            for _ in 0..100 {
                glib::timeout_future(std::time::Duration::from_millis(10)).await;
                let Some(app) = weak.upgrade() else { return };
                if app.shutting_down.get()
                    || !app
                        .player
                        .borrow()
                        .as_ref()
                        .is_some_and(|player| player.is_playing())
                {
                    app.idle_probe_running.set(false);
                    return;
                }
                app.set_idle_inhibited(true);
                if app
                    .wayland_idle
                    .borrow()
                    .as_ref()
                    .is_some_and(idle::WaylandIdle::is_active)
                {
                    app.idle_probe_running.set(false);
                    return;
                }
            }
            if let Some(app) = weak.upgrade() {
                app.idle_probe_running.set(false);
                crate::applog!(
                    "idle inhibit: Wayland registry did not respond; GTK fallback remains"
                );
            }
        });
    }

    fn set_idle_inhibited(&self, inhibited: bool) {
        let wayland_active = self
            .wayland_idle
            .borrow()
            .as_ref()
            .is_some_and(idle::WaylandIdle::is_active);
        if (inhibited && wayland_active)
            || (!inhibited && !wayland_active && self.inhibit_cookie.get().is_none())
        {
            return;
        }
        if inhibited {
            if self.wayland_idle.borrow().is_none() {
                match idle::WaylandIdle::new(&self.win) {
                    Ok(Some(idle)) => *self.wayland_idle.borrow_mut() = Some(idle),
                    Ok(None) => {}
                    Err(error) => crate::applog!("idle inhibit: Wayland unavailable: {error}"),
                }
            }
            if let Some(idle) = self.wayland_idle.borrow_mut().as_mut() {
                match idle.inhibit(&self.win) {
                    Ok(true) => {
                        if let Some(cookie) = self.inhibit_cookie.take()
                            && let Some(gtk_app) = self.win.application()
                        {
                            gtk_app.uninhibit(cookie.get());
                        }
                        crate::applog!("idle inhibit: Wayland surface inhibitor taken");
                        return;
                    }
                    Ok(false) => {}
                    Err(error) => crate::applog!("idle inhibit: Wayland failed: {error}"),
                }
            }
        } else if let Some(idle) = self.wayland_idle.borrow_mut().as_mut()
            && idle.is_active()
        {
            idle.release();
            crate::applog!("idle inhibit: Wayland surface inhibitor released");
            return;
        }
        let Some(gtk_app) = self.win.application() else {
            return;
        };
        if inhibited {
            if self.inhibit_cookie.get().is_some() {
                return;
            }
            let cookie = gtk_app.inhibit(
                Some(&self.win),
                gtk::ApplicationInhibitFlags::IDLE,
                Some("playing video"),
            );
            let Some(cookie) = NonZeroU32::new(cookie) else {
                return;
            };
            self.inhibit_cookie.set(Some(cookie));
            crate::applog!("idle inhibit: taken (cookie {cookie})");
        } else if let Some(cookie) = self.inhibit_cookie.take() {
            gtk_app.uninhibit(cookie.get());
            crate::applog!("idle inhibit: released");
        }
    }

    fn chrome_visible(&self) -> bool {
        !self
            .chrome
            .first()
            .is_some_and(|w| w.has_css_class("invisible"))
    }

    fn is_video_showing(&self) -> bool {
        matches!(*self.media.borrow(), MediaState::Video(_))
    }

    fn markup_available(&self) -> bool {
        matches!(
            &*self.media.borrow(),
            MediaState::Image { decoded, .. } if matches!(&**decoded, Decoded::Static { .. })
        )
    }

    fn sync_volume_controls(&self, volume: f64) {
        let percent = (volume * 100.0).round();
        self.updating_volume_scale.set(true);
        self.volume_scale.set_value(percent);
        self.updating_volume_scale.set(false);
        self.volume_value_label.set_text(&format!("{percent:.0}%"));
    }

    fn update_zoom_label(&self) {
        let label = if self.view.is_fit_mode() {
            "Fit".to_string()
        } else {
            format!("{:.0}%", self.view.zoom_percent())
        };
        self.zoom_label.set_text(&label);
    }

    fn update_rotation_controls(&self) {
        let rotation = self.view.rotation();
        let marking = self.view.is_marking_up();
        let photo = matches!(*self.media.borrow(), MediaState::Image { .. });
        let saving_rotation = self
            .operations
            .borrow()
            .saving_rotation(&self.navigation.borrow());
        let saving_current = saving_rotation.is_some();
        let show = photo && !marking && (rotation > 0 || saving_current);
        let was_shown = self.rotation_revealer.reveals_child();
        if !show && self.focus_is_inside(&self.rotation_controls) {
            self.view.grab_focus();
        }
        if saving_current && self.focus_is_inside(&self.reset_rotation_btn) {
            self.view.grab_focus();
        }
        self.reset_rotation_btn.set_sensitive(!saving_current);
        self.rotation_revealer.set_reveal_child(show);
        if was_shown != show {
            self.fitted_for.set(None);
            self.fit_seek_bar();
        }
        if !show {
            self.update_markup_hint();
            return;
        }
        self.update_markup_hint();
        let status = if let Some(saved_rotation) = saving_rotation {
            let degrees = u32::from(saved_rotation) * 90;
            format!("{degrees}° · Saving…")
        } else {
            let degrees = u32::from(rotation) * 90;
            let editable = self.save_block_reason().is_none();
            if editable {
                format!("{degrees}° preview")
            } else {
                format!("{degrees}° · View only")
            }
        };
        self.rotation_status_label.set_text(&status);
    }

    /// Keep saving feedback visible in Quick Markup without hiding its tools
    /// or falsely claiming the original file is unchanged mid-write.
    fn update_markup_hint(&self) {
        let saving_rotation = self
            .operations
            .borrow()
            .saving_rotation(&self.navigation.borrow());
        let text = if let Some(saved_rotation) = saving_rotation {
            let degrees = u32::from(saved_rotation) * 90;
            format!("Saving {degrees}° rotation… · Markup copies to clipboard")
        } else {
            "Copies to clipboard · Original unchanged".to_string()
        };
        self.markup_hint.set_text(&text);
    }

    /// Only controls relevant to the current medium occupy the bottom
    /// strip. Loading and error states leave the image unobstructed.
    fn update_control_mode(&self) {
        let media = self.media.borrow();
        let photo = matches!(*media, MediaState::Image { .. });
        let video = matches!(*media, MediaState::Video(_));
        drop(media);

        let marking = self.view.is_marking_up();
        let markup_available = self.markup_available();
        let status = self.view.markup_status();
        let has_multiple = self.navigation.borrow().len() > 1;

        if (marking && self.focus_is_inside(&self.normal_controls))
            || (!marking && self.focus_is_inside(&self.markup_controls))
        {
            self.view.grab_focus();
        }
        self.controls_stack
            .set_visible_child_name(if marking { "markup" } else { "normal" });
        // Keep the outgoing normal-page widgets visible so GtkStack can
        // crossfade between photo/video controls and Quick Markup instead of
        // fading out an empty pill.
        self.set_control_visible(&self.photo_controls, photo);
        let animation = self.animation.borrow();
        let show_animation = animation.is_some();
        self.set_control_visible(&self.animation_btn, show_animation);
        self.set_control_visible(&self.animation_separator, show_animation);
        if let Some(playback) = animation.as_ref() {
            self.animation_btn.set_icon_name(if playback.paused() {
                "kina-media-playback-start-symbolic"
            } else {
                "kina-media-playback-pause-symbolic"
            });
            self.animation_btn
                .set_tooltip_text(Some(if playback.paused() {
                    "Resume animation"
                } else {
                    "Pause animation"
                }));
        }
        self.set_control_visible(&self.transport, video);
        self.set_control_visible(&self.markup_btn, markup_available);
        self.set_control_visible(&self.markup_separator, markup_available);
        self.markup_hint_revealer.set_reveal_child(marking);
        self.toast_revealer
            .set_margin_bottom(if marking { 116 } else { 76 });
        self.set_control_visible(&self.prev_btn, has_multiple && !marking);
        self.set_control_visible(&self.next_btn, has_multiple && !marking);
        rebuild_markup_context(&self.markup_context_menu, markup_available);
        let audio_track_count = self
            .with_video(Player::audio_snapshot)
            .map_or(0, |snapshot| snapshot.tracks.len());
        rebuild_audio_context(
            &self.audio_context_menu,
            &self.audio_menu,
            video,
            audio_track_count,
        );
        rebuild_subtitle_context(&self.subtitle_context_menu, &self.subtitle_menu, video);
        self.rebuild_tracks_menu();
        self.set_control_visible(&self.control_bar, photo || video || marking);
        if let Some(status) = status {
            self.markup_box_btn
                .set_active(status.tool == MarkupTool::Box);
            self.markup_arrow_btn
                .set_active(status.tool == MarkupTool::Arrow);
        }
        self.update_zoom_label();
        self.update_rotation_controls();
        self.update_undo_enabled();
        self.fitted_for.set(None);
        self.fit_seek_bar();
    }

    /// Swap the viewing controls for the transient clipboard-only markup mode.
    fn toggle_markup(self: &Rc<Self>) {
        if self.view.cancel_markup() {
            self.update_control_mode();
            self.update_save_enabled();
            self.show_chrome();
            self.update_cursor();
            return;
        }
        if !self.markup_available() || !self.view.start_markup() {
            self.show_toast("Quick Markup is available for static images only");
            return;
        }
        // A previous trash toast describes another workflow. Keep its
        // timed restoration state, but remove the visual competition with
        // the focused markup toolbar.
        if self.focus_is_inside(&self.toast_revealer) {
            self.view.grab_focus();
        }
        self.toast_revealer.set_reveal_child(false);
        self.set_control_visible(&self.toast_undo, false);
        self.update_control_mode();
        self.show_chrome();
        self.update_cursor();
    }

    fn on_markup_changed(self: &Rc<Self>, status: MarkupStatus) {
        self.update_control_mode();
        self.show_chrome();
        if status.shape_count == MAX_SHAPES {
            self.show_toast("Quick Markup limit reached; undo or clear a shape");
        }
    }

    fn copy_markup(self: &Rc<Self>) {
        let started = std::time::Instant::now();
        match self.view.annotated_texture() {
            Ok(texture) => {
                let (width, height) = (texture.width(), texture.height());
                self.win.clipboard().set_texture(&texture);
                self.view.cancel_markup();
                self.update_control_mode();
                self.update_save_enabled();
                self.update_cursor();
                crate::applog!(
                    "markup: copied {}x{} in {:.1} ms",
                    width,
                    height,
                    started.elapsed().as_secs_f64() * 1000.0
                );
                self.show_toast("Annotated image copied");
            }
            Err(error) => self.show_toast(&error.to_string()),
        }
    }

    fn on_player_event(self: &Rc<Self>, event: player::Event) {
        match event {
            player::Event::EndOfStream => {
                // Loop like animated images do, unless told not to
                // (FR-10.3, `loop=no`) — then the last frame stays up.
                if self.is_video_showing()
                    && self.cfg.loop_video
                    && let Some(Err(error)) = self.with_video(Player::rewind)
                {
                    self.on_player_event(player::Event::StateError(error));
                } else if self.is_video_showing() && !self.cfg.loop_video {
                    self.set_idle_inhibited(false);
                    self.update_transport();
                }
            }
            player::Event::StateError(error) => {
                eprintln!("kina: playback failed: {error}");
                if let Some(path) = self.current_path() {
                    self.show_error(
                        &path,
                        "Playback could not continue. Try opening the video again.",
                    );
                }
            }
            player::Event::Error(error) => {
                let path = self.current_path();
                self.stop_video();
                if let Some(path) = path {
                    eprintln!("kina: playback {}: {error}", path.display());
                    self.show_error(&path, &error::message(&error, "Could not play the video. The file may be damaged or need an additional codec."));
                }
            }
            player::Event::MissingVideoDecoder(description) => {
                let path = self.current_path();
                self.stop_video();
                if let Some(path) = path {
                    eprintln!("kina: missing video decoder: {description}");
                    self.show_error(&path, "A video codec is missing. Check the video packages listed in Troubleshooting.");
                }
            }
            player::Event::SubtitleError(description) => {
                if self.is_video_showing() {
                    eprintln!("kina: subtitle error: {description}");
                    self.show_toast("Could not display the subtitles. Try another subtitle file.");
                }
            }
            player::Event::AudioChanged(snapshot) => {
                if self.is_video_showing() {
                    self.update_audio(snapshot);
                }
            }
            player::Event::SubtitlesChanged(snapshot) => {
                if self.is_video_showing() {
                    self.update_subtitles(snapshot);
                }
            }
            player::Event::SeekRefused | player::Event::SeekTimedOut => {
                if self.is_video_showing() {
                    self.update_transport();
                    self.show_toast(match event {
                        player::Event::SeekTimedOut => "Seeking took too long. Try again.",
                        _ => "Could not seek in this video. Try another position.",
                    });
                }
            }
            player::Event::PlaybackRateError(error) => {
                if self.is_video_showing() {
                    if let Some(rate) = self.with_video(Player::playback_rate) {
                        self.update_playback_rate(rate);
                    }
                    self.update_transport();
                    self.show_toast(&error.to_string());
                }
            }
        }
    }

    /// Run `f` on the player when a video is on screen; used by the
    /// transport actions so they are no-ops on images.
    fn with_video<T>(&self, f: impl FnOnce(&Player) -> T) -> Option<T> {
        if !self.is_video_showing() {
            return None;
        }
        let player = self.player.borrow().clone();
        player.as_deref().map(f)
    }

    fn apply_decoded(
        self: &Rc<Self>,
        path: PathBuf,
        decoded: Rc<Decoded>,
        mime: String,
        generation: u64,
    ) {
        if matches!(&*decoded, Decoded::Static { .. }) && self.editable_mimes.borrow().is_none() {
            // An empty set keeps save disabled while the one discovery request runs.
            self.editable_mimes.replace(Some(BTreeSet::new()));
            glib::spawn_future_local(clone!(
                #[weak(rename_to = app)]
                self,
                async move {
                    let mimes = fileops::editable_mime_types().await;
                    app.editable_mimes.replace(Some(mimes));
                    app.update_save_enabled();
                }
            ));
        }

        self.loading_timer.cancel();
        self.hide_status();
        self.set_current_name(Some(&path));
        self.update_pos_label();
        *self.media.borrow_mut() = MediaState::Image {
            path,
            decoded: decoded.clone(),
            mime,
            detached: false,
        };
        if matches!(&*decoded, Decoded::Animated { .. }) {
            let playback = Rc::new(animation::Playback::default());
            playback.suspend(self.win.is_suspended());
            *self.animation.borrow_mut() = Some(playback);
        }
        self.update_control_mode();
        let texture = decoded.first_texture();
        let size = match &*decoded {
            Decoded::Svg { nominal, .. } => {
                self.view.show_texture(texture, Some(*nominal));
                *nominal
            }
            _ => {
                self.view.show_texture(texture.clone(), None);
                (f64::from(texture.width()), f64::from(texture.height()))
            }
        };
        if let Decoded::Animated { .. } = &*decoded {
            self.spawn_animation(decoded, generation);
        }
        if self.info_bar.is_active() {
            self.refresh_metadata_popover();
        }
        self.update_save_enabled();
        self.size_to_media(size);
    }

    fn stop_animation(&self) {
        if let Some(playback) = self.animation.borrow_mut().take() {
            playback.stop();
        }
    }

    /// Gate both decode and presentation: pausing during an in-flight decode
    /// retains that result until resume, without advancing the displayed frame.
    fn spawn_animation(self: &Rc<Self>, decoded: Rc<Decoded>, generation: u64) {
        let Some(playback) = self.animation.borrow().clone() else {
            return;
        };
        glib::spawn_future_local(clone!(
            #[strong(rename_to = app)]
            self,
            async move {
                let Decoded::Animated { image, .. } = &*decoded else {
                    return;
                };
                loop {
                    if !playback.ready().await
                        || !app.navigation.borrow().is_current_generation(generation)
                    {
                        return;
                    }
                    let result = image.next_frame().await;
                    if !app.navigation.borrow().is_current_generation(generation) {
                        return;
                    }
                    let frame = match result {
                        Ok(frame) => frame,
                        Err(error) => {
                            if let Some(path) = app.current_path() {
                                eprintln!("kina: animation {}: {error}", path.display());
                                app.show_error(
                                    &path,
                                    &error::message(
                                        &error,
                                        "Could not read the next animation frame.",
                                    ),
                                );
                            }
                            return;
                        }
                    };
                    if !playback.ready().await
                        || !app.navigation.borrow().is_current_generation(generation)
                    {
                        return;
                    }
                    app.view.update_texture(frame.texture());
                    let delay = frame.delay().unwrap_or(Duration::from_millis(100));
                    glib::timeout_future(delay).await;
                }
            }
        ));
    }

    fn cancel_svg_renders(&self) {
        self.svg_timer.cancel();
        self.svg_renders.borrow_mut().cancel_all();
    }

    /// Invalidate older zoom requests immediately, including during debounce.
    /// Glycin shares the image's cancellable, so obsolete renders drain without
    /// cancelling the cached image or releasing their active slot early.
    fn schedule_svg_rerender(self: &Rc<Self>) {
        self.cancel_svg_renders();
        if self.shutting_down.get() {
            return;
        }
        let decoded = match &*self.media.borrow() {
            MediaState::Image { decoded, .. } if matches!(&**decoded, Decoded::Svg { .. }) => {
                decoded.clone()
            }
            _ => return,
        };
        let generation = self.navigation.borrow().generation();
        reset_timer(
            &self.svg_timer,
            SVG_DEBOUNCE,
            clone!(
                #[strong(rename_to = app)]
                self,
                move || {
                    let Decoded::Svg { nominal, .. } = &*decoded else {
                        unreachable!("SVG requests contain SVG images");
                    };
                    // Allocation can change fit zoom without another view signal.
                    let zoom = app.view.zoom_percent() / 100.0;
                    let (width, height) = svg_render_size(*nominal, zoom);
                    if app.view.texture_size().is_some_and(|(w, h)| {
                        (w.unsigned_abs(), h.unsigned_abs()) == (width, height)
                    }) {
                        return;
                    }
                    let request = SvgRequest {
                        decoded: decoded.clone(),
                        generation,
                        width,
                        height,
                    };
                    let job = app.svg_renders.borrow_mut().request(request);
                    if let Some(job) = job {
                        app.start_svg_render(job);
                    }
                }
            ),
        );
    }

    fn start_svg_render(self: &Rc<Self>, mut job: ScanJob<SvgRequest>) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            loop {
                let request = job.request;
                let Decoded::Svg { image, .. } = &*request.decoded else {
                    unreachable!("SVG requests contain SVG images");
                };
                let started = std::time::Instant::now();
                #[cfg(test)]
                if let Some(gate) = decode_tests::svg_test_gate(request.width, request.height) {
                    use gio::prelude::CancellableExtManual;
                    gate.future().await;
                }
                let frame_request =
                    glycin::FrameRequest::new().scale(request.width, request.height);
                let result = image.specific_frame(frame_request).await;
                let Some(app) = weak.upgrade() else { return };
                let (current, next) = app.svg_renders.borrow_mut().finish();
                if current
                    && !app.shutting_down.get()
                    && app
                        .navigation
                        .borrow()
                        .is_current_generation(request.generation)
                {
                    match result {
                        Ok(frame) => {
                            crate::applog!(
                                "svg: re-rendered {}x{} in {:.1} ms",
                                request.width,
                                request.height,
                                started.elapsed().as_secs_f64() * 1000.0
                            );
                            app.view.update_texture(frame.texture());
                        }
                        Err(error) => eprintln!("kina: SVG rerender: {error}"),
                    }
                }
                let Some(next) = next else { return };
                job = next;
            }
        });
    }

    fn invalidate_decode(&self, path: &Path) {
        self.cache.invalidate(path);
        self.decodes.borrow_mut().invalidate(path);
        if let Some(opening) = self.opening.borrow_mut().as_mut()
            && opening.path == path
        {
            opening.result = None;
        }
    }

    fn schedule_decodes(
        self: &Rc<Self>,
        index: usize,
        arrival: Arrival,
        foreground: Option<(PathBuf, DecodeTarget)>,
    ) {
        self.cancel_open_decode();
        let navigation = self.navigation.borrow();
        let neighbors = if self.cfg.cache_budget_mb == 0 {
            [None, None]
        } else {
            prefetch_paths(&navigation, index, arrival, self.cfg.wrap)
        };
        self.cache.prefer(neighbors[0]);
        self.decodes.borrow_mut().replace(
            foreground,
            neighbors
                .into_iter()
                .flatten()
                .filter(|path| !self.cache.contains(path) && self.cache.neighbor_budget(path) > 0)
                .map(Path::to_owned),
        );
        drop(navigation);
        self.start_decodes();
    }

    fn start_decodes(self: &Rc<Self>) {
        loop {
            let Some(job) = self.decodes.borrow_mut().start() else {
                break;
            };
            let weak = Rc::downgrade(self);
            glib::spawn_future_local(async move {
                let result = loader::decode(
                    &job.path,
                    &job.cancellable,
                    |nominal| {
                        let zoom = weak
                            .upgrade()
                            .map_or(1.0, |app| app.view.initial_image_zoom(nominal));
                        svg_render_size(nominal, zoom)
                    },
                    || {
                        let app = weak.upgrade()?;
                        app.decodes
                            .borrow()
                            .is_neighbor(&job.path)
                            .then(|| app.cache.neighbor_budget(&job.path))
                    },
                )
                .await;
                let Some(app) = weak.upgrade() else { return };
                if let Some(result) = result.transpose() {
                    app.on_decode_completed(job.path, result);
                } else {
                    app.decodes.borrow_mut().finish(&job.path);
                    app.start_decodes();
                }
            });
        }
    }

    fn on_decode_completed(self: &Rc<Self>, path: PathBuf, result: DecodeResult) {
        let interest = self.decodes.borrow_mut().finish(&path);
        match interest {
            Some(loader::Interest::Foreground(DecodeTarget::Opening)) => {
                if let Some(opening) = self.opening.borrow_mut().as_mut()
                    && opening.path == path
                {
                    opening.result = Some(result);
                }
            }
            Some(loader::Interest::Foreground(DecodeTarget::Selected(generation, arrival)))
                if self.navigation.borrow().is_current_generation(generation) =>
            {
                match result {
                    Ok((decoded, mime)) => {
                        self.cache
                            .put_foreground(path.clone(), decoded.clone(), mime.clone());
                        self.apply_decoded(path, decoded, mime, generation);
                    }
                    Err(error) => {
                        self.image_decode_failed(&path, &error, arrival);
                    }
                }
            }
            Some(loader::Interest::Neighbor) => {
                if let Ok((decoded, mime)) = result {
                    self.cache.put_neighbor(path, decoded, mime);
                }
            }
            _ => {}
        }
        self.start_decodes();
    }

    /// Take down whatever is on screen: silence any video, drop the
    /// decoded image, and bump the generation so async work already in
    /// flight knows it has been superseded.
    fn clear_media(&self) {
        self.opening.take();
        self.loading_timer.cancel();
        self.cancel_metadata_query(true);
        self.cancel_svg_renders();
        self.fs_refresh_timer.cancel();
        self.sidecar_scans.borrow_mut().cancel_all();
        self.pending_media_size.set(None);
        self.navigation.borrow_mut().supersede();
        self.decodes.borrow_mut().cancel_all();
        self.stop_animation();
        self.stop_video();
        self.view.clear();
        *self.media.borrow_mut() = MediaState::Empty;
        self.cache.retain_folder(None);
        self.update_control_mode();
    }

    /// Put a message where the image would be (FR-1.4).
    fn show_status(&self, text: &str) {
        self.status.set_text(text);
        self.status_hint.set_visible(false);
        self.set_control_visible(&self.status_area, true);
        self.update_save_enabled();
    }

    fn hide_status(&self) {
        self.set_control_visible(&self.status_area, false);
        self.pointer_on_status.set(false);
    }

    fn show_error(self: &Rc<Self>, path: &Path, message: &str) {
        eprintln!("kina: error: {}: {message}", path.display());
        let belongs_to_destination = self.navigation.borrow().current_path() == Some(path);
        self.clear_media();
        if !belongs_to_destination {
            self.navigation.borrow_mut().clear_current();
        }
        // MediaState retains direct error paths for display and chooser
        // context; Navigation retains its position only when this path is
        // the selected destination.
        *self.media.borrow_mut() = MediaState::Error(path.to_path_buf());
        self.set_current_name(Some(path));
        self.update_pos_label();
        self.show_status(&format!(
            "{}\n\n{message}",
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string())
        ));
    }

    fn empty_state(self: &Rc<Self>, message: &str) {
        self.clear_media();
        self.navigation.borrow_mut().clear_current();
        // Nothing is positioned anywhere any more, unlike show_error.
        self.set_current_name(None);
        self.update_pos_label();
        self.show_status(message);
        self.status_hint.set_visible(true);
    }

    /// Size the window to `size` at 100%, capped at 85% of the monitor
    /// work area (FR-6.6). Only the first media of a session does this;
    /// everything after reuses whatever size the window has (FR-4.6).
    fn size_to_media(&self, size: (f64, f64)) {
        if self.sized_from_media.get() || !valid_media_size(size) {
            return;
        }
        self.pending_media_size.set(Some(size));
        // A present/resize asks GDK to compute the size using the compositor's
        // bounds. This also runs when video dimensions arrive after preroll.
        self.win.queue_resize();
    }

    fn compute_initial_size(&self, toplevel: &gdk::Toplevel, size: &mut gdk::ToplevelSize) {
        let Some(media) = self.pending_media_size.get() else {
            return;
        };
        let surface = toplevel.upcast_ref::<gdk::Surface>();
        let monitor = surface
            .display()
            .monitor_at_surface(surface)
            .map(|monitor| {
                let geometry = monitor.geometry();
                (geometry.width(), geometry.height())
            });
        let Some((width, height)) =
            initial_media_size(media, surface.scale(), size.bounds(), monitor)
        else {
            return;
        };
        self.pending_media_size.set(None);
        self.sized_from_media.set(true);
        self.win.set_default_size(width, height);
        // The compositor owns fullscreen/maximized allocations. Remember the
        // normal size without overriding GTK's request for those states.
        if !self.win.is_fullscreen() && !self.win.is_maximized() {
            size.set_size(width, height);
        }
        crate::applog!(
            "window sized to media {}x{}: {width}x{height}",
            media.0,
            media.1
        );
    }

    // ----- navigation ---------------------------------------------------

    fn current_path(&self) -> Option<PathBuf> {
        let navigation_path = self
            .navigation
            .borrow()
            .current_path()
            .map(Path::to_path_buf);
        navigation_path.or_else(|| self.media.borrow().path().map(Path::to_path_buf))
    }

    fn navigate(self: &Rc<Self>, direction: Direction) {
        let target = {
            let navigation = self.navigation.borrow();
            match direction {
                Direction::Next => navigation.next(self.cfg.wrap),
                Direction::Previous => navigation.prev(self.cfg.wrap),
            }
        };
        match target {
            Some(idx) => self.show_index(
                idx,
                Arrival::Step {
                    direction,
                    budget: SKIP_BUDGET,
                },
            ),
            None if self.media.borrow().detached() => {
                self.empty_state("No media left in this folder");
            }
            None => self.flash(match direction {
                Direction::Next => "Last image",
                Direction::Previous => "First image",
            }),
        }
    }

    /// The window title and the overlay's name label go together: on a
    /// frameless window the title is invisible, so the label is the only
    /// place the filename is ever shown.
    fn set_current_name(&self, path: Option<&Path>) {
        let name = path
            .and_then(|path| path.file_name())
            .map(|file_name| file_name.to_string_lossy());
        self.name_label.set_text(name.as_deref().unwrap_or(""));
        self.info_bar
            .set_tooltip_text(name.as_deref().map(|_| "File details").or(name.as_deref()));
        self.set_control_visible(&self.info_bar, name.is_some());
        self.win.set_title(Some(name.as_deref().unwrap_or("Kina")));
    }

    fn update_pos_label(&self) {
        let text = {
            let navigation = self.navigation.borrow();
            navigation
                .current_index()
                .filter(|_| !navigation.is_empty())
                .map_or_else(String::new, |index| position_text(index, navigation.len()))
        };
        let has_pos = !text.is_empty();
        self.pos_label.set_text(&text);
        self.pos_label.set_visible(has_pos);
        self.info_separator.set_visible(has_pos);
        let has_multiple = self.navigation.borrow().len() > 1;
        let show_arrows = has_multiple && !self.view.is_marking_up();
        self.set_control_visible(&self.prev_btn, show_arrows);
        self.set_control_visible(&self.next_btn, show_arrows);
        if let Some(label) = self.metadata_position_value.borrow().as_ref() {
            label.set_text(&text);
            if let Some(parent) = label.parent() {
                parent.set_visible(has_pos);
            }
        }
    }

    /// Cancel any in-flight metadata query and bump the request ID so late
    /// results cannot repopulate the popover after close, reload, or detach.
    fn cancel_metadata_query(&self, close_popover: bool) {
        self.metadata_request_id
            .set(self.metadata_request_id.get().wrapping_add(1));
        self.metadata_position_value.borrow_mut().take();
        if let Some(cancellable) = self.metadata_cancellable.borrow_mut().take() {
            cancellable.cancel();
        }
        if close_popover && self.info_bar.is_active() {
            self.info_bar.popdown();
        }
    }

    /// True while a non-refresh pending load is still inside its grace period
    /// and the viewer keeps displaying the previous item's pixels and label.
    fn deferring_pending_label(&self) -> bool {
        self.loading_timer.is_active()
            && matches!(
                &*self.media.borrow(),
                MediaState::Loading { snapshot: None, .. }
            )
    }

    /// Populate the filename popover with immediately known local details,
    /// then query file size and modification time asynchronously off the main loop.
    fn refresh_metadata_popover(self: &Rc<Self>) {
        // Cancel any previous open request before starting a fresh one.
        self.cancel_metadata_query(false);
        let request_id = self.metadata_request_id.get();
        let generation = self.navigation.borrow().generation();

        clear_box_children(&self.metadata_box);
        if self.deferring_pending_label() {
            add_metadata_row(&self.metadata_box, "Status", "Loading next item…");
            return;
        }
        let Some(path) = self.current_path() else {
            add_metadata_row(&self.metadata_box, "Status", "No file open");
            return;
        };

        let detached = self.media.borrow().detached();
        let known_format = self.populate_known_metadata(&path, detached);
        if detached {
            return;
        }

        self.spawn_metadata_query(path, request_id, generation, known_format);
    }

    fn populate_known_metadata(&self, path: &Path, detached: bool) -> Option<String> {
        let title = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let title_label = gtk::Label::new(Some(&title));
        title_label.set_halign(gtk::Align::Start);
        title_label.set_wrap(true);
        title_label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        title_label.set_max_width_chars(36);
        title_label.add_css_class("metadata-title");
        self.metadata_box.append(&title_label);

        if detached {
            let note = gtk::Label::new(Some(
                "Source moved or removed. Trash, Save, Undo, and handoff are unavailable while this photo stays visible.",
            ));
            note.set_halign(gtk::Align::Start);
            note.set_wrap(true);
            note.set_max_width_chars(36);
            note.add_css_class("metadata-warning");
            self.metadata_box.append(&note);
        }

        let position = self.pos_label.text();
        let pos_value = add_metadata_row(&self.metadata_box, "Position", position.as_str());
        if let Some(parent) = pos_value.parent() {
            parent.set_visible(!position.is_empty());
        }
        *self.metadata_position_value.borrow_mut() = Some(pos_value);

        let (known_format, known_dimensions) = self.known_media_format_and_dimensions();
        if let Some(format) = known_format.as_deref() {
            add_metadata_row(&self.metadata_box, "Format", format);
        }
        if let Some(dims) = known_dimensions.as_deref() {
            add_metadata_row(&self.metadata_box, "Dimensions", dims);
        }
        if self.is_video_showing() {
            self.append_known_video_metadata();
        }
        if let Some(parent) = path.parent() {
            add_metadata_row(&self.metadata_box, "Location", &parent.to_string_lossy());
        }
        known_format
    }

    fn known_media_format_and_dimensions(&self) -> (Option<String>, Option<String>) {
        let media = self.media.borrow();
        match &*media {
            MediaState::Image { decoded, mime, .. } => {
                let dims = match &**decoded {
                    Decoded::Svg { nominal, .. } => {
                        Some(format!("{:.0} × {:.0} px (vector)", nominal.0, nominal.1))
                    }
                    Decoded::Static { .. } | Decoded::Animated { .. } => self
                        .view
                        .texture_size()
                        .filter(|(w, h)| *w > 0 && *h > 0)
                        .map(|(w, h)| format!("{w} × {h} px")),
                };
                (Some(mime.clone()), dims)
            }
            MediaState::Video(_) => {
                let dims = self
                    .view
                    .texture_size()
                    .filter(|(w, h)| *w > 0 && *h > 0)
                    .map(|(w, h)| format!("{w} × {h} px"));
                (None, dims)
            }
            MediaState::Empty | MediaState::Loading { .. } | MediaState::Error(_) => (None, None),
        }
    }

    fn append_known_video_metadata(&self) {
        if let Some(duration) = self.with_video(Player::duration).flatten()
            && duration.is_finite()
            && duration > 0.0
        {
            add_metadata_row(
                &self.metadata_box,
                "Duration",
                &format_seconds(rounded_seconds(duration)),
            );
        }
        if let Some(audio) = self.with_video(Player::audio_snapshot)
            && !audio.tracks.is_empty()
        {
            add_metadata_row(
                &self.metadata_box,
                "Audio tracks",
                &audio.tracks.len().to_string(),
            );
        }
        if let Some(subs) = self.with_video(Player::subtitle_snapshot)
            && !subs.tracks.is_empty()
        {
            add_metadata_row(
                &self.metadata_box,
                "Subtitles",
                &subs.tracks.len().to_string(),
            );
        }
    }

    fn spawn_metadata_query(
        self: &Rc<Self>,
        path: PathBuf,
        request_id: u64,
        generation: u64,
        known_format: Option<String>,
    ) {
        let async_rows = gtk::Box::new(gtk::Orientation::Vertical, 4);
        self.metadata_box.append(&async_rows);

        let cancellable = gio::Cancellable::new();
        *self.metadata_cancellable.borrow_mut() = Some(cancellable.clone());
        let file = gio::File::for_path(&path);
        let attrs = "standard::size,time::modified,standard::content-type";
        file.query_info_async(
            attrs,
            gio::FileQueryInfoFlags::NONE,
            glib::Priority::DEFAULT,
            Some(&cancellable),
            clone!(
                #[weak(rename_to = app)]
                self,
                #[strong]
                cancellable,
                #[strong]
                async_rows,
                move |result| {
                    let still_current = !app.shutting_down.get()
                        && !cancellable.is_cancelled()
                        && app.metadata_request_id.get() == request_id
                        && app.navigation.borrow().generation() == generation
                        && !app.media.borrow().detached()
                        && app.current_path().as_deref() == Some(path.as_path());
                    if app.metadata_request_id.get() == request_id {
                        app.metadata_cancellable.borrow_mut().take();
                    }
                    if !still_current {
                        return;
                    }
                    let Ok(info) = result else {
                        return;
                    };
                    if known_format.is_none()
                        && let Some(content_type) = info.content_type()
                    {
                        add_metadata_row(&async_rows, "Format", content_type.as_str());
                    }
                    if info.has_attribute("standard::size") && info.size() >= 0 {
                        let bytes = info.size() as u64;
                        add_metadata_row(&async_rows, "Size", &format_file_size(bytes));
                    }
                    if let Some(modified) = info.modification_date_time()
                        && let Ok(text) = modified.format("%Y-%m-%d %H:%M")
                    {
                        add_metadata_row(&async_rows, "Modified", text.as_str());
                    }
                }
            ),
        );
    }

    // ----- file operations (FR-5) --------------------------------------

    fn trash_current(self: &Rc<Self>) {
        if !Action::Trash.enabled(self.workspace_state()) {
            return;
        }
        let Some(path) = self.current_path() else {
            return;
        };
        let Some(token) = self
            .operations
            .borrow_mut()
            .start_trash(&self.navigation.borrow(), &path)
        else {
            self.show_toast("Another file operation is still in progress");
            return;
        };
        let recovery = self.with_video(Player::recovery_point).flatten();
        // Release the file before it moves to trash.
        if config::is_video(&path) {
            self.stop_video();
        }
        glib::spawn_future_local(clone!(
            #[strong(rename_to = app)]
            self,
            async move {
                let started = std::time::Instant::now();
                match fileops::trash(&path).await {
                    Ok(receipt) => {
                        crate::applog!(
                            "trash: {} in {:.1} ms",
                            path.display(),
                            started.elapsed().as_secs_f64() * 1000.0
                        );
                        app.invalidate_decode(&path);
                        if !app.shutting_down.get()
                            && app
                                .operations
                                .borrow()
                                .trash_applies(&token, &app.navigation.borrow())
                        {
                            app.fs_queries
                                .borrow_mut()
                                .supersede(std::slice::from_ref(&path));
                            let (before_generation, outcome) = {
                                let mut navigation = app.navigation.borrow_mut();
                                let before = navigation.generation();
                                (before, navigation.remove(&path))
                            };
                            let removed_current =
                                matches!(outcome, RemovalOutcome::CurrentRemoved(_));
                            match outcome {
                                RemovalOutcome::CurrentRemoved(Some(destination)) => {
                                    app.show_destination(destination, Arrival::Direct)
                                }
                                RemovalOutcome::CurrentRemoved(None) => {
                                    app.empty_state("No media left in this folder")
                                }
                                RemovalOutcome::NotFound | RemovalOutcome::CurrentPreserved => {}
                            }
                            if !app.deferring_pending_label() {
                                app.update_pos_label();
                            }
                            let after_generation = app.navigation.borrow().generation();
                            app.operations.borrow_mut().observe_removal(
                                token.set(),
                                token.path(),
                                before_generation,
                                after_generation,
                                removed_current,
                            );
                        }
                        let disposition = app.operations.borrow_mut().finish_trash(token, receipt);
                        match disposition {
                            UndoDisposition::Offered(id) if !app.shutting_down.get() => {
                                app.show_undo_toast("Moved to trash", id);
                            }
                            UndoDisposition::Unavailable if !app.shutting_down.get() => {
                                app.show_toast(
                                    "Moved to trash. Undo is unavailable; restore it using Files.",
                                );
                            }
                            UndoDisposition::Offered(_)
                            | UndoDisposition::Unavailable
                            | UndoDisposition::NewerOfferPreserved
                            | UndoDisposition::OperationSuperseded => {}
                        }
                    }
                    Err(e) => {
                        app.recover_failed_trash(&token, recovery.as_ref());
                        app.operations.borrow_mut().cancel_trash(&token);
                        eprintln!("kina: error: {e}");
                        if !app.shutting_down.get() {
                            app.show_toast(&error::message(
                                &e,
                                "Could not move the file to trash.",
                            ));
                        }
                    }
                }
            }
        ));
    }

    fn recover_failed_trash(
        self: &Rc<Self>,
        token: &operation::TrashToken,
        recovery: Option<&player::PlaybackRecovery>,
    ) {
        let applies = !self.shutting_down.get()
            && self
                .operations
                .borrow()
                .trash_failure_applies(token, &self.navigation.borrow())
            && matches!(&*self.media.borrow(), MediaState::Video(path) if path == token.path());
        if applies && let Some(recovery) = recovery {
            self.start_video(token.path(), None, Some(recovery));
        }
    }

    fn undo_trash(self: &Rc<Self>) {
        if self.media.borrow().detached() {
            return;
        }
        let Some(token) = self.operations.borrow_mut().begin_undo() else {
            return;
        };
        let path = token.path().to_path_buf();
        self.undo_timer.cancel();
        self.hide_toast();
        self.update_undo_enabled();
        glib::spawn_future_local(clone!(
            #[strong(rename_to = app)]
            self,
            async move {
                // Keep filesystem identity checks and the restore move off GTK.
                let restore_path = path.clone();
                let receipt = token.receipt().clone();
                let result: Result<FileSnapshot, Box<dyn std::error::Error + Send + Sync>> =
                    match gio::spawn_blocking(
                        move || -> Result<_, Box<dyn std::error::Error + Send + Sync>> {
                            fileops::restore(&receipt)?;
                            let metadata = std::fs::metadata(&restore_path)?;
                            if !metadata.is_file() {
                                return Err(std::io::Error::other(format!(
                                    "restored path is not a regular file: {}",
                                    restore_path.display()
                                ))
                                .into());
                            }
                            let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                            Ok(FileSnapshot::new(
                                restore_path,
                                modified,
                                SnapshotKind::Regular,
                            ))
                        },
                    )
                    .await
                    {
                        Ok(result) => result,
                        Err(_) => Err(std::io::Error::other(format!(
                            "could not restore {}: restore worker failed",
                            path.display()
                        ))
                        .into()),
                    };
                match result {
                    Ok(snapshot) => {
                        crate::applog!("restore: {}", path.display());
                        if app.shutting_down.get() {
                            app.operations.borrow_mut().cancel_undo(&token);
                            return;
                        }
                        let effect = {
                            let mut navigation = app.navigation.borrow_mut();
                            app.operations.borrow_mut().finish_undo(
                                &token,
                                snapshot,
                                &mut navigation,
                            )
                        };
                        match effect {
                            UndoEffect::Reconciled(Some(destination)) => {
                                app.show_destination(destination, Arrival::Direct)
                            }
                            UndoEffect::Reconciled(None) => {
                                if !app.deferring_pending_label() {
                                    app.update_pos_label();
                                }
                            }
                            UndoEffect::Detached => {}
                        }
                    }
                    Err(e) => {
                        app.operations.borrow_mut().cancel_undo(&token);
                        eprintln!("kina: error: {e}");
                        if !app.shutting_down.get() {
                            app.show_toast(&error::message(
                                e.as_ref(),
                                "Could not restore the file.",
                            ));
                        }
                    }
                }
            }
        ));
    }

    fn save_rotation(self: &Rc<Self>) {
        if !self.can_save() {
            return;
        }
        let rotation = self.view.rotation();
        let (path, mime) = match &*self.media.borrow() {
            MediaState::Image { path, mime, .. } => (path.clone(), mime.clone()),
            _ => return,
        };
        if rotation == 0 {
            return;
        }
        let Some(token) =
            self.operations
                .borrow_mut()
                .start_save(&self.navigation.borrow(), &path, rotation)
        else {
            return;
        };
        self.update_save_enabled();
        self.show_chrome();
        glib::spawn_future_local(clone!(
            #[strong(rename_to = app)]
            self,
            async move {
                let started = std::time::Instant::now();
                let result = fileops::save_rotation(&path, &mime, rotation).await;
                let was_holding_chrome = app
                    .operations
                    .borrow()
                    .saving_rotation(&app.navigation.borrow())
                    .is_some();
                match result {
                    Ok(outcome) => {
                        let reload = app
                            .operations
                            .borrow_mut()
                            .finish_save(&token, &app.navigation.borrow());
                        crate::applog!(
                            "save-rotation: {} ({}°) in {:.1} ms",
                            path.display(),
                            u32::from(rotation) * 90,
                            started.elapsed().as_secs_f64() * 1000.0
                        );
                        app.invalidate_decode(&path);
                        if !app.shutting_down.get() {
                            match outcome {
                                fileops::SaveRotationOutcome::Saved => app.flash("Saved"),
                                fileops::SaveRotationOutcome::DurabilityUncertain(source) => {
                                    let warning = format!(
                                        "Saved {}, but could not confirm it reached storage: {source}",
                                        path.display()
                                    );
                                    eprintln!("kina: warning: {warning}");
                                    app.show_toast("The rotation was saved, but storage could not confirm it is safely written.");
                                }
                            }
                            // Reload only the destination that initiated the
                            // save. Navigation or folder replacement makes a
                            // successful filesystem result UI-inapplicable.
                            if let Some(destination) = reload {
                                app.show_destination(destination, Arrival::Direct);
                            }
                        }
                    }
                    Err(e) => {
                        app.operations.borrow_mut().cancel_save(&token);
                        eprintln!("kina: error: {e}");
                        if !app.shutting_down.get() {
                            app.show_toast(&error::message(&e, "Could not save the rotation."));
                        }
                    }
                }
                if !app.shutting_down.get() {
                    app.update_save_enabled();
                    if was_holding_chrome && app.chrome_visible() {
                        app.show_chrome();
                    }
                }
            }
        ));
    }

    /// Return the domain-derived availability and explanation for Rotate
    /// Save. The GIO action mirrors this result; it is never its source.
    fn save_block_reason(&self) -> Option<SaveBlockReason> {
        let media = self.media.borrow();
        match &*media {
            MediaState::Image { detached: true, .. } => Some(SaveBlockReason::Detached),
            MediaState::Image { decoded, mime, .. }
                if matches!(&**decoded, Decoded::Static { .. }) =>
            {
                if self
                    .editable_mimes
                    .borrow()
                    .as_ref()
                    .is_some_and(|types| types.contains(mime))
                {
                    None
                } else {
                    Some(SaveBlockReason::UnsupportedMime)
                }
            }
            MediaState::Image { decoded, .. } if matches!(&**decoded, Decoded::Svg { .. }) => {
                Some(SaveBlockReason::Svg)
            }
            MediaState::Image { decoded, .. } if matches!(&**decoded, Decoded::Animated { .. }) => {
                Some(SaveBlockReason::Animated)
            }
            MediaState::Video(_) => Some(SaveBlockReason::Video),
            MediaState::Empty
            | MediaState::Loading { .. }
            | MediaState::Image { .. }
            | MediaState::Error(_) => Some(SaveBlockReason::NothingToSave),
        }
    }

    fn is_save_enabled(&self, reason: Option<SaveBlockReason>, saving: bool) -> bool {
        !saving
            && !self.view.is_marking_up()
            && save_control_visible(reason.is_none(), self.view.rotation())
    }

    fn can_save(&self) -> bool {
        let reason = self.save_block_reason();
        let saving = self.operations.borrow().is_saving();
        self.is_save_enabled(reason, saving)
    }

    fn save_availability(&self) -> (bool, String) {
        let reason = self.save_block_reason();
        let saving = self.operations.borrow().is_saving();
        let enabled = self.is_save_enabled(reason, saving);
        let tooltip = match reason {
            Some(SaveBlockReason::Detached) => "Source moved or removed".into(),
            Some(SaveBlockReason::UnsupportedMime) => {
                let media = self.media.borrow();
                match &*media {
                    MediaState::Image { mime, .. } => {
                        format!("{mime} images cannot be written back")
                    }
                    MediaState::Empty
                    | MediaState::Loading { .. }
                    | MediaState::Video(_)
                    | MediaState::Error(_) => "This image cannot be written back".into(),
                }
            }
            Some(SaveBlockReason::Svg) => {
                "SVG rotation is view-only — the file is never rewritten".into()
            }
            Some(SaveBlockReason::Animated) => {
                "Animated images can only be rotated in the view".into()
            }
            Some(SaveBlockReason::Video) => "Video cannot be rotated and saved".into(),
            Some(SaveBlockReason::NothingToSave) => "Nothing to save".into(),
            None if saving => "A rotation is already being saved".into(),
            None if enabled => "Save rotation to file".into(),
            // Editable, but nothing has been rotated yet.
            None => "Rotate the image first".into(),
        };
        (enabled, tooltip)
    }

    /// Rotate-save is offered only where it is safe and meaningful:
    /// still raster images in formats the sandboxed editor can rewrite;
    /// SVG and animations stay view-only (FR-5.4).
    fn update_save_enabled(&self) {
        let (enabled, tooltip) = self.save_availability();
        let saving_current = self
            .operations
            .borrow()
            .saving_rotation(&self.navigation.borrow())
            .is_some();
        let show_button = (enabled || saving_current) && !self.view.is_marking_up();
        self.save_btn.set_label(if saving_current {
            "Saving…"
        } else {
            "Save rotation to file"
        });
        let tooltip = if saving_current {
            "Saving rotation to file…"
        } else {
            tooltip.as_str()
        };
        // `set_enabled` can emit into application code; never hold a
        // RefCell borrow across that framework boundary.
        self.set_control_visible(&self.save_btn, show_button);
        self.save_btn.set_tooltip_text(Some(tooltip));
        self.update_rotation_controls();
        self.sync_action_enabled();
    }

    // ----- overlay chrome, toasts, indicator (FR-6.2) -------------------

    /// Include internal control children and popovers in focus ownership checks.
    fn focus_is_inside(&self, widget: &impl IsA<gtk::Widget>) -> bool {
        let widget = widget.as_ref();
        RootExt::focus(&self.win).is_some_and(|focus| focus == *widget || focus.is_ancestor(widget))
    }

    /// Transfer focus before GTK hides a subtree, rather than letting it
    /// select an unrelated action from the replacement toolbar.
    fn set_control_visible(&self, widget: &impl IsA<gtk::Widget>, visible: bool) {
        if !visible && self.focus_is_inside(widget) {
            self.view.grab_focus();
        }
        widget.set_visible(visible);
    }

    fn help_visible(&self) -> bool {
        self.help.get().is_some_and(WidgetExt::get_visible)
    }

    /// Keep one weak return target while help temporarily owns keyboard focus.
    fn set_help_visible(&self, visible: bool) {
        if visible == self.help_visible() {
            return;
        }
        if visible {
            *self.help_previous_focus.borrow_mut() =
                RootExt::focus(&self.win).map(|w| w.downgrade());
            self.help_scroll().set_visible(true);
            self.help_scroll().vadjustment().set_value(0.0);
            self.help_scroll().grab_focus();
        } else {
            let previous = self
                .help_previous_focus
                .borrow_mut()
                .take()
                .and_then(|w| w.upgrade());
            self.help_scroll().set_visible(false);
            if !previous.is_some_and(|w| w.is_visible() && w.is_sensitive() && w.grab_focus()) {
                self.view.grab_focus();
            }
        }
    }

    /// Reserve help navigation before Viewer accelerators, including at scroll limits.
    fn handle_help_key(&self, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
        if mods.intersects(
            gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SUPER_MASK,
        ) {
            return glib::Propagation::Proceed;
        }
        let scroll = match key {
            gdk::Key::Tab | gdk::Key::ISO_Left_Tab => {
                self.help_scroll().grab_focus();
                return glib::Propagation::Stop;
            }
            gdk::Key::Up | gdk::Key::Left => gtk::ScrollType::StepBackward,
            gdk::Key::Down | gdk::Key::Right => gtk::ScrollType::StepForward,
            gdk::Key::Page_Up => gtk::ScrollType::PageBackward,
            gdk::Key::Page_Down => gtk::ScrollType::PageForward,
            gdk::Key::Home => gtk::ScrollType::Start,
            gdk::Key::End => gtk::ScrollType::End,
            gdk::Key::space if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                gtk::ScrollType::PageBackward
            }
            gdk::Key::space => gtk::ScrollType::PageForward,
            _ => return glib::Propagation::Proceed,
        };
        self.help_scroll().emit_scroll_child(scroll, false);
        // Consume the key even at a boundary, so the Viewer shortcut cannot
        // navigate to another file when help reaches its first or last row.
        glib::Propagation::Stop
    }

    /// Reveal controls and restart the fade deadline without overriding active holds.
    fn show_chrome(self: &Rc<Self>) {
        for w in &self.chrome {
            w.remove_css_class("invisible");
            w.set_can_target(true);
        }
        if self.is_video_showing() {
            self.start_transport_tick();
        }
        let timeout = self.cfg.overlay_timeout;
        reset_timer(
            &self.chrome_timer,
            timeout,
            clone!(
                #[strong(rename_to = app)]
                self,
                move || app.hide_chrome()
            ),
        );
    }

    /// Track active popovers with a counter so switching directly between
    /// menus never briefly releases the chrome hold.
    fn on_menu_active(self: &Rc<Self>, active: bool) {
        let count = self.open_menus.get();
        let next = if active {
            count.saturating_add(1)
        } else {
            count.saturating_sub(1)
        };
        self.open_menus.set(next);
        self.show_chrome();
    }

    /// Fade idle chrome only after focus, pointer, menu and mode holds have ended.
    fn hide_chrome(&self) {
        // Never pull the controls out from under the pointer: mid-scrub,
        // or while it simply rests on them. Both paths restart the
        // fade-out when the pointer is done.
        if self.view.is_marking_up()
            || self
                .operations
                .borrow()
                .saving_rotation(&self.navigation.borrow())
                .is_some()
            || self.chrome.iter().any(|w| self.focus_is_inside(w))
            || chrome_is_held(
                self.scrubbing.get(),
                self.pointer_on_chrome.get() || self.pointer_on_status.get(),
                self.open_menus.get() > 0,
            )
        {
            return;
        }
        for widget in &self.chrome {
            widget.add_css_class("invisible");
            widget.set_can_target(false);
        }
        // The pointer goes with them; the chrome had to be marked hidden
        // first, since that is what update_cursor reads.
        self.update_cursor();
        // A hidden overlay must not keep polling the pipeline.
        self.stop_transport_tick();
    }

    /// Flash the current video position after a seek (FR-10.5).
    fn flash_progress(self: &Rc<Self>) {
        if let Some((position, duration)) = self.with_video(Player::progress).flatten() {
            self.flash(&format!(
                "{} / {}",
                format_time(position),
                format_time(duration)
            ));
        }
    }

    fn change_volume(self: &Rc<Self>, delta: f64) {
        if let Some(volume) = self.with_video(|player| player.add_volume(delta)) {
            self.flash(&format!("Volume {:.0}%", volume * 100.0));
        }
    }

    fn update_playback_rate(&self, rate: f64) {
        if self.displayed_rate.replace(rate) == rate {
            return;
        }

        self.speed_label.set_text(&format_playback_rate(rate));
        self.speed_action.set_state(&rate.to_variant());
        self.fitted_for.set(None);
    }

    fn set_playback_rate(self: &Rc<Self>, rate: f64) {
        match self.with_video(|player| player.set_playback_rate(rate)) {
            Some(Ok(rate)) => {
                self.update_playback_rate(rate);
                self.flash(&format_playback_rate(rate));
            }
            Some(Err(error)) => self.show_toast(&error.to_string()),
            None => {}
        }
    }

    fn step_playback_rate(self: &Rc<Self>, direction: i32) {
        let Some(current) = self.with_video(Player::playback_rate) else {
            return;
        };
        self.set_playback_rate(adjacent_playback_rate(current, direction));
    }

    /// Brief top-left indicator: zoom level and edge cues (FR-4.4, FR-3.3).
    fn flash(self: &Rc<Self>, text: &str) {
        self.indicator.set_text(text);
        self.indicator.remove_css_class("invisible");
        reset_timer(
            &self.indicator_timer,
            FLASH_TIMEOUT,
            clone!(
                #[strong(rename_to = app)]
                self,
                move || {
                    app.indicator.add_css_class("invisible");
                }
            ),
        );
    }

    /// Replace transient feedback and retire a previously focused Undo control safely.
    fn show_toast(self: &Rc<Self>, text: &str) {
        self.toast_label.set_text(text);
        self.set_control_visible(&self.toast_undo, false);
        self.toast_undo_id.set(None);
        self.update_undo_enabled();
        self.toast_revealer.set_reveal_child(true);
        reset_timer(
            &self.toast_timer,
            TOAST_TIMEOUT,
            clone!(
                #[strong(rename_to = app)]
                self,
                move || {
                    app.hide_toast();
                }
            ),
        );
    }

    /// Offer the exact pending Undo operation until its bounded recovery deadline.
    fn show_undo_toast(self: &Rc<Self>, text: &str, id: UndoId) {
        self.toast_label.set_text(text);
        self.set_control_visible(&self.toast_undo, true);
        self.toast_undo_id.set(Some(id));
        self.update_undo_enabled();
        self.toast_revealer.set_reveal_child(true);
        reset_timer(
            &self.toast_timer,
            TOAST_TIMEOUT,
            clone!(
                #[strong(rename_to = app)]
                self,
                move || app.hide_toast()
            ),
        );
        reset_timer(
            &self.undo_timer,
            TOAST_TIMEOUT,
            clone!(
                #[strong(rename_to = app)]
                self,
                move || {
                    let expired = app.operations.borrow_mut().expire_undo(id);
                    if expired {
                        if app.toast_undo_id.get() == Some(id) {
                            app.hide_toast();
                        } else {
                            app.update_undo_enabled();
                        }
                    }
                }
            ),
        );
    }

    /// Return focus before retiring the transient feedback and its Undo button.
    fn hide_toast(&self) {
        if self.focus_is_inside(&self.toast_revealer) {
            self.view.grab_focus();
        }
        self.toast_revealer.set_reveal_child(false);
        self.toast_undo_id.set(None);
        self.update_undo_enabled();
    }

    fn update_undo_enabled(&self) {
        self.sync_action_enabled();
    }

    // ----- actions and input -------------------------------------------

    /// Snapshot command eligibility without retaining borrows across GTK callbacks.
    fn workspace_state(&self) -> WorkspaceState {
        let media = match &*self.media.borrow() {
            MediaState::Empty => Media::Empty,
            MediaState::Loading { .. } => Media::Loading,
            MediaState::Image { decoded, .. } if matches!(&**decoded, Decoded::Animated { .. }) => {
                Media::AnimatedImage
            }
            MediaState::Image { decoded, .. } => Media::Image {
                markup_available: matches!(&**decoded, Decoded::Static { .. }),
            },
            MediaState::Video(_) => Media::Video,
            MediaState::Error(_) => Media::Error,
        };
        let markup = self.view.markup_status();
        WorkspaceState {
            media,
            has_navigation: !self.navigation.borrow().is_empty() || self.media.borrow().detached(),
            can_trash: self.media.borrow().source_path().is_some(),
            can_handoff: self.media.borrow().source_path().is_some()
                && self.handoff.borrow().is_none()
                && !self.shutting_down.get(),
            pannable: self.view.is_pannable(),
            marking: self.view.is_marking_up(),
            markup_draft: self.view.markup_has_draft(),
            markup_shapes: markup.is_some_and(|status| status.shape_count > 0),
            markup_can_copy: markup.is_some_and(|status| status.shape_count > 0)
                && !self.view.markup_has_draft(),
            markup_can_undo: markup.is_some_and(|status| status.can_undo),
            can_save: self.can_save(),
            can_undo_trash: !self.media.borrow().detached() && self.operations.borrow().has_undo(),
            help_visible: self.help_visible(),
            fullscreen: self.win.is_fullscreen(),
        }
    }

    /// Apply typed action policy, transferring focus before GTK disables its target.
    fn sync_action_enabled(&self) {
        // GTK may clear focus as soon as an action becomes insensitive.
        // Resolve the focused actionable before changing any enabled state.
        let mut widget = RootExt::focus(&self.win);
        let mut focused_action = None;
        while let Some(current) = widget {
            if let Ok(actionable) = current.clone().dynamic_cast::<gtk::Actionable>()
                && let Some(name) = actionable.action_name()
            {
                focused_action = Some(name);
                break;
            }
            widget = current.parent();
        }
        let state = self.workspace_state();
        for action in Action::all() {
            let Some(registered) = self.win.lookup_action(action.name()) else {
                continue;
            };
            let Ok(simple) = registered.downcast::<gio::SimpleAction>() else {
                continue;
            };
            let enabled = action.enabled(state);
            if !enabled && focused_action.as_deref() == Some(action.detailed_name().as_str()) {
                self.view.grab_focus();
            }
            simple.set_enabled(enabled);
        }
    }

    fn dispatch_action(self: &Rc<Self>, action: Action) {
        let Some(command) = action.resolve(self.workspace_state()) else {
            return;
        };
        self.execute_command(command);
    }

    fn dispatch_subtitle(self: &Rc<Self>, choice: SubtitleChoice) {
        if let Some(command) =
            Action::SubtitleSelect.resolve_subtitle(self.workspace_state(), choice)
        {
            self.execute_command(command);
        }
    }

    fn dispatch_audio(self: &Rc<Self>, choice: AudioChoice) {
        if let Some(command) = Action::AudioSelect.resolve_audio(self.workspace_state(), choice) {
            self.execute_command(command);
        }
    }

    fn dispatch_speed(self: &Rc<Self>, rate: f64) {
        if let Some(command) = Action::SpeedSet.resolve_speed(self.workspace_state(), rate) {
            self.execute_command(command);
        }
    }

    /// Execute a command already resolved through the shared Workspace action policy.
    fn execute_command(self: &Rc<Self>, command: Command) {
        match command {
            Command::OpenFile => self.choose_media_file(),
            Command::OpenFolder => self.choose_folder(),
            Command::ShowInFiles => self.start_handoff(handoff::Handoff::ShowInFiles),
            Command::OpenWith => self.start_handoff(handoff::Handoff::OpenWith),
            Command::Pan(direction) => {
                let (dx, dy) = direction.delta();
                self.view
                    .pan_by(-f64::from(dx) * PAN_STEP, -f64::from(dy) * PAN_STEP);
            }
            Command::Next => self.navigate(Direction::Next),
            Command::Previous => self.navigate(Direction::Previous),
            Command::First => self.show_index(0, Arrival::Direct),
            Command::Last => {
                let index = self.navigation.borrow().len().saturating_sub(1);
                self.show_index(index, Arrival::Direct);
            }
            Command::ToggleAnimation => {
                if let Some(playback) = self.animation.borrow().as_ref() {
                    playback.toggle();
                    self.flash(if playback.paused() { "Paused" } else { "Play" });
                }
                self.update_control_mode();
            }
            Command::TogglePlayback => match self.with_video(Player::toggle_pause) {
                Some(Ok(true)) => {
                    self.start_idle_inhibition();
                    self.flash("Play");
                }
                Some(Ok(false)) => {
                    self.set_idle_inhibited(false);
                    self.flash("Paused");
                }
                Some(Err(error)) => {
                    eprintln!("kina: playback command: {error}");
                    self.show_toast("Could not change playback. Try opening the video again.");
                }
                None => {}
            },
            Command::Seek(direction) => {
                self.with_video(|player| {
                    player.seek_by(f64::from(direction.sign()) * SEEK_STEP_SECONDS)
                });
                self.flash_progress();
            }
            Command::StepSpeed(direction) => {
                self.step_playback_rate(i32::from(direction.sign()));
            }
            Command::ResetSpeed => self.set_playback_rate(1.0),
            Command::ToggleMute => match self.with_video(Player::toggle_mute) {
                Some(true) => self.flash("Muted"),
                Some(false) => self.flash("Sound on"),
                None => {}
            },
            Command::OpenSubtitle => self.choose_external_subtitle(),
            Command::ToggleSubtitles => {
                let snapshot = self.with_video(Player::toggle_subtitles);
                if let Some(snapshot) = snapshot
                    && !snapshot.tracks.is_empty()
                {
                    self.update_subtitles(snapshot.clone());
                    self.flash_subtitle_choice(&snapshot);
                }
            }
            Command::CycleSubtitles => {
                let snapshot = self.with_video(Player::cycle_subtitles);
                if let Some(snapshot) = snapshot
                    && !snapshot.tracks.is_empty()
                {
                    self.update_subtitles(snapshot.clone());
                    self.flash_subtitle_choice(&snapshot);
                }
            }
            Command::SelectSubtitle(choice) => {
                let Some(changed) = self.with_video(|player| player.choose_subtitle(choice)) else {
                    return;
                };
                if changed && let Some(snapshot) = self.with_video(Player::subtitle_snapshot) {
                    self.update_subtitles(snapshot.clone());
                    self.flash_subtitle_choice(&snapshot);
                }
            }
            Command::SelectAudio(choice) => {
                let Some(changed) = self.with_video(|player| player.choose_audio(choice)) else {
                    return;
                };
                if changed && let Some(snapshot) = self.with_video(Player::audio_snapshot) {
                    self.update_audio(snapshot.clone());
                    self.flash_audio_choice(&snapshot);
                }
            }
            Command::SetSpeed(rate) => self.set_playback_rate(rate.get()),
            Command::ChangeVolume(direction) => {
                self.change_volume(f64::from(direction.sign()) * 0.1);
            }
            Command::SetVolume(volume) => {
                self.with_video(|player| player.set_volume(volume));
            }
            Command::ZoomIn => self.view.zoom_by(1.25, None),
            Command::ZoomOut => self.view.zoom_by(0.8, None),
            Command::ZoomFit => self.view.zoom_fit(),
            Command::ZoomActual => self.view.zoom_to(1.0, None),
            Command::ZoomToggle => self.view.toggle_fit_actual(),
            Command::Rotate(turn) => self.view.rotate_view(turn.count()),
            Command::ResetRotation => {
                self.view.reset_rotation();
                self.update_save_enabled();
                self.update_rotation_controls();
            }
            Command::ToggleMarkup => self.toggle_markup(),
            Command::MarkupBox => self.view.set_markup_tool(MarkupTool::Box),
            Command::MarkupArrow => self.view.set_markup_tool(MarkupTool::Arrow),
            Command::CopyMarkup => self.copy_markup(),
            Command::ClearMarkup => {
                self.view.clear_markup();
            }
            Command::Save => self.save_rotation(),
            Command::Trash => self.trash_current(),
            Command::MarkupUndo => {
                self.view.undo_markup();
                self.update_undo_enabled();
            }
            Command::TrashUndo => self.undo_trash(),
            Command::ToggleFullscreen => {
                if self.win.is_fullscreen() {
                    self.win.unfullscreen();
                } else {
                    self.win.fullscreen();
                }
            }
            Command::ToggleHelp => self.set_help_visible(!self.help_visible()),
            Command::CancelMarkupDraft => {
                self.view.cancel_markup_draft();
                self.update_undo_enabled();
            }
            Command::CancelMarkup => {
                self.view.cancel_markup();
                self.update_control_mode();
                self.update_save_enabled();
                self.show_chrome();
                self.update_cursor();
            }
            Command::HideHelp => self.set_help_visible(false),
            Command::LeaveFullscreen => self.win.unfullscreen(),
            Command::Close => self.win.close(),
        }
    }
}

// ----- helpers ----------------------------------------------------------

/// Direct opens cover both directions. A step predicts two images along
/// the path of travel, falling back to the other side at a boundary or video.
fn prefetch_paths(
    navigation: &Navigation,
    index: usize,
    arrival: Arrival,
    wrap: bool,
) -> [Option<&Path>; 2] {
    let image = |candidate: Option<usize>| {
        candidate
            .filter(|&i| i != index)
            .and_then(|i| navigation.get(i))
            .filter(|path| !config::is_video(path))
    };
    let previous = navigation.prev_from(index, wrap);
    let next = navigation.next_from(index, wrap);
    let (ahead, behind, second) = match arrival {
        Arrival::Step {
            direction: Direction::Next,
            ..
        } => (
            next,
            previous,
            next.and_then(|i| navigation.next_from(i, wrap)),
        ),
        Arrival::Step {
            direction: Direction::Previous,
            ..
        } => (
            previous,
            next,
            previous.and_then(|i| navigation.prev_from(i, wrap)),
        ),
        Arrival::Direct | Arrival::Refresh => (previous, next, None),
    };

    match image(ahead) {
        Some(first) => [Some(first), image(second).or_else(|| image(behind))],
        None => [image(behind), None],
    }
}

fn cache_budget_bytes(mebibytes: u32) -> usize {
    usize::try_from(mebibytes)
        .unwrap_or(usize::MAX)
        .saturating_mul(1024 * 1024)
}

fn svg_render_size(nominal: (f64, f64), zoom: f64) -> (u32, u32) {
    (
        svg_render_dimension(nominal.0 * zoom),
        svg_render_dimension(nominal.1 * zoom),
    )
}

fn svg_render_dimension(value: f64) -> u32 {
    if !value.is_finite() {
        return 1;
    }
    // The value is finite, positive and within u32 before crossing the
    // glycin FFI boundary.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let dimension = value.round().clamp(1.0, f64::from(loader::SVG_RENDER_MAX)) as u32;
    dimension
}

fn valid_media_size(size: (f64, f64)) -> bool {
    size.0.is_finite() && size.1.is_finite() && size.0 > 0.0 && size.1 > 0.0
}

/// GDK bounds carry the platform's usable area; monitor geometry limits
/// backends that instead report the union of all outputs. Both are logical px.
fn initial_media_size(
    media: (f64, f64),
    scale: f64,
    bounds: (i32, i32),
    monitor: Option<(i32, i32)>,
) -> Option<(i32, i32)> {
    if !valid_media_size(media) || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let bound =
        |available: i32, monitor: Option<i32>| match (available > 0, monitor.filter(|n| *n > 0)) {
            (true, Some(monitor)) => Some(available.min(monitor)),
            (true, None) => Some(available),
            (false, monitor) => monitor,
        };
    let width = bound(bounds.0, monitor.map(|m| m.0))?;
    let height = bound(bounds.1, monitor.map(|m| m.1))?;
    let cap = (
        (f64::from(width) * 0.85).floor().max(1.0),
        (f64::from(height) * 0.85).floor().max(1.0),
    );
    let media = (media.0 / scale, media.1 / scale);
    let fit = (cap.0 / media.0).min(cap.1 / media.1).min(1.0);
    // Minimum convenience sizes must never defeat the monitor cap.
    Some((
        window_dimension((media.0 * fit).max(200.0).min(cap.0), 1),
        window_dimension((media.1 * fit).max(150.0).min(cap.1), 1),
    ))
}

fn window_dimension(value: f64, minimum: i32) -> i32 {
    if !value.is_finite() {
        return minimum;
    }
    // GTK accepts i32 logical dimensions. Validate the floating-point
    // calculation before the final FFI conversion.
    #[allow(clippy::cast_possible_truncation)]
    let dimension = value.round().clamp(f64::from(minimum), f64::from(i32::MAX)) as i32;
    dimension
}

/// Set a button's icon only when it actually changes — this runs from the
/// per-frame transport tick.
fn set_icon(button: &gtk::Button, icon: &str) {
    if button.icon_name().as_deref() != Some(icon) {
        button.set_icon_name(icon);
    }
}

fn format_playback_rate(rate: f64) -> String {
    let value = format!("{rate:.2}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string();
    format!("{value}×")
}

fn adjacent_playback_rate(current: f64, direction: i32) -> f64 {
    let index = PLAYBACK_RATES
        .iter()
        .position(|rate| (*rate - current).abs() < f64::EPSILON)
        .unwrap_or_else(|| {
            PLAYBACK_RATES
                .iter()
                .enumerate()
                .min_by(|(_, left), (_, right)| {
                    (**left - current)
                        .abs()
                        .total_cmp(&(**right - current).abs())
                })
                .map_or(2, |(index, _)| index)
        });
    let next = if direction < 0 {
        index.saturating_sub(1)
    } else {
        (index + 1).min(PLAYBACK_RATES.len() - 1)
    };
    PLAYBACK_RATES[next]
}

fn append_choice_item(menu: &gio::Menu, action: &str, label: &str, target: &str) {
    let item = gio::MenuItem::new(Some(label), None);
    item.set_action_and_target_value(Some(action), Some(&target.to_variant()));
    menu.append_item(&item);
}

fn rebuild_audio_menu(menu: &gio::Menu, snapshot: &AudioSnapshot) {
    menu.remove_all();
    append_choice_item(
        menu,
        &Action::AudioSelect.detailed_name(),
        "Automatic",
        "auto",
    );
    for track in &snapshot.tracks {
        let target = AudioChoice::Track(track.id.clone()).action_target();
        append_choice_item(
            menu,
            &Action::AudioSelect.detailed_name(),
            &track.label,
            &target,
        );
    }
}

fn rebuild_audio_context(context: &gio::Menu, audio: &gio::Menu, video: bool, track_count: usize) {
    if (context.n_items() > 0) == (video && track_count > 1) {
        return;
    }
    context.remove_all();
    if video && track_count > 1 {
        context.append_submenu(Some("Audio Track"), audio);
    }
}

fn append_subtitle_item(menu: &gio::Menu, label: &str, target: &str) {
    append_choice_item(menu, &Action::SubtitleSelect.detailed_name(), label, target);
}

fn append_subtitle_track(menu: &gio::Menu, track: &SubtitleTrack) {
    let target = SubtitleChoice::Track(track.id.clone()).action_target();
    append_subtitle_item(menu, &track.label, &target);
}

fn rebuild_subtitle_menu(menu: &gio::Menu, snapshot: &SubtitleSnapshot) {
    menu.remove_all();
    menu.append(
        Some("Add External Subtitle…"),
        Some(&Action::SubtitleOpen.detailed_name()),
    );
    if snapshot.tracks.is_empty() {
        return;
    }
    let choices = gio::Menu::new();
    append_subtitle_item(&choices, "Automatic", "auto");
    append_subtitle_item(&choices, "Off", "off");
    for track in &snapshot.tracks {
        append_subtitle_track(&choices, track);
    }
    menu.append_section(None, &choices);
}

fn rebuild_subtitle_context(context: &gio::Menu, subtitles: &gio::Menu, video: bool) {
    if (context.n_items() > 0) == video {
        return;
    }
    context.remove_all();
    if video {
        context.append_submenu(Some("Subtitles"), subtitles);
    }
}

fn rebuild_tracks_menu(
    tracks_menu: &gio::Menu,
    subtitle_menu: &gio::Menu,
    audio_menu: &gio::Menu,
    audio_track_count: usize,
) {
    tracks_menu.remove_all();
    tracks_menu.append_submenu(Some("Subtitles"), subtitle_menu);
    if audio_track_count > 1 {
        tracks_menu.append_submenu(Some("Audio Track"), audio_menu);
    }
}

#[allow(clippy::too_many_arguments)]
fn rebuild_overflow_menu(
    overflow: &gio::Menu,
    overflow_rotate_left: bool,
    video: bool,
    overflow_speed: bool,
    overflow_tracks: bool,
    speed_menu: &gio::Menu,
    subtitle_menu: &gio::Menu,
    audio_menu: &gio::Menu,
    audio_track_count: usize,
) {
    overflow.remove_all();
    if overflow_rotate_left {
        overflow.append(
            Some("Rotate Left"),
            Some(&Action::RotateCounterclockwise.detailed_name()),
        );
    }
    if video && (overflow_speed || overflow_tracks) {
        let settings = gio::Menu::new();
        if overflow_speed {
            settings.append_submenu(Some("Playback Speed"), speed_menu);
        }
        if overflow_tracks {
            settings.append_submenu(Some("Subtitles"), subtitle_menu);
            if audio_track_count > 1 {
                settings.append_submenu(Some("Audio Track"), audio_menu);
            }
        }
        overflow.append_submenu(Some("Settings"), &settings);
    }
}

fn clear_box_children(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn add_metadata_row(container: &gtk::Box, key: &str, value: &str) -> gtk::Label {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let key_label = gtk::Label::new(Some(key));
    key_label.set_halign(gtk::Align::Start);
    key_label.set_valign(gtk::Align::Start);
    key_label.add_css_class("metadata-key");
    let value_label = gtk::Label::new(Some(value));
    value_label.set_halign(gtk::Align::Start);
    value_label.set_hexpand(true);
    value_label.set_wrap(true);
    value_label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    value_label.set_max_width_chars(30);
    value_label.set_selectable(true);
    row.append(&key_label);
    row.append(&value_label);
    container.append(&row);
    value_label
}

fn format_file_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let size = bytes as f64;
    if size >= GIB {
        format!("{:.1} GiB", size / GIB)
    } else if size >= MIB {
        format!("{:.1} MiB", size / MIB)
    } else if size >= KIB {
        format!("{:.1} KiB", size / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn rebuild_markup_context(context: &gio::Menu, available: bool) {
    if (context.n_items() > 0) == available {
        return;
    }
    context.remove_all();
    if available {
        context.append(Some("Quick Markup"), Some(&Action::Markup.detailed_name()));
    }
}

/// Recognise common subtitle extensions that are deliberately outside the
/// supported SRT/WebVTT boundary, so dropping one reports non-modally rather
/// than replacing the current video with an unsupported-file error.
fn looks_like_subtitle(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["ass", "ssa", "sub", "smi", "sami", "ttml"]
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
}

/// One authoritative chooser filter for every extension that the folder
/// model accepts. `add_suffix` matches case-insensitively, like config's
/// extension checks, and avoids a runtime loader query on startup.
fn supported_media_filter() -> gtk::FileFilter {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Supported Media"));
    for extension in supported_media_extensions() {
        filter.add_suffix(extension);
    }
    filter
}

fn supported_media_extensions() -> impl Iterator<Item = &'static str> {
    config::IMAGE_EXTENSIONS
        .iter()
        .chain(config::VIDEO_EXTENSIONS)
        .copied()
}

fn dialog_was_cancelled(error: &glib::Error) -> bool {
    error.matches(gtk::DialogError::Cancelled)
        || error.matches(gtk::DialogError::Dismissed)
        || error.matches(gio::IOErrorEnum::Cancelled)
}

fn dialog_initial_folder_path(current: Option<&Path>) -> Option<PathBuf> {
    let path = current?;
    if path.is_dir() {
        Some(path.to_path_buf())
    } else {
        path.parent().map(Path::to_path_buf)
    }
}

/// Where a decode failure at `idx` sends us: onward in the direction of
/// travel, or `None` to stop and show the error (FR-2.5).
fn skip_target(navigation: &Navigation, idx: usize, arrival: Arrival, wrap: bool) -> Option<usize> {
    let Arrival::Step { direction, budget } = arrival else {
        return None;
    };
    if budget == 0 {
        return None;
    }
    match direction {
        Direction::Next => navigation.next_from(idx, wrap),
        Direction::Previous => navigation.prev_from(idx, wrap),
    }
}

/// Explain why a directly requested path was excluded from the folder.
/// Keeping the distinctions here prevents a vanished download from
/// being mislabeled as an unsupported format (FR-1.4).
fn excluded_path_message(path: &Path) -> String {
    match path.try_exists() {
        Ok(false) => "file does not exist".to_owned(),
        Err(e) => format!("cannot access path: {e}"),
        Ok(true) if !config::is_supported(path) => "unsupported file type".to_owned(),
        Ok(true) => "not a regular file".to_owned(),
    }
}

/// Which window edge a point belongs to, given the window size. Corners
/// win over sides so the diagonal grabs stay reachable.
fn resize_edge_at(x: f64, y: f64, w: f64, h: f64) -> Option<gdk::SurfaceEdge> {
    let (left, right) = (x <= RESIZE_MARGIN, x >= w - RESIZE_MARGIN);
    let (top, bottom) = (y <= RESIZE_MARGIN, y >= h - RESIZE_MARGIN);
    Some(match (left, right, top, bottom) {
        (true, _, true, _) => gdk::SurfaceEdge::NorthWest,
        (_, true, true, _) => gdk::SurfaceEdge::NorthEast,
        (true, _, _, true) => gdk::SurfaceEdge::SouthWest,
        (_, true, _, true) => gdk::SurfaceEdge::SouthEast,
        (true, ..) => gdk::SurfaceEdge::West,
        (_, true, ..) => gdk::SurfaceEdge::East,
        (_, _, true, _) => gdk::SurfaceEdge::North,
        (_, _, _, true) => gdk::SurfaceEdge::South,
        _ => return None,
    })
}

/// The cursor to show: the resize arrow wins wherever there is an edge to
/// grab, except during an already-owned pan. Markup and active pan stay
/// visible; an idle grab cursor follows the configured hide policy.
fn cursor_name(
    edge: Option<gdk::SurfaceEdge>,
    canvas_cursor: Option<&'static str>,
    chrome_visible: bool,
    hide_cursor: bool,
) -> Option<&'static str> {
    match edge {
        _ if canvas_cursor == Some("grabbing") => canvas_cursor,
        Some(edge) => Some(edge_cursor_name(edge)),
        None if canvas_cursor == Some("crosshair") => canvas_cursor,
        // Only once the controls are gone: a pointer that vanishes while
        // there are still buttons to aim at is just lost.
        None if hide_cursor && !chrome_visible => Some("none"),
        None => canvas_cursor,
    }
}

fn edge_cursor_name(edge: gdk::SurfaceEdge) -> &'static str {
    match edge {
        gdk::SurfaceEdge::NorthWest => "nw-resize",
        gdk::SurfaceEdge::North => "n-resize",
        gdk::SurfaceEdge::NorthEast => "ne-resize",
        gdk::SurfaceEdge::West => "w-resize",
        gdk::SurfaceEdge::East => "e-resize",
        gdk::SurfaceEdge::SouthWest => "sw-resize",
        gdk::SurfaceEdge::SouthEast => "se-resize",
        _ => "s-resize",
    }
}

fn position_text(index: usize, total: usize) -> String {
    format!("{} of {total}", index + 1)
}

const fn chrome_is_held(scrubbing: bool, pointer_on_chrome: bool, menu_open: bool) -> bool {
    scrubbing || pointer_on_chrome || menu_open
}

const fn save_control_visible(can_save: bool, rotation: u8) -> bool {
    can_save && rotation != 0
}

/// `M:SS`, or `H:MM:SS` from the first hour (FR-10.5).
fn format_time(secs: f64) -> String {
    format_seconds(rounded_seconds(secs))
}

fn rounded_seconds(secs: f64) -> u64 {
    Duration::try_from_secs_f64(secs.max(0.0).round()).map_or(0, |value| value.as_secs())
}

fn format_seconds(s: u64) -> String {
    let (h, m, s) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// One-shot timer slot where scheduling again supersedes the pending
/// timer. The slot is cleared from inside the callback because a fired
/// source auto-removes — removing its id later would log a critical.
#[derive(Default, Clone)]
struct TimerSlot(Rc<RefCell<Option<glib::SourceId>>>);

impl TimerSlot {
    fn is_active(&self) -> bool {
        self.0.borrow().is_some()
    }

    fn cancel(&self) {
        if let Some(id) = self.0.borrow_mut().take() {
            id.remove();
        }
    }
}

fn reset_timer(slot: &TimerSlot, after: Duration, f: impl FnOnce() + 'static) {
    slot.cancel();
    let inner = slot.0.clone();
    let id = glib::timeout_add_local_once(after, move || {
        inner.borrow_mut().take();
        f();
    });
    *slot.0.borrow_mut() = Some(id);
}

#[cfg(test)]
mod tests {
    use super::{
        Action, Arrival, Direction, SEEK_STEP_SECONDS, SKIP_BUDGET, adjacent_playback_rate,
        cache_budget_bytes, chrome_is_held, dialog_initial_folder_path, dialog_was_cancelled,
        excluded_path_message, format_playback_rate, format_time, initial_media_size,
        looks_like_subtitle, position_text, rebuild_audio_context, rebuild_audio_menu,
        rebuild_markup_context, rebuild_subtitle_context, rebuild_subtitle_menu, resize_edge_at,
        save_control_visible, skip_target, supported_media_extensions, svg_render_dimension,
        window_dimension,
    };

    use super::assembly::playback_speed_menu;
    use super::operation::{Coordinator as OperationCoordinator, UndoDisposition, UndoEffect};

    use crate::config::{Sort, SortOrder};
    use crate::folder::{FileSnapshot, Folder, Navigation, RemovalOutcome, SnapshotKind};
    use crate::loader;
    use crate::player::{
        AudioChoice, AudioSnapshot, AudioTrack, SubtitleChoice, SubtitleSnapshot, SubtitleTrack,
    };
    use gtk4::gdk::SurfaceEdge;
    use gtk4::glib::value::ToValue;
    use gtk4::prelude::{FileExt, MenuModelExt};
    use std::path::PathBuf;

    fn by_name() -> Sort {
        Sort {
            order: SortOrder::Name,
            reverse: false,
        }
    }

    /// A three-image folder on disk, which is what `Folder` reads.
    fn folder_of(name: &str, files: &[&str]) -> (std::path::PathBuf, Folder) {
        let dir = std::env::temp_dir().join(format!("kina-window-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in files {
            std::fs::File::create(dir.join(f)).unwrap();
        }
        let folder = Folder::scan(
            &dir,
            Sort {
                order: SortOrder::Name,
                reverse: false,
            },
        )
        .unwrap();
        (dir, folder)
    }

    fn navigation_of(name: &str, files: &[&str]) -> (std::path::PathBuf, Navigation) {
        let (dir, folder) = folder_of(name, files);
        let mut navigation = Navigation::default();
        navigation.install(folder);
        (dir, navigation)
    }

    #[test]
    #[ignore = "requires a GNOME/Wayland session; run with --ignored --exact"]
    fn middle_button_moves_window_and_click_toggles_only_on_release() {
        use super::*;
        gtk::init().expect("GNOME/Wayland test requires GTK");
        let gtk_app = gtk::Application::builder()
            .application_id("io.github.TheRealShek.Kina.PointerTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        gtk_app.register(gio::Cancellable::NONE).unwrap();
        let app = App::new(&gtk_app, Config::default());
        let controllers = app.win.observe_controllers();
        let mut drag_buttons = Vec::new();
        let mut middle_click = None;
        for i in 0..controllers.n_items() {
            let controller = controllers.item(i).unwrap();
            if let Some(drag) = controller.downcast_ref::<gtk::GestureDrag>() {
                drag_buttons.push(drag.button());
            }
            if let Some(click) = controller.downcast_ref::<gtk::GestureClick>()
                && click.button() == gdk::BUTTON_MIDDLE
            {
                middle_click = Some(click.clone());
            }
        }
        drag_buttons.sort_unstable();
        assert_eq!(
            drag_buttons,
            [gdk::BUTTON_PRIMARY, gdk::BUTTON_MIDDLE],
            "window must have primary resize and middle move gestures"
        );
        let texture = gdk::MemoryTexture::new(
            1,
            1,
            gdk::MemoryFormat::R8g8b8,
            &glib::Bytes::from_static(&[0, 0, 0]),
            3,
        );
        app.view.allocate(400, 300, -1, None);
        app.view
            .show_texture(texture.upcast(), Some((800.0, 600.0)));
        assert!(!app.view.is_pannable());
        let click = middle_click.expect("middle click must remain available");
        click.emit_by_name::<()>("pressed", &[&1_i32, &100.0_f64, &100.0_f64]);
        assert!(
            !app.view.is_pannable(),
            "pressing to move must not change zoom"
        );
        click.emit_by_name::<()>("released", &[&1_i32, &100.0_f64, &100.0_f64]);
        assert!(
            app.view.is_pannable(),
            "a plain click still toggles actual size"
        );
    }

    #[test]
    #[ignore = "requires a GNOME/Wayland session; run with --ignored --exact"]
    fn subtitle_failure_clears_video_controls_and_idle_inhibition() {
        use super::*;
        gtk::init().expect("GNOME/Wayland test requires GTK");
        let gtk_app = gtk::Application::builder()
            .application_id("io.github.TheRealShek.Kina.FailureTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        gtk_app.register(gio::Cancellable::NONE).unwrap();
        for transition in [
            gstreamer::StateChange::ReadyToNull,
            gstreamer::StateChange::PausedToPlaying,
        ] {
            crate::player::tests::with_player(|player, pipeline| {
                let app = App::new(&gtk_app, Config::default());
                let video = PathBuf::from("/tmp/kina-failure-test.mp4");
                player.play(&video, None).unwrap();
                *app.media.borrow_mut() = MediaState::Video(video);
                *app.player.borrow_mut() = Some(Rc::new(player));
                app.set_idle_inhibited(true);
                app.update_control_mode();
                let subtitle = tempfile::Builder::new().suffix(".srt").tempfile().unwrap();
                pipeline.refuse_transition(Some(transition));
                app.attach_subtitle(subtitle.path());
                wait_for_subtitle_validation(&app);
                assert!(matches!(&*app.media.borrow(), MediaState::Error(_)));
                assert!(app.inhibit_cookie.get().is_none());
                assert!(!app.is_video_showing());
                assert!(!app.seek_bar.is_visible());
                pipeline.refuse_transition(None);
                gstreamer::prelude::ElementExt::set_state(&pipeline, gstreamer::State::Null)
                    .unwrap();
                app.win.close();
            });
        }
    }

    fn wait_for_subtitle_validation(app: &super::App) {
        use super::*;
        glib::MainContext::ref_thread_default().block_on(async {
            let start = std::time::Instant::now();
            while !app.subtitle_attachments.borrow().is_idle() {
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "subtitle validation stalled"
                );
                glib::timeout_future(Duration::from_millis(2)).await;
            }
        });
    }

    #[test]
    #[ignore = "requires Wayland; uses an unmapped window and a test pipeline"]
    fn subtitle_drop_validation_and_lifecycle() {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        gtk::init().unwrap();
        let gtk_app = gtk::Application::builder()
            .application_id("io.github.TheRealShek.Kina.SubtitleTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        gtk_app.register(gio::Cancellable::NONE).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("blocked.srt");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &fifo,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
            0,
        )
        .unwrap();
        let unreadable = dir.path().join("unreadable.vtt");
        std::fs::write(&unreadable, "subtitle").unwrap();
        std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000)).unwrap();
        let valid = dir.path().join("valid.srt");
        std::fs::write(&valid, "1\n00:00:00,000 --> 00:00:10,000\nSubtitle\n").unwrap();

        crate::player::tests::with_player(|player, _| {
            let app = App::new(&gtk_app, Config::default());
            let video = PathBuf::from("/tmp/subtitle-test.mp4");
            player.play(&video, None).unwrap();
            *app.media.borrow_mut() = MediaState::Video(video);
            let player = Rc::new(player);
            *app.player.borrow_mut() = Some(player.clone());
            for (path, reason) in [(&fifo, "regular"), (&unreadable, "permission")] {
                assert!(app.handle_dropped_files(vec![gio::File::for_path(path)]));
                wait_for_subtitle_validation(&app);
                assert!(app.toast_label.text().contains(reason));
                assert!(player.has_video());
                assert!(player.is_playing());
                assert!(!player.has_external_subtitle());
            }
            assert!(app.handle_dropped_files(vec![gio::File::for_path(&valid)]));
            wait_for_subtitle_validation(&app);
            assert!(player.has_external_subtitle());
            assert!(app.indicator.text().contains("valid.srt"));
            assert!(!app.win.is_visible());
            app.shutdown();
            app.win.close();
        });

        for shutdown in [false, true] {
            for path in [&valid, &unreadable] {
                crate::player::tests::with_player(|player, _| {
                    let app = App::new(&gtk_app, Config::default());
                    let video = PathBuf::from("/tmp/subtitle-test.mp4");
                    player.play(&video, None).unwrap();
                    *app.media.borrow_mut() = MediaState::Video(video.clone());
                    let player = Rc::new(player);
                    *app.player.borrow_mut() = Some(player.clone());
                    app.attach_subtitle(path);
                    // Supersede before GTK dispatches the validation result.
                    if shutdown {
                        app.shutdown();
                    } else {
                        app.stop_video();
                        app.navigation.borrow_mut().supersede();
                        player.play(&video, None).unwrap();
                    }
                    wait_for_subtitle_validation(&app);
                    assert!(!player.has_external_subtitle());
                    assert!(app.toast_label.text().is_empty());
                    assert!(!app.win.is_visible());
                    app.shutdown();
                    app.win.close();
                });
            }
        }
    }

    #[test]
    fn initial_size_uses_compositor_work_area_and_selected_monitor() {
        // The window is on a small second monitor, not the large first output.
        assert_eq!(
            initial_media_size((4000.0, 3000.0), 1.0, (3840, 2160), Some((1280, 720))),
            Some((816, 612))
        );
        // Shell reservations further reduce the same monitor's usable height.
        assert_eq!(
            initial_media_size((4000.0, 3000.0), 1.0, (1280, 680), Some((1280, 720))),
            Some((771, 578))
        );
        // Before surface/monitor association, compositor bounds suffice.
        assert_eq!(
            initial_media_size((4000.0, 3000.0), 1.0, (1280, 680), None),
            Some((771, 578))
        );
        assert_eq!(
            initial_media_size((4000.0, 3000.0), 1.0, (0, 0), Some((1280, 720))),
            Some((816, 612))
        );
        assert_eq!(
            initial_media_size((4000.0, 3000.0), 1.0, (0, 0), None),
            None
        );
    }

    #[test]
    fn initial_size_is_pixel_exact_until_capped() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            assert_eq!(
                initial_media_size((600.0, 450.0), scale, (1920, 1080), None),
                Some(((600.0 / scale) as i32, (450.0 / scale) as i32))
            );
        }
        // The convenience minimum and rounding cannot cross the 85% cap.
        assert_eq!(
            initial_media_size((10.0, 10.0), 1.0, (100, 100), None),
            Some((85, 85))
        );
        assert_eq!(
            initial_media_size((1000.0, 1000.0), 1.0, (101, 101), None),
            Some((85, 85))
        );
        for media in [
            (0.0, 10.0),
            (-1.0, 10.0),
            (f64::NAN, 10.0),
            (10.0, f64::INFINITY),
        ] {
            assert_eq!(initial_media_size(media, 1.0, (1920, 1080), None), None);
        }
    }

    #[test]
    fn arrows_work_when_nothing_is_on_screen() {
        // Opening an unsupported file loads the folder but never lands on
        // an image, leaving the media state empty. The arrows used to go dead:
        // navigate() bailed out on the missing current index.
        let (dir, mut navigation) = navigation_of("nav", &["a.jpg", "b.jpg", "c.jpg"]);
        assert_eq!(
            navigation.next(false),
            Some(0),
            "right enters at the first image"
        );
        assert_eq!(navigation.prev(false), Some(2), "left enters at the last");
        // Normal stepping is unchanged.
        navigation.select(0).unwrap();
        assert_eq!(navigation.next(false), Some(1));
        navigation.select(2).unwrap();
        assert_eq!(navigation.next(false), None);
        assert_eq!(navigation.next(true), Some(0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn successful_trash_without_receipt_clears_the_previous_undo() {
        let (dir, mut navigation) = navigation_of("trash-no-receipt", &["a.jpg"]);
        navigation.select(0).unwrap();
        let mut operations = OperationCoordinator::default();
        let path = dir.join("a.jpg");
        let first = operations.start_trash(&navigation, &path).unwrap();
        operations.finish_test_trash(first);
        assert!(operations.has_undo());
        let second = operations.start_trash(&navigation, &path).unwrap();
        assert_eq!(
            operations.finish_trash(second, None),
            UndoDisposition::Unavailable
        );
        assert!(!operations.has_undo());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_trash_recovery_requires_the_original_media_generation() {
        let (dir, mut navigation) = navigation_of("trash-failure", &["a.mp4", "b.mp4"]);
        navigation.select(0).unwrap();
        let path = dir.join("a.mp4");
        let mut operations = OperationCoordinator::default();
        let token = operations.start_trash(&navigation, &path).unwrap();
        assert!(operations.trash_failure_applies(&token, &navigation));
        navigation.select(1).unwrap();
        assert!(!operations.trash_failure_applies(&token, &navigation));
        navigation.select(0).unwrap();
        assert!(
            !operations.trash_failure_applies(&token, &navigation),
            "returning to the same path is a newer session"
        );
        let set = navigation.set_id().unwrap();
        let before = navigation.generation();
        navigation.remove(&path);
        operations.observe_removal(set, &path, before, navigation.generation(), true);
        assert!(
            !operations.trash_failure_applies(&token, &navigation),
            "monitor removal must win"
        );
        navigation.install(
            Folder::scan(
                &dir,
                Sort {
                    order: SortOrder::Name,
                    reverse: false,
                },
            )
            .unwrap(),
        );
        navigation.select(0).unwrap();
        assert!(!operations.trash_failure_applies(&token, &navigation));
        operations.cancel_trash(&token);
        assert!(!operations.trash_failure_applies(&token, &navigation));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn undo_completion_after_navigation_keeps_the_current_media() {
        let (dir, mut navigation) =
            navigation_of("undo-after-navigation", &["a.jpg", "b.jpg", "c.jpg"]);
        let trashed = dir.join("a.jpg");
        navigation.select(0).unwrap();
        let set = navigation.set_id().unwrap();
        let mut operations = OperationCoordinator::default();
        let trash = operations.start_trash(&navigation, &trashed).unwrap();

        let before = navigation.generation();
        let RemovalOutcome::CurrentRemoved(Some(after_trash)) = navigation.remove(&trashed) else {
            panic!("trash must move to the nearest remaining item");
        };
        assert_eq!(after_trash.path, dir.join("b.jpg"));
        operations.observe_removal(set, &trashed, before, navigation.generation(), true);
        assert!(matches!(
            operations.finish_test_trash(trash),
            UndoDisposition::Offered(_)
        ));
        let undo = operations.begin_undo().unwrap();

        navigation.select(1).unwrap();
        let chosen_by_user = dir.join("c.jpg");
        assert_eq!(navigation.current_path(), Some(chosen_by_user.as_path()));

        std::fs::File::create(&trashed).unwrap();
        let restored = FileSnapshot::new(
            trashed.clone(),
            std::time::SystemTime::UNIX_EPOCH,
            SnapshotKind::Regular,
        );
        assert_eq!(
            operations.finish_undo(&undo, restored, &mut navigation),
            UndoEffect::Reconciled(None)
        );

        assert_eq!(
            navigation.current_path(),
            Some(chosen_by_user.as_path()),
            "a late Undo result must not replace media selected after Trash"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn trash_completion_after_navigation_updates_only_the_origin_set() {
        let (dir, mut navigation) =
            navigation_of("trash-after-navigation", &["a.jpg", "b.jpg", "c.jpg"]);
        let trashed = dir.join("a.jpg");
        navigation.select(0).unwrap();
        let mut operations = OperationCoordinator::default();
        let trash = operations.start_trash(&navigation, &trashed).unwrap();

        navigation.select(2).unwrap();
        let chosen_by_user = dir.join("c.jpg");
        assert!(operations.trash_applies(&trash, &navigation));
        assert_eq!(
            navigation.remove(&trashed),
            RemovalOutcome::CurrentPreserved
        );
        assert_eq!(navigation.current_path(), Some(chosen_by_user.as_path()));

        let (replacement_dir, replacement) = folder_of("trash-replacement", &["x.jpg"]);
        navigation.install(replacement);
        navigation.select(0).unwrap();
        assert!(!operations.trash_applies(&trash, &navigation));
        assert_eq!(
            navigation.current_path(),
            Some(replacement_dir.join("x.jpg").as_path())
        );
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&replacement_dir).unwrap();
    }

    #[test]
    fn trash_and_undo_reconcile_monitor_and_result_in_either_order() {
        for monitor_first in [false, true] {
            let name = if monitor_first {
                "monitor-first"
            } else {
                "result-first"
            };
            let (dir, mut navigation) = navigation_of(name, &["a.jpg", "b.jpg"]);
            let trashed = dir.join("a.jpg");
            navigation.select(0).unwrap();
            let set = navigation.set_id().unwrap();
            let mut operations = OperationCoordinator::default();
            let trash = operations.start_trash(&navigation, &trashed).unwrap();

            let apply_removal = |operations: &mut OperationCoordinator,
                                 navigation: &mut Navigation| {
                let before = navigation.generation();
                let outcome = navigation.remove(&trashed);
                let removed_current = matches!(outcome, RemovalOutcome::CurrentRemoved(_));
                operations.observe_removal(
                    set,
                    &trashed,
                    before,
                    navigation.generation(),
                    removed_current,
                );
            };

            if monitor_first {
                apply_removal(&mut operations, &mut navigation);
            }
            // The operation result also reconciles removal. The second
            // arrival becomes a harmless NotFound.
            apply_removal(&mut operations, &mut navigation);
            let UndoDisposition::Offered(_) = operations.finish_test_trash(trash) else {
                panic!("successful Trash must offer Undo");
            };
            if !monitor_first {
                apply_removal(&mut operations, &mut navigation);
            }
            assert_eq!(navigation.len(), 1);
            assert_eq!(navigation.current_path(), Some(dir.join("b.jpg").as_path()));

            let undo = operations.begin_undo().unwrap();
            std::fs::File::create(&trashed).unwrap();
            let snapshot = FileSnapshot::new(
                trashed.clone(),
                std::time::SystemTime::UNIX_EPOCH,
                SnapshotKind::Regular,
            );
            if monitor_first {
                assert_eq!(navigation.insert(snapshot.clone()), Some(0));
            }
            let UndoEffect::Reconciled(Some(destination)) =
                operations.finish_undo(&undo, snapshot, &mut navigation)
            else {
                panic!("unchanged post-trash context must present the restored item");
            };
            assert_eq!(destination.path, trashed);
            assert_eq!(navigation.len(), 2, "monitor and Undo must deduplicate");
            assert_eq!(navigation.current_path(), Some(destination.path.as_path()));
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn undo_after_folder_replacement_does_not_change_the_new_session() {
        let (dir, mut navigation) = navigation_of("undo-reopen", &["a.jpg", "b.jpg"]);
        let trashed = dir.join("a.jpg");
        navigation.select(0).unwrap();
        let set = navigation.set_id().unwrap();
        let mut operations = OperationCoordinator::default();
        let trash = operations.start_trash(&navigation, &trashed).unwrap();
        let before = navigation.generation();
        navigation.remove(&trashed);
        operations.observe_removal(set, &trashed, before, navigation.generation(), true);
        assert!(matches!(
            operations.finish_test_trash(trash),
            UndoDisposition::Offered(_)
        ));
        let undo = operations.begin_undo().unwrap();

        std::fs::File::create(&trashed).unwrap();
        let snapshot = FileSnapshot::new(
            trashed.clone(),
            std::time::SystemTime::UNIX_EPOCH,
            SnapshotKind::Regular,
        );
        let (replacement_dir, replacement) = folder_of("undo-other-folder", &["x.jpg"]);
        navigation.install(replacement);
        navigation.select(0).unwrap();
        assert_eq!(
            operations.finish_undo(&undo, snapshot.clone(), &mut navigation),
            UndoEffect::Detached
        );
        assert_eq!(
            navigation.current_path(),
            Some(replacement_dir.join("x.jpg").as_path())
        );

        // Reopening the original directory is also a replacement session,
        // even though its owning path is equal to the operation's origin.
        navigation.install(Folder::scan(&dir, by_name()).unwrap());
        navigation.select(1).unwrap();
        let chosen_by_user = dir.join("b.jpg");
        assert_eq!(
            operations.finish_undo(&undo, snapshot, &mut navigation),
            UndoEffect::Detached
        );
        assert_eq!(navigation.current_path(), Some(chosen_by_user.as_path()));
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&replacement_dir).unwrap();
    }

    #[test]
    fn rotate_save_completion_requires_the_origin_media_generation() {
        let (dir, mut navigation) = navigation_of("save-scope", &["a.jpg", "b.jpg"]);
        navigation.select(0).unwrap();
        let saved = dir.join("a.jpg");
        let mut operations = OperationCoordinator::default();
        let current_save = operations.start_save(&navigation, &saved, 1).unwrap();
        assert_eq!(
            operations
                .finish_save(&current_save, &navigation)
                .map(|destination| destination.path),
            Some(saved.clone())
        );

        let save = operations.start_save(&navigation, &saved, 1).unwrap();
        navigation.select(1).unwrap();
        let generation = navigation.generation();
        assert_eq!(operations.finish_save(&save, &navigation), None);
        assert_eq!(navigation.generation(), generation);
        assert_eq!(navigation.current_path(), Some(dir.join("b.jpg").as_path()));

        let second = dir.join("b.jpg");
        let save = operations.start_save(&navigation, &second, 1).unwrap();
        navigation.install(Folder::scan(&dir, by_name()).unwrap());
        navigation.select(1).unwrap();
        assert_eq!(operations.finish_save(&save, &navigation), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_finishing_after_navigation_or_monitor_reload_keeps_latest_decode_demand() {
        for monitor_first in [false, true] {
            let (dir, mut navigation) = navigation_of(
                if monitor_first {
                    "save-decode-monitor"
                } else {
                    "save-decode-return"
                },
                &["a.jpg", "b.jpg"],
            );
            navigation.select(0).unwrap();
            let saved = dir.join("a.jpg");
            let mut operations = OperationCoordinator::default();
            let save = operations.start_save(&navigation, &saved, 1).unwrap();
            if monitor_first {
                // Atomic replacement observed by the folder monitor refreshes A.
                navigation.rename(
                    &dir.join("temporary.jpg"),
                    &saved,
                    Some(FileSnapshot::new(
                        saved.clone(),
                        std::time::SystemTime::UNIX_EPOCH,
                        SnapshotKind::Regular,
                    )),
                );
            } else {
                navigation.select(1).unwrap();
                navigation.select(0).unwrap();
            }
            let generation = navigation.generation();
            let mut decodes = loader::Scheduler::default();
            decodes.replace(Some((saved.clone(), generation)), []);
            let old = decodes.start().unwrap();
            assert_eq!(operations.finish_save(&save, &navigation), None);
            decodes.invalidate(&saved);
            assert!(decodes.finish(&old.path).is_none());
            let fresh = decodes
                .start()
                .expect("latest current image must retry after save");
            assert!(
                matches!(decodes.finish(&fresh.path), Some(loader::Interest::Foreground(token)) if token == generation)
            );
            assert!(navigation.is_current_generation(generation));
            assert_eq!(navigation.current_path(), Some(saved.as_path()));
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn expiring_an_old_undo_cannot_clear_a_newer_offer() {
        let (dir, mut navigation) = navigation_of("undo-identity", &["a.jpg"]);
        let path = dir.join("a.jpg");
        navigation.select(0).unwrap();
        let mut operations = OperationCoordinator::default();

        let first = operations.start_trash(&navigation, &path).unwrap();
        let UndoDisposition::Offered(first_id) = operations.finish_test_trash(first) else {
            panic!("first Trash must offer Undo");
        };
        let second = operations.start_trash(&navigation, &path).unwrap();
        assert!(matches!(
            operations.finish_test_trash(second),
            UndoDisposition::Offered(_)
        ));

        assert!(!operations.expire_undo(first_id));
        assert!(operations.has_undo());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn persistent_writes_to_the_same_path_do_not_overlap() {
        let (dir, mut navigation) = navigation_of("operation-overlap", &["a.jpg"]);
        let path = dir.join("a.jpg");
        navigation.select(0).unwrap();
        let mut operations = OperationCoordinator::default();

        let save = operations.start_save(&navigation, &path, 1).unwrap();
        assert!(operations.start_trash(&navigation, &path).is_none());
        operations.cancel_save(&save);

        let trash = operations.start_trash(&navigation, &path).unwrap();
        assert!(operations.start_save(&navigation, &path, 1).is_none());
        operations.cancel_trash(&trash);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn trash_jobs_are_bounded_until_the_pending_operation_settles() {
        let (dir, mut navigation) = navigation_of("bounded-trash", &["a.jpg", "b.jpg"]);
        let first_path = dir.join("a.jpg");
        let second_path = dir.join("b.jpg");
        let mut operations = OperationCoordinator::default();

        navigation.select(0).unwrap();
        let first = operations.start_trash(&navigation, &first_path).unwrap();
        navigation.select(1).unwrap();
        assert!(operations.start_trash(&navigation, &second_path).is_none());

        operations.cancel_trash(&first);
        assert!(operations.start_trash(&navigation, &second_path).is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn restore_jobs_block_new_persistent_operations_until_they_settle() {
        let (dir, mut navigation) = navigation_of("bounded-restore", &["a.jpg", "b.jpg"]);
        let first_path = dir.join("a.jpg");
        let second_path = dir.join("b.jpg");
        let mut operations = OperationCoordinator::default();

        navigation.select(0).unwrap();
        let trash = operations.start_trash(&navigation, &first_path).unwrap();
        assert!(matches!(
            operations.finish_test_trash(trash),
            UndoDisposition::Offered(_)
        ));
        let undo = operations.begin_undo().unwrap();
        assert!(operations.begin_undo().is_none());

        navigation.select(1).unwrap();
        assert!(operations.start_trash(&navigation, &second_path).is_none());
        assert!(
            operations
                .start_save(&navigation, &second_path, 1)
                .is_none()
        );

        operations.cancel_undo(&undo);
        assert!(operations.start_trash(&navigation, &second_path).is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn excluded_paths_report_why_they_cannot_open() {
        let (dir, _) = folder_of("excluded", &["notes.txt"]);
        let missing = dir.join("gone.mp4");
        let unsupported = dir.join("notes.txt");

        assert_eq!(excluded_path_message(&missing), "file does not exist");
        assert_eq!(excluded_path_message(&unsupported), "unsupported file type");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unsupported_subtitle_drops_are_kept_non_modal() {
        assert!(looks_like_subtitle(&PathBuf::from("movie.ASS")));
        assert!(looks_like_subtitle(&PathBuf::from("movie.ssa")));
        assert!(!looks_like_subtitle(&PathBuf::from("movie.mkv")));
    }

    #[test]
    fn files_drag_payload_decodes_as_gdk_file_list() {
        let file = gtk4::gio::File::for_path("/tmp/subtitle.srt");
        let value = gtk4::gdk::FileList::from_array(&[file]).to_value();
        let files = value.get::<gtk4::gdk::FileList>().unwrap().files();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path(), Some(PathBuf::from("/tmp/subtitle.srt")));
    }

    #[test]
    fn open_choosers_start_from_the_current_folder() {
        let (dir, _) = folder_of("chooser-folder", &["photo.jpg"]);
        assert_eq!(
            dialog_initial_folder_path(Some(&dir.join("photo.jpg"))),
            Some(dir.clone())
        );
        assert_eq!(
            dialog_initial_folder_path(Some(&dir)),
            Some(dir.clone()),
            "a folder error should reopen that folder, not its parent"
        );
        assert_eq!(dialog_initial_folder_path(None), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn closing_or_cancelling_a_dialog_is_not_an_error() {
        for error in [
            gtk4::glib::Error::new(gtk4::DialogError::Dismissed, "closed"),
            gtk4::glib::Error::new(gtk4::DialogError::Cancelled, "cancelled"),
            gtk4::glib::Error::new(gtk4::gio::IOErrorEnum::Cancelled, "cancelled"),
        ] {
            assert!(dialog_was_cancelled(&error));
        }
        assert!(!dialog_was_cancelled(&gtk4::glib::Error::new(
            gtk4::DialogError::Failed,
            "failed"
        )));
    }

    #[test]
    fn open_file_filter_receives_every_supported_extension() {
        let actual: Vec<_> = supported_media_extensions().collect();
        let expected: Vec<_> = crate::config::IMAGE_EXTENSIONS
            .iter()
            .chain(crate::config::VIDEO_EXTENSIONS)
            .copied()
            .collect();

        assert_eq!(actual, expected);
        for extension in actual {
            assert!(crate::config::is_supported(&PathBuf::from(format!(
                "sample.{extension}"
            ))));
        }
        assert!(!crate::config::is_supported(&PathBuf::from(
            "photo.jpeg.exe"
        )));
    }

    #[test]
    fn subtitle_menu_always_offers_add_and_right_click_uses_it_for_video() {
        let subtitles = gtk4::gio::Menu::new();
        let empty = SubtitleSnapshot {
            tracks: Vec::new(),
            choice: SubtitleChoice::Automatic,
            active_label: None,
        };
        rebuild_subtitle_menu(&subtitles, &empty);
        assert_eq!(subtitles.n_items(), 1);
        assert_eq!(
            subtitles
                .item_attribute_value(0, "action", Some(gtk4::glib::VariantTy::STRING))
                .and_then(|value| value.str().map(str::to_owned)),
            Some("win.subtitle-open".to_string())
        );

        let with_track = SubtitleSnapshot {
            tracks: vec![SubtitleTrack {
                id: "english".into(),
                label: "English".into(),
            }],
            choice: SubtitleChoice::Automatic,
            active_label: Some("English".into()),
        };
        rebuild_subtitle_menu(&subtitles, &with_track);
        assert_eq!(subtitles.n_items(), 2);
        let choices = subtitles
            .item_link(1, gtk4::gio::MENU_LINK_SECTION.as_str())
            .unwrap();
        assert_eq!(choices.n_items(), 3);

        let context = gtk4::gio::Menu::new();
        rebuild_subtitle_context(&context, &subtitles, false);
        assert_eq!(context.n_items(), 0);
        rebuild_subtitle_context(&context, &subtitles, true);
        assert_eq!(context.n_items(), 1);
        assert!(
            context
                .item_link(0, gtk4::gio::MENU_LINK_SUBMENU.as_str())
                .is_some()
        );
    }

    #[test]
    fn audio_menu_appears_only_for_multiple_tracks() {
        let audio = gtk4::gio::Menu::new();
        let context = gtk4::gio::Menu::new();
        let snapshot = |tracks| AudioSnapshot {
            tracks,
            choice: AudioChoice::Automatic,
            active_label: None,
        };
        let single = snapshot(vec![AudioTrack {
            id: "english".into(),
            label: "English".into(),
        }]);
        rebuild_audio_menu(&audio, &single);
        rebuild_audio_context(&context, &audio, true, single.tracks.len());
        assert_eq!(context.n_items(), 0);

        let multiple = snapshot(vec![
            single.tracks[0].clone(),
            AudioTrack {
                id: "commentary".into(),
                label: "Director Commentary".into(),
            },
        ]);
        rebuild_audio_menu(&audio, &multiple);
        rebuild_audio_context(&context, &audio, true, multiple.tracks.len());
        assert_eq!(context.n_items(), 1);
        let choices = context
            .item_link(0, gtk4::gio::MENU_LINK_SUBMENU.as_str())
            .unwrap();
        assert_eq!(choices.n_items(), 3);
        assert_eq!(
            choices
                .item_attribute_value(2, "action", Some(gtk4::glib::VariantTy::STRING))
                .and_then(|value| value.str().map(str::to_owned)),
            Some("win.audio".to_string())
        );
    }

    #[test]
    fn quick_markup_is_absent_instead_of_disabled_for_unsupported_media() {
        let context = gtk4::gio::Menu::new();
        rebuild_markup_context(&context, false);
        assert_eq!(context.n_items(), 0);
        rebuild_markup_context(&context, true);
        assert_eq!(context.n_items(), 1);
        assert_eq!(
            context
                .item_attribute_value(0, "action", Some(gtk4::glib::VariantTy::STRING))
                .and_then(|value| value.str().map(str::to_owned)),
            Some("win.markup".to_string())
        );
    }

    #[test]
    fn an_empty_folder_has_nowhere_to_enter() {
        let (dir, navigation) = navigation_of("empty", &["notes.txt"]);
        assert_eq!(navigation.next(false), None);
        assert_eq!(navigation.prev(true), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn steps_predict_two_images_and_respect_video_and_wrap_boundaries() {
        let (dir, navigation) =
            navigation_of("predict", &["a.jpg", "b.jpg", "c.jpg", "d.webm", "e.png"]);
        let predict = |index, direction, wrap| {
            let step = Arrival::Step {
                direction,
                budget: SKIP_BUDGET,
            };
            super::prefetch_paths(&navigation, index, step, wrap)
        };
        let at = |index| navigation.get(index);

        assert_eq!(predict(0, Direction::Next, false), [at(1), at(2)]);
        assert_eq!(predict(2, Direction::Previous, false), [at(1), at(0)]);
        assert_eq!(predict(2, Direction::Next, false), [at(1), None]);
        assert_eq!(predict(4, Direction::Next, true), [at(0), at(1)]);
        assert_eq!(predict(0, Direction::Previous, true), [at(4), at(1)]);
        assert_eq!(
            super::prefetch_paths(&navigation, 1, Arrival::Direct, false),
            [at(0), at(2)]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn undecodable_files_are_stepped_over_only_while_navigating() {
        let (dir, navigation) = navigation_of("skip", &["a.jpg", "b.jpg", "c.jpg"]);
        let step = |direction, budget| Arrival::Step { direction, budget };

        // Opened directly: the error is the answer (FR-2.5).
        assert_eq!(skip_target(&navigation, 1, Arrival::Direct, false), None);
        // Stepping: carry on the way the user was already going.
        assert_eq!(
            skip_target(&navigation, 1, step(Direction::Next, SKIP_BUDGET), false),
            Some(2)
        );
        assert_eq!(
            skip_target(
                &navigation,
                1,
                step(Direction::Previous, SKIP_BUDGET),
                false,
            ),
            Some(0)
        );
        // Nowhere further to step.
        assert_eq!(
            skip_target(&navigation, 2, step(Direction::Next, SKIP_BUDGET), false),
            None
        );
        // A folder of unreadable files must stop, not spin — especially
        // with wrap on, where there is always a next index.
        assert_eq!(
            skip_target(&navigation, 1, step(Direction::Next, 1), true),
            Some(2)
        );
        assert_eq!(
            skip_target(&navigation, 1, step(Direction::Next, 0), true),
            None
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn window_edges_are_grabbable() {
        // 400x300 window; the margin is 8 px.
        let at = |x, y| resize_edge_at(x, y, 400.0, 300.0);
        assert_eq!(at(200.0, 150.0), None, "the middle is not an edge");
        assert_eq!(at(0.0, 0.0), Some(SurfaceEdge::NorthWest));
        assert_eq!(at(399.0, 299.0), Some(SurfaceEdge::SouthEast));
        assert_eq!(at(2.0, 297.0), Some(SurfaceEdge::SouthWest));
        assert_eq!(at(398.0, 3.0), Some(SurfaceEdge::NorthEast));
        assert_eq!(at(200.0, 1.0), Some(SurfaceEdge::North));
        assert_eq!(at(200.0, 299.0), Some(SurfaceEdge::South));
        assert_eq!(at(1.0, 150.0), Some(SurfaceEdge::West));
        assert_eq!(at(399.0, 150.0), Some(SurfaceEdge::East));
        // Just inside the border is still the image, not a resize grab.
        assert_eq!(at(9.0, 150.0), None);
        assert_eq!(at(200.0, 291.0), None);
    }

    #[test]
    fn the_pointer_hides_with_the_overlay_but_never_over_a_resize_edge() {
        use super::cursor_name;
        // Overlay up: ordinary pointer.
        assert_eq!(cursor_name(None, None, true, true), None);
        // Overlay faded: gone, mpv-style.
        assert_eq!(cursor_name(None, None, false, true), Some("none"));
        // Opted out via config.
        assert_eq!(cursor_name(None, None, false, false), None);
        // Drawing uses a crosshair even if ordinary chrome would hide it.
        assert_eq!(
            cursor_name(None, Some("crosshair"), false, true),
            Some("crosshair")
        );
        // An edge always wins — hiding the pointer on the resize border
        // would make a frameless window impossible to grab.
        assert_eq!(
            cursor_name(Some(SurfaceEdge::SouthEast), Some("crosshair"), false, true),
            Some("se-resize")
        );
        assert_eq!(
            cursor_name(Some(SurfaceEdge::North), Some("crosshair"), true, true),
            Some("n-resize")
        );
    }

    #[test]
    fn pan_cursor_respects_controls_idle_and_active_drag_ownership() {
        use super::cursor_name;
        use gtk4::gdk::SurfaceEdge;

        assert_eq!(cursor_name(None, Some("grab"), true, true), Some("grab"));
        assert_eq!(cursor_name(None, Some("grab"), false, true), Some("none"));
        assert_eq!(cursor_name(None, Some("grab"), false, false), Some("grab"));
        assert_eq!(cursor_name(None, None, true, true), None);
        assert_eq!(
            cursor_name(Some(SurfaceEdge::West), Some("grab"), true, true),
            Some("w-resize")
        );
        // Crossing the border during a pan must not advertise a resize.
        assert_eq!(
            cursor_name(Some(SurfaceEdge::West), Some("grabbing"), false, true),
            Some("grabbing")
        );
        assert_eq!(
            cursor_name(None, Some("grabbing"), false, true),
            Some("grabbing")
        );
    }

    #[test]
    fn every_action_is_documented_and_reachable_by_key() {
        for (key, action) in Action::DEFAULT_BINDS {
            assert!(
                Action::CONFIGURABLE.iter().any(|(name, _)| name == action),
                "default bind `{key}` names `{}`, which is not a known action",
                action.name()
            );
        }
        // Reached through the contextual arrow actions rather than a key
        // of their own, and still bindable by name (FR-8.2). Anything
        // else without a binding is unreachable by keyboard (FR-6.5) and
        // would show up in the cheat sheet with a blank key column.
        const REACHED_CONTEXTUALLY: &[Action] =
            &[Action::VolumeUp, Action::VolumeDown, Action::SubtitleOpen];

        for (action, description) in Action::CONFIGURABLE {
            assert!(
                Action::DEFAULT_BINDS.iter().any(|(_, name)| name == action)
                    || REACHED_CONTEXTUALLY.contains(action),
                "action `{}` has no default binding",
                action.name()
            );
            assert!(
                !description.is_empty() || *action == Action::Escape,
                "action `{}` has no description for the cheat sheet",
                action.name()
            );
        }
    }

    #[test]
    fn open_actions_use_distinct_configurable_shortcuts() {
        assert!(Action::DEFAULT_BINDS.contains(&("<Control>o", Action::OpenFile)));
        assert!(Action::DEFAULT_BINDS.contains(&("<Control><Shift>o", Action::OpenFolder)));
        assert_eq!(Action::parse("open-file"), Some(Action::OpenFile));
        assert_eq!(Action::parse("open-folder"), Some(Action::OpenFolder));
    }

    #[test]
    fn quick_markup_tools_and_copy_use_configurable_actions() {
        for (key, action) in [
            ("a", Action::Markup),
            ("b", Action::MarkupBox),
            ("<Shift>a", Action::MarkupArrow),
            ("<Control>c", Action::MarkupCopy),
            ("c", Action::MarkupClear),
        ] {
            assert!(Action::DEFAULT_BINDS.contains(&(key, action)));
            assert_eq!(Action::parse(action.name()), Some(action));
        }
        assert!(Action::DEFAULT_BINDS.contains(&("<Control>z", Action::Undo)));
    }

    #[test]
    fn video_seek_defaults_are_ten_seconds_with_shift_arrow_aliases() {
        assert_eq!(SEEK_STEP_SECONDS, 10.0);
        assert!(
            Action::DEFAULT_BINDS.contains(&("<Shift>Left", Action::SeekBack)),
            "Shift+Left must seek without taking plain Left away from folder navigation"
        );
        assert!(
            Action::DEFAULT_BINDS.contains(&("<Shift>Right", Action::SeekForward)),
            "Shift+Right must seek without taking plain Right away from folder navigation"
        );
    }

    #[test]
    fn video_speed_presets_are_bounded_rebindable_and_use_typed_targets() {
        assert_eq!(adjacent_playback_rate(1.0, -1), 0.75);
        assert_eq!(adjacent_playback_rate(1.0, 1), 1.25);
        assert_eq!(adjacent_playback_rate(0.5, -1), 0.5);
        assert_eq!(adjacent_playback_rate(2.0, 1), 2.0);
        assert_eq!(format_playback_rate(0.75), "0.75×");
        assert_eq!(format_playback_rate(1.0), "1×");

        assert!(Action::DEFAULT_BINDS.contains(&("bracketleft", Action::SpeedDown)));
        assert!(Action::DEFAULT_BINDS.contains(&("bracketright", Action::SpeedUp)));
        assert!(Action::DEFAULT_BINDS.contains(&("backslash", Action::SpeedReset)));

        let menu = playback_speed_menu();
        assert_eq!(menu.n_items(), crate::player::PLAYBACK_RATES.len() as i32);
        for (index, rate) in crate::player::PLAYBACK_RATES.iter().enumerate() {
            assert_eq!(
                menu.item_attribute_value(
                    index as i32,
                    "target",
                    Some(gtk4::glib::VariantTy::DOUBLE),
                )
                .and_then(|value| value.get::<f64>()),
                Some(*rate)
            );
        }
    }

    #[test]
    fn subtitle_keys_keep_mpv_visibility_without_stealing_seek() {
        assert!(Action::DEFAULT_BINDS.contains(&("v", Action::SubtitleToggle)));
        assert!(Action::DEFAULT_BINDS.contains(&("<Shift>v", Action::SubtitleCycle)));
        assert!(Action::DEFAULT_BINDS.contains(&("j", Action::SeekBack)));
        assert!(Action::DEFAULT_BINDS.contains(&("l", Action::SeekForward)));
    }

    #[test]
    fn overlay_text_and_conditional_save_match_the_media_state() {
        assert_eq!(position_text(54, 67), "55 of 67");
        assert!(!save_control_visible(true, 0));
        assert!(save_control_visible(true, 1));
        assert!(!save_control_visible(false, 1));
        assert!(chrome_is_held(false, false, true));
        assert!(!chrome_is_held(false, false, false));
    }

    #[test]
    fn configured_action_names_parse_only_at_the_boundary() {
        for (action, _) in Action::CONFIGURABLE {
            assert_eq!(Action::parse(action.name()), Some(*action));
        }
        assert_eq!(Action::parse("not-an-action"), None);
    }

    #[test]
    fn configuration_guide_lists_every_action() {
        let guide = include_str!("../docs/CONFIGURATION.md");
        for (action, _) in Action::CONFIGURABLE {
            let name = action.name();
            assert!(
                guide.contains(&format!("`{name}`")),
                "configuration guide does not document `{name}`"
            );
        }
        assert!(guide.contains("`none`"));
    }

    #[test]
    fn time_formatting() {
        assert_eq!(format_time(0.0), "0:00");
        assert_eq!(format_time(5.4), "0:05");
        assert_eq!(format_time(65.0), "1:05");
        assert_eq!(format_time(3600.0), "1:00:00");
        assert_eq!(format_time(3725.0), "1:02:05");
        assert_eq!(format_time(-3.0), "0:00");
    }

    #[test]
    fn cache_budget_conversion_is_checked() {
        assert_eq!(cache_budget_bytes(0), 0);
        assert_eq!(cache_budget_bytes(256), 256 * 1024 * 1024);
    }

    #[test]
    fn foreign_dimensions_are_bounded_before_conversion() {
        assert_eq!(svg_render_dimension(f64::NAN), 1);
        assert_eq!(svg_render_dimension(f64::INFINITY), 1);
        assert_eq!(svg_render_dimension(0.4), 1);
        assert_eq!(svg_render_dimension(f64::MAX), loader::SVG_RENDER_MAX);

        assert_eq!(window_dimension(f64::NAN, 200), 200);
        assert_eq!(window_dimension(199.4, 200), 200);
        assert_eq!(window_dimension(f64::MAX, 200), i32::MAX);
    }
}
