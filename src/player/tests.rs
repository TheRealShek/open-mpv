//! Exercise real Player callers against a GStreamer element that can refuse
//! individual transitions. No codecs, display server, or timing races required.
use super::*;
use gst::subclass::prelude::*;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};

mod imp {
    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::TestPipeline)]
    pub struct TestPipeline {
        #[property(get, set, nullable)]
        uri: Mutex<Option<String>>,
        #[property(get, set, nullable)]
        suburi: Mutex<Option<String>>,
        #[property(get, set)]
        mute: Mutex<bool>,
        #[property(get, set)]
        volume: Mutex<f64>,
        pub refuse: Mutex<Option<gst::StateChange>>,
        pub refuse_seek: AtomicBool,
        pub seeks: Mutex<Vec<(f64, f64)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TestPipeline {
        const NAME: &'static str = "KinaFailureTestPipeline";
        type Type = super::TestPipeline;
        type ParentType = gst::Element;
    }
    #[glib::derived_properties]
    impl ObjectImpl for TestPipeline {}
    impl GstObjectImpl for TestPipeline {}
    impl ElementImpl for TestPipeline {
        fn change_state(
            &self,
            transition: gst::StateChange,
        ) -> Result<gst::StateChangeSuccess, gst::StateChangeError> {
            if *self.refuse.lock().unwrap() == Some(transition) {
                return Err(gst::StateChangeError);
            }
            self.parent_change_state(transition)
        }
        fn query(&self, query: &mut gst::QueryRef) -> bool {
            match query.view_mut() {
                gst::QueryViewMut::Position(query) => query.set(gst::ClockTime::from_seconds(3)),
                gst::QueryViewMut::Duration(query) => query.set(gst::ClockTime::from_seconds(60)),
                _ => return self.parent_query(query),
            }
            true
        }

        fn send_event(&self, event: gst::Event) -> bool {
            if let gst::EventView::Seek(seek) = event.view() {
                let (rate, _, _, start, _, _) = seek.get();
                let gst::GenericFormattedValue::Time(Some(position)) = start else {
                    panic!("expected time seek");
                };
                let position = position.seconds_f64();
                self.seeks.lock().unwrap().push((position, rate));
                return !self.refuse_seek.load(Ordering::Relaxed);
            }
            false
        }
    }
}
glib::wrapper! {
    pub struct TestPipeline(ObjectSubclass<imp::TestPipeline>) @extends gst::Element, gst::Object;
}

impl TestPipeline {
    pub(crate) fn refuse_seeks(&self, refuse: bool) {
        self.imp().refuse_seek.store(refuse, Ordering::Relaxed);
    }

    pub(crate) fn refuse_transition(&self, transition: Option<gst::StateChange>) {
        *self.imp().refuse.lock().unwrap() = transition;
    }
}

pub(crate) fn with_player(test: impl FnOnce(Player, TestPipeline)) {
    with_player_events(|_| {}, test);
}

pub(crate) fn with_player_events(
    on_event: impl Fn(Event) + 'static,
    test: impl FnOnce(Player, TestPipeline),
) {
    gst::init().unwrap();
    let context = glib::MainContext::new();
    let _guard = context.acquire().unwrap();
    context
        .with_thread_default(|| {
            let pipeline: TestPipeline = glib::Object::new();
            let bus = gst::Bus::new();
            pipeline.set_bus(Some(&bus));
            let watch = bus
                .add_watch_local(|_, _| glib::ControlFlow::Continue)
                .unwrap();
            let texture = gdk::MemoryTexture::new(
                1,
                1,
                gdk::MemoryFormat::R8g8b8a8,
                &glib::Bytes::from_static(&[0, 0, 0, 255]),
                4,
            );
            let player = Player {
                playbin: pipeline.clone().upcast(),
                seek_target: pipeline.clone().upcast(),
                paintable: texture.upcast(),
                playback: Rc::new(RefCell::new(FocusedPlayback::default())),
                pitch_preserving: true,
                subtitles_default_on: Cell::new(true),
                decoder_fallback: Arc::new(Mutex::new(DecoderFallback::default())),
                _bus_watch: watch,
                on_event: Rc::new(on_event),
                seek_watch: None,
            };
            test(player, pipeline);
        })
        .unwrap();
}

#[test]
fn refused_pause_and_resume_do_not_commit_state() {
    with_player(|player, pipeline| {
        player.play(Path::new("/tmp/kina-test.mp4"), None).unwrap();
        *pipeline.imp().refuse.lock().unwrap() = Some(gst::StateChange::PlayingToPaused);
        assert!(player.toggle_pause().is_err());
        assert!(player.is_playing());
        *pipeline.imp().refuse.lock().unwrap() = None;
        assert!(!player.toggle_pause().unwrap());
        *pipeline.imp().refuse.lock().unwrap() = Some(gst::StateChange::PausedToPlaying);
        assert!(player.toggle_pause().is_err());
        assert!(!player.is_playing());
        *pipeline.imp().refuse.lock().unwrap() = None;
        assert!(player.toggle_pause().unwrap());
    });
}

#[test]
fn failed_teardown_does_not_replace_uri_and_stop_reports_failure() {
    with_player(|player, pipeline| {
        player.play(Path::new("/tmp/old.mp4"), None).unwrap();
        let uri = pipeline.uri();
        *pipeline.imp().refuse.lock().unwrap() = Some(gst::StateChange::ReadyToNull);
        assert!(player.play(Path::new("/tmp/new.mp4"), None).is_err());
        assert_eq!(pipeline.uri(), uri);
        assert!(!player.is_playing());
        assert!(player.stop().is_err());
        assert!(player.playback.borrow().current_video().is_none());
        *pipeline.imp().refuse.lock().unwrap() = None;
        player.play(Path::new("/tmp/new.mp4"), None).unwrap();
        assert_ne!(pipeline.uri(), uri);
        player.stop().unwrap();
        assert!(!player.is_playing());
    });
}

#[test]
fn refused_rewind_seek_and_resume_never_report_playing() {
    with_player(|player, pipeline| {
        player.play(Path::new("/tmp/movie.mp4"), None).unwrap();
        pipeline.imp().refuse_seek.store(true, Ordering::Relaxed);
        assert!(matches!(player.rewind(), Err(PlayerError::SeekRefused)));
        assert!(!player.is_playing());
        pipeline.imp().refuse_seek.store(false, Ordering::Relaxed);
        pipeline.set_state(gst::State::Paused).unwrap();
        *pipeline.imp().refuse.lock().unwrap() = Some(gst::StateChange::PausedToPlaying);
        assert!(player.rewind().is_err());
        assert!(!player.is_playing());
        *pipeline.imp().refuse.lock().unwrap() = None;
        player.rewind().unwrap();
        assert!(player.is_playing());
    });
}

#[test]
fn subtitle_attach_and_recovery_require_completed_teardown() {
    with_player(|player, pipeline| {
        let subtitle = tempfile::Builder::new().suffix(".srt").tempfile().unwrap();
        player.play(Path::new("/tmp/movie.mp4"), None).unwrap();
        *pipeline.imp().refuse.lock().unwrap() = Some(gst::StateChange::ReadyToNull);
        assert!(
            player
                .attach_subtitle(
                    &ValidatedSubtitle::open(subtitle.path(), &AtomicBool::new(false)).unwrap()
                )
                .is_err()
        );
        assert!(pipeline.suburi().is_none());
        *pipeline.imp().refuse.lock().unwrap() = None;
        player.play(Path::new("/tmp/movie.mp4"), None).unwrap();
        player
            .attach_subtitle(
                &ValidatedSubtitle::open(subtitle.path(), &AtomicBool::new(false)).unwrap(),
            )
            .unwrap();
        let suburi = pipeline.suburi();
        *pipeline.imp().refuse.lock().unwrap() = Some(gst::StateChange::ReadyToNull);
        assert!(!recover_without_external(
            &player.playbin,
            &player.seek_target,
            &player.playback
        ));
        assert_eq!(pipeline.suburi(), suburi);
        assert!(!player.is_playing());
        *pipeline.imp().refuse.lock().unwrap() = None;
    });
}

#[test]
fn failed_subtitle_restart_and_recovery_clear_pending_resume() {
    with_player(|player, pipeline| {
        let subtitle = tempfile::Builder::new().suffix(".srt").tempfile().unwrap();
        player.play(Path::new("/tmp/movie.mp4"), None).unwrap();
        *pipeline.imp().refuse.lock().unwrap() = Some(gst::StateChange::PausedToPlaying);
        assert!(
            player
                .attach_subtitle(
                    &ValidatedSubtitle::open(subtitle.path(), &AtomicBool::new(false)).unwrap()
                )
                .is_err()
        );
        assert!(!player.is_playing());
        assert_eq!(
            player.playback.borrow_mut().observe_async_done(),
            ResumeAction::None
        );
        assert_eq!(pipeline.current_state(), gst::State::Null);
        *pipeline.imp().refuse.lock().unwrap() = None;
    });
}

#[test]
fn drop_attempts_cleanup_even_after_a_failure() {
    with_player(|player, pipeline| {
        player.play(Path::new("/tmp/movie.mp4"), None).unwrap();
        *pipeline.imp().refuse.lock().unwrap() = Some(gst::StateChange::ReadyToNull);
        assert!(player.stop().is_err());
        *pipeline.imp().refuse.lock().unwrap() = None;
        drop(player);
        assert_eq!(pipeline.current_state(), gst::State::Null);
    });
}

#[test]
fn both_subtitle_completion_paths_report_refusal_and_reject_stale_errors() {
    let context = glib::MainContext::default();
    let _guard = context.acquire().unwrap();
    for position in [0.0, 20.0] {
        for playing in [false, true] {
            for supersede in [false, true] {
                with_player(|player, pipeline| {
                    player.play(Path::new("/tmp/movie.mp4"), None).unwrap();
                    if playing {
                        pipeline.set_state(gst::State::Paused).unwrap();
                    }
                    player.playback.borrow_mut().set_playing(!playing);
                    player
                        .playback
                        .borrow_mut()
                        .prepare_subtitle_rebuild(position, 1.0, playing, None);
                    *pipeline.imp().refuse.lock().unwrap() = Some(if playing {
                        gst::StateChange::PausedToPlaying
                    } else {
                        gst::StateChange::PlayingToPaused
                    });
                    let errors = Rc::new(Cell::new(0));
                    let on_event: Rc<dyn Fn(Event)> = Rc::new({
                        let errors = errors.clone();
                        move |event| {
                            assert!(matches!(event, Event::StateError(_)));
                            errors.set(errors.get() + 1);
                        }
                    });
                    finish_async(
                        &player.playbin,
                        &player.seek_target,
                        &player.playback,
                        &on_event,
                    );
                    if position > 0.0 {
                        finish_async(
                            &player.playbin,
                            &player.seek_target,
                            &player.playback,
                            &on_event,
                        );
                    }
                    assert_eq!(player.is_playing(), !playing);
                    assert_eq!(
                        errors.get(),
                        0,
                        "must leave the bus callback before cleanup"
                    );
                    if supersede {
                        player.playback.borrow_mut().reset(true);
                    }
                    while context.pending() {
                        context.iteration(false);
                    }
                    assert_eq!(errors.get(), usize::from(!supersede));
                    *pipeline.imp().refuse.lock().unwrap() = None;
                });
            }
        }
    }
}

#[test]
fn play_attaches_explicit_subtitle() {
    with_player(|player, _pipeline| {
        let video = Path::new("/tmp/movie.mp4");
        let subtitle = PathBuf::from("/tmp/movie.srt");
        player.play(video, Some(subtitle.clone())).unwrap();
        assert_eq!(
            player.playback.borrow().external_subtitle(),
            Some(subtitle.as_path())
        );
    });
}

#[test]
fn detached_sink_is_released_after_failed_start_and_stop() {
    for refuse_sink in [true, false] {
        with_player(|mut player, pipeline| {
            let sink: TestPipeline = glib::Object::new();
            player.seek_target = sink.clone().upcast();
            if refuse_sink {
                sink.refuse_transition(Some(gst::StateChange::NullToReady));
            } else {
                pipeline.refuse_transition(Some(gst::StateChange::ReadyToPaused));
            }
            assert!(player.play(Path::new("/tmp/movie.mp4"), None).is_err());
            assert!(!player.is_playing());
            assert_eq!(pipeline.current_state(), gst::State::Null);
            assert_eq!(sink.current_state(), gst::State::Null);
            sink.refuse_transition(None);
            pipeline.refuse_transition(None);
            player.play(Path::new("/tmp/movie.mp4"), None).unwrap();
            assert_eq!(sink.current_state(), gst::State::Ready);
            player.stop().unwrap();
            assert_eq!(sink.current_state(), gst::State::Null);
        });
    }
}

#[test]
#[ignore = "requires GNOME/Wayland and KINA_TRANSITION_VIDEO; run separately under timeout"]
fn gtk_sink_survives_subtitle_rebuild_and_recovery() {
    gtk4::init().unwrap();
    let video = PathBuf::from(
        std::env::var_os("KINA_TRANSITION_VIDEO").expect("provide a local test video"),
    );
    let dir = tempfile::tempdir().unwrap();
    let subtitle = dir.path().join("valid.srt");
    let broken = dir.path().join("broken.srt");
    fs::write(
        &subtitle,
        "1\n00:00:00,000 --> 00:00:10,000\nTest subtitle\n",
    )
    .unwrap();
    fs::write(&broken, "This is not a subtitle file").unwrap();
    let recovered = Rc::new(Cell::new(0));
    let recovered_event = recovered.clone();
    let player = Player::new(move |event| match event {
        Event::SubtitleError(_) => recovered_event.set(recovered_event.get() + 1),
        Event::Error(error) => panic!("unexpected fatal playback error: {error}"),
        _ => {}
    })
    .unwrap();
    glib::MainContext::default().block_on(async {
        for _ in 0..3 {
            player.play(&video, None).unwrap();
            wait_for_playback(&player).await;
            player
                .attach_subtitle(
                    &ValidatedSubtitle::open(&subtitle, &AtomicBool::new(false)).unwrap(),
                )
                .unwrap();
            wait_for_playback(&player).await;
            let before = recovered.get();
            player
                .attach_subtitle(
                    &ValidatedSubtitle::open(&broken, &AtomicBool::new(false)).unwrap(),
                )
                .unwrap();
            let start = std::time::Instant::now();
            while player.has_external_subtitle() || recovered.get() == before {
                assert!(
                    start.elapsed() < std::time::Duration::from_secs(5),
                    "subtitle recovery stalled"
                );
                glib::timeout_future(std::time::Duration::from_millis(10)).await;
                player.is_muted();
            }
            wait_for_playback(&player).await;
            player.stop().unwrap();
            assert_eq!(player.seek_target.current_state(), gst::State::Null);
        }
    });
}

async fn wait_for_playback(player: &Player) {
    let start = std::time::Instant::now();
    loop {
        glib::timeout_future(std::time::Duration::from_millis(10)).await;
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "playback stalled"
        );
        player.is_muted();
        if player.playbin.current_state() == gst::State::Playing
            && player
                .playbin
                .query_position::<gst::ClockTime>()
                .is_some_and(|position| position.seconds_f64() > 0.1)
        {
            break;
        }
    }
}

#[test]
fn subtitle_attachment_rejects_fifo_without_waiting_for_a_writer() {
    with_player(|player, _| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blocked.srt");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &path,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
            0,
        )
        .unwrap();
        player.play(Path::new("/tmp/test.mp4"), None).unwrap();
        assert!(ValidatedSubtitle::open(&path, &AtomicBool::new(false)).is_err());
        assert!(player.has_video());
    });
}

#[test]
fn trash_recovery_restores_position_rate_and_playing_or_paused_state() {
    for playing in [false, true] {
        with_player(|player, pipeline| {
            let path = Path::new("/tmp/movie.mp4");
            player.play(path, Some("/tmp/movie.srt".into())).unwrap();
            player.playback.borrow_mut().cache_duration(100.0);
            player
                .playback
                .borrow_mut()
                .begin_seek(SeekRequest::new(23.5, 1.5));
            if !playing {
                player.toggle_pause().unwrap();
            }
            let recovery = player.recovery_point().unwrap();
            assert_eq!(recovery.position, 23.5);
            assert_eq!(recovery.rate, 1.5);
            assert_eq!(recovery.playing, playing);
            player.stop().unwrap();
            assert!(!player.has_video());
            player.restore_playback(path, &recovery).unwrap();
            assert_eq!(
                pipeline.current_state(),
                gst::State::Paused,
                "seek before playback"
            );
            assert!(player.has_video());
            assert_eq!(pipeline.suburi().as_deref(), Some("file:///tmp/movie.srt"));
            let on_event: Rc<dyn Fn(Event)> = Rc::new(|_| panic!("unexpected recovery error"));
            finish_async(
                &player.playbin,
                &player.seek_target,
                &player.playback,
                &on_event,
            );
            assert_eq!(player.playback.borrow().pending_seek_position(), Some(23.5));
            finish_async(
                &player.playbin,
                &player.seek_target,
                &player.playback,
                &on_event,
            );
            assert_eq!(player.is_playing(), playing);
            assert_eq!(player.playback_rate(), 1.5);
            assert_eq!(
                pipeline.current_state(),
                if playing {
                    gst::State::Playing
                } else {
                    gst::State::Paused
                }
            );
        });
    }
}

#[test]
fn navigation_cancels_pending_trash_recovery_seek() {
    with_player(|player, _| {
        player.play(Path::new("/tmp/old.mp4"), None).unwrap();
        player.playback.borrow_mut().cache_duration(100.0);
        player
            .playback
            .borrow_mut()
            .begin_seek(SeekRequest::new(23.5, 1.0));
        let recovery = player.recovery_point().unwrap();
        player.stop().unwrap();
        player
            .restore_playback(Path::new("/tmp/old.mp4"), &recovery)
            .unwrap();
        player.play(Path::new("/tmp/new.mp4"), None).unwrap();
        assert!(!player.playback.borrow().is_resuming());
        assert_eq!(player.playback.borrow().pending_seek_position(), None);
        let on_event: Rc<dyn Fn(Event)> = Rc::new(|_| panic!("stale recovery error"));
        finish_async(
            &player.playbin,
            &player.seek_target,
            &player.playback,
            &on_event,
        );
        assert!(player.is_playing());
    });
}

#[test]
fn scrubbing_keyboard_and_rate_refusals_reconcile_with_actual_progress() {
    with_player(|mut player, pipeline| {
        let events = Rc::new(RefCell::new(Vec::new()));
        let observed = events.clone();
        player.on_event = Rc::new(move |event| observed.borrow_mut().push(event));
        player.play(Path::new("/tmp/movie.mp4"), None).unwrap();
        pipeline.imp().refuse_seek.store(true, Ordering::Relaxed);
        player.seek_fraction(0.5);
        assert!(matches!(events.borrow().last(), Some(Event::SeekRefused)));
        assert_eq!(player.progress(), Some((3.0, 60.0)));
        player.seek_by(5.0);
        assert_eq!(
            pipeline.imp().seeks.lock().unwrap().last(),
            Some(&(8.0, 1.0))
        );
        assert_eq!(events.borrow().len(), 2);

        pipeline.imp().refuse_seek.store(false, Ordering::Relaxed);
        player.seek_fraction(0.5);
        player.seek_by(5.0);
        player.seek_by(5.0);
        assert_eq!(player.progress(), Some((40.0, 60.0)));
        pipeline.imp().refuse_seek.store(true, Ordering::Relaxed);
        finish_async(
            &player.playbin,
            &player.seek_target,
            &player.playback,
            &player.on_event,
        );
        assert_eq!(
            pipeline.imp().seeks.lock().unwrap().last(),
            Some(&(40.0, 1.0))
        );
        assert!(matches!(events.borrow().last(), Some(Event::SeekRefused)));
        assert_eq!(player.progress(), Some((3.0, 60.0)));

        pipeline.imp().refuse_seek.store(false, Ordering::Relaxed);
        player.seek_by(5.0);
        assert_eq!(player.set_playback_rate(1.5), Ok(1.5));
        pipeline.imp().refuse_seek.store(true, Ordering::Relaxed);
        finish_async(
            &player.playbin,
            &player.seek_target,
            &player.playback,
            &player.on_event,
        );
        assert!(matches!(
            events.borrow().last(),
            Some(Event::PlaybackRateError(PlaybackRateError::SeekRefused))
        ));
        assert_eq!(player.playback_rate(), 1.0);
        assert_eq!(player.progress(), Some((3.0, 60.0)));
    });
}

#[test]
fn missing_completion_discards_queue_and_navigation_cancels_timeout() {
    with_player(|mut player, pipeline| {
        let events = Rc::new(RefCell::new(Vec::new()));
        let observed = events.clone();
        player.on_event = Rc::new(move |event| observed.borrow_mut().push(event));
        player.play(Path::new("/tmp/old.mp4"), None).unwrap();
        player.seek_fraction(0.5);
        player.set_playback_rate(1.5).unwrap();
        player.seek_fraction(0.8);
        std::thread::sleep(playback::SEEK_SETTLE);
        expire_seek(&player.playbin, &player.playback, &player.on_event);
        assert!(matches!(events.borrow().last(), Some(Event::SeekTimedOut)));
        assert_eq!(player.progress(), Some((3.0, 60.0)));
        assert_eq!(player.playback_rate(), 1.0);
        assert_eq!(pipeline.imp().seeks.lock().unwrap().len(), 1);
        expire_seek(&player.playbin, &player.playback, &player.on_event);
        assert_eq!(events.borrow().len(), 1, "timeout reports once");
        finish_async(
            &player.playbin,
            &player.seek_target,
            &player.playback,
            &player.on_event,
        );
        assert_eq!(
            pipeline.imp().seeks.lock().unwrap().len(),
            1,
            "late completion cannot replay the discarded queue"
        );
        player.seek_by(5.0);
        player.seek_fraction(0.9);
        player.play(Path::new("/tmp/new.mp4"), None).unwrap();
        std::thread::sleep(playback::SEEK_SETTLE);
        expire_seek(&player.playbin, &player.playback, &player.on_event);
        assert_eq!(events.borrow().len(), 1, "navigation cancels old work");
        assert_eq!(player.progress(), Some((3.0, 60.0)));
        player.stop().unwrap();
        assert_eq!(player.playback.borrow().pending_seek_position(), None);
        assert_eq!(pipeline.current_state(), gst::State::Null);
    });
}

#[test]
#[ignore = "requires GTK, GStreamer codecs and KINA_TRANSITION_VIDEO; no windows mapped"]
fn real_pipeline_seeks_rates_missing_completion_and_cleanup() {
    gtk4::init().unwrap();
    let video = PathBuf::from(
        std::env::var_os("KINA_TRANSITION_VIDEO").expect("provide a local test video"),
    );
    let events = Rc::new(RefCell::new(Vec::new()));
    let observed = events.clone();
    let player = Player::new(move |event| observed.borrow_mut().push(event)).unwrap();
    let playback = Rc::downgrade(&player.playback);
    glib::MainContext::default().block_on(async {
        player.play(&video, None).unwrap();
        wait_for_playback(&player).await;
        player.toggle_pause().unwrap();
        for playing in [false, true] {
            if playing {
                player.toggle_pause().unwrap();
            }
            for rate in [1.5, 0.75, 1.0] {
                player.seek_fraction(0.4);
                player.seek_by(5.0);
                player.seek_by(-2.0);
                player.set_playback_rate(rate).unwrap();
                glib::timeout_future(std::time::Duration::from_millis(700)).await;
                assert_eq!(player.playback_rate(), rate);
                assert!(player.playback.borrow().pending_seek_position().is_none());
                let actual = player
                    .playbin
                    .query_position::<gst::ClockTime>()
                    .unwrap()
                    .seconds_f64();
                let (_, duration) = player.progress().unwrap();
                assert!(
                    (actual - (duration * 0.4 + 3.0)).abs() < if playing { 1.5 } else { 0.2 },
                    "seek landed at {actual}"
                );
                assert_eq!(player.is_playing(), playing);
            }
        }
        player.toggle_pause().unwrap();
        // Drain the pause completion before suppressing future seek completions.
        glib::timeout_future(std::time::Duration::from_millis(200)).await;
        assert_eq!(player.playbin.current_state(), gst::State::Paused);
        assert!(events.borrow().iter().all(|event| !matches!(
            event,
            Event::SeekRefused
                | Event::SeekTimedOut
                | Event::PlaybackRateError(_)
                | Event::Error(_)
        )));
        player
            .playbin
            .bus()
            .unwrap()
            .set_sync_handler(|_, message| {
                if matches!(message.view(), gst::MessageView::AsyncDone(_)) {
                    gst::BusSyncReply::Drop
                } else {
                    gst::BusSyncReply::Pass
                }
            });
        player.seek_fraction(0.2);
        player.set_playback_rate(2.0).unwrap();
        player.seek_fraction(0.8);
        glib::timeout_future(std::time::Duration::from_millis(1800)).await;
        assert_eq!(
            events
                .borrow()
                .iter()
                .filter(|event| matches!(event, Event::SeekTimedOut))
                .count(),
            1
        );
        assert_eq!(player.playback_rate(), 1.0, "queued rate must be discarded");
        let (position, duration) = player.progress().unwrap();
        assert!(
            (position - duration * 0.2).abs() < 0.2,
            "progress must report actual position"
        );
        player.seek_fraction(0.6);
        player.seek_fraction(0.9);
        player.play(&video, None).unwrap();
        wait_for_playback(&player).await;
        glib::timeout_future(std::time::Duration::from_millis(1700)).await;
        assert_eq!(
            events
                .borrow()
                .iter()
                .filter(|event| matches!(event, Event::SeekTimedOut))
                .count(),
            1,
            "navigation cancels old feedback"
        );
        assert!(player.progress().unwrap().0 < 4.0);
        player.stop().unwrap();
        assert_eq!(player.playbin.current_state(), gst::State::Null);
        assert_eq!(player.seek_target.current_state(), gst::State::Null);
    });
    drop(player);
    assert!(
        playback.upgrade().is_none(),
        "watchdog and bus must release playback on drop"
    );
}

#[test]
fn expired_queue_is_discarded_before_late_completion_or_new_input() {
    for completion_first in [false, true] {
        with_player(|mut player, pipeline| {
            let events = Rc::new(RefCell::new(Vec::new()));
            let observed = events.clone();
            player.on_event = Rc::new(move |event| observed.borrow_mut().push(event));
            player.play(Path::new("/tmp/movie.mp4"), None).unwrap();
            player.seek_fraction(0.4);
            player.set_playback_rate(1.5).unwrap();
            player.seek_fraction(0.8);
            std::thread::sleep(playback::SEEK_SETTLE);
            if completion_first {
                finish_async(
                    &player.playbin,
                    &player.seek_target,
                    &player.playback,
                    &player.on_event,
                );
                assert_eq!(pipeline.imp().seeks.lock().unwrap().len(), 1);
                assert_eq!(player.progress(), Some((3.0, 60.0)));
            } else {
                player.seek_by(5.0);
                assert_eq!(
                    pipeline.imp().seeks.lock().unwrap().last(),
                    Some(&(8.0, 1.0))
                );
            }
            assert_eq!(player.playback_rate(), 1.0);
            assert_eq!(events.borrow().len(), 1);
            assert!(matches!(events.borrow()[0], Event::SeekTimedOut));
            expire_seek(&player.playbin, &player.playback, &player.on_event);
            assert_eq!(events.borrow().len(), 1);
        });
    }
}

#[test]
fn missing_recovery_seek_completion_restores_playing_or_paused_state() {
    for playing in [false, true] {
        with_player(|player, _| {
            let recovery = PlaybackRecovery {
                position: 23.5,
                rate: 1.5,
                playing,
                subtitle: None,
            };
            player
                .restore_playback(Path::new("/tmp/movie.mp4"), &recovery)
                .unwrap();
            finish_async(
                &player.playbin,
                &player.seek_target,
                &player.playback,
                &player.on_event,
            );
            assert!(player.playback.borrow().is_resuming());
            std::thread::sleep(playback::SEEK_SETTLE);
            expire_seek(&player.playbin, &player.playback, &player.on_event);
            assert!(!player.playback.borrow().is_resuming());
            assert_eq!(player.is_playing(), playing);
            assert_eq!(player.progress(), Some((3.0, 60.0)));
            assert_eq!(player.playback_rate(), 1.5);
        });
    }
}
