//! Desktop integration checks for first-frame scheduling.

use super::*;

#[test]
#[ignore = "requires a desktop session"]
fn rapid_navigation_bounds_slow_decodes() {
    gtk::init().unwrap();
    let gtk_app = gtk::Application::builder()
        .application_id("io.github.TheRealShek.Kina.DecodeTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    gtk_app.register(gio::Cancellable::NONE).unwrap();
    let app = App::new(&gtk_app, Config::default());
    let dir = tempfile::tempdir().unwrap();
    for i in 0..12 {
        std::fs::write(dir.path().join(format!("{i:02}.png")), []).unwrap();
    }
    let gate = gio::Cancellable::new();
    loader::SLOW_TEST.with(|paths| *paths.borrow_mut() = Some((Vec::new(), gate.clone())));
    app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
    for i in 1..11 {
        app.show_index(
            i,
            Arrival::Step {
                direction: Direction::Next,
                budget: SKIP_BUDGET,
            },
        );
        let context = glib::MainContext::default();
        for _ in 0..100 {
            if !context.pending() {
                break;
            }
            context.iteration(false);
        }
    }
    let paths = loader::SLOW_TEST.with(|paths| paths.borrow().as_ref().unwrap().0.clone());
    app.shutdown();
    loader::SLOW_TEST.with(|paths| paths.borrow_mut().take());
    gate.cancel();
    glib::MainContext::default().block_on(glib::timeout_future(Duration::from_millis(100)));
    assert_eq!(
        paths,
        [dir.path().join("01.png"), dir.path().join("02.png")]
    );
}

#[test]
#[ignore = "requires a Wayland session"]
fn prefetch_budget_never_blocks_a_foreground_decode() {
    let app = edit_test_app_with_budget(0);
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("a.png");
    let second = dir.path().join("b.png");
    write_test_image(&first, 12);
    write_test_image(&second, 20);
    app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());

    let gate = gio::Cancellable::new();
    gate.cancel();
    loader::SLOW_TEST.with(|state| *state.borrow_mut() = Some((Vec::new(), gate)));
    app.show_index(0, Arrival::Direct);
    glib::MainContext::default().block_on(async {
        wait_for_image(&app, &first, 12).await;
        let (started, _) = loader::SLOW_TEST.with(|state| state.take().unwrap());
        assert_eq!(started, [first]);

        let cancel = gio::Cancellable::new();
        let result = loader::decode(&second, &cancel, |_| unreachable!(), || Some(10))
            .await
            .unwrap();
        assert!(result.is_none());

        app.navigate(Direction::Next);
        wait_for_image(&app, &second, 20).await;
    });
    app.shutdown();
}

/// Run separately from other GTK tests. Fixture generation and /proc sampling
/// are external so this exercises the actual Viewer without test decode gates.
#[test]
#[ignore = "requires a desktop session and KINA_STRESS_DIR image fixtures"]
fn sustained_real_decodes() {
    gtk::init().unwrap();
    let gtk_app = gtk::Application::builder()
        .application_id("io.github.TheRealShek.Kina.DecodeStress")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    gtk_app.register(gio::Cancellable::NONE).unwrap();
    let app = App::new(&gtk_app, Config::default());
    let directory = std::env::var_os("KINA_STRESS_DIR")
        .expect("set KINA_STRESS_DIR to an image fixture folder");
    let folder = Folder::scan(Path::new(&directory), app.cfg.sort).unwrap();
    let count = folder.len();
    assert!(count >= 12, "provide at least 12 images");
    app.install_folder(folder);
    let context = glib::MainContext::default();
    for cycle in 0..6 {
        crate::applog!(
            "stress: navigation cycle {cycle}, pid={}",
            std::process::id()
        );
        for i in 0..200 {
            app.show_index(i % count, Arrival::Direct);
            context.block_on(glib::timeout_future(Duration::from_millis(25)));
        }
        crate::applog!("stress: settling cycle {cycle}");
        context.block_on(glib::timeout_future(Duration::from_secs(3)));
        assert!(matches!(*app.media.borrow(), MediaState::Image { .. }));
    }
    app.clear_media();
    app.shutdown();
    context.block_on(glib::timeout_future(Duration::from_millis(250)));
}

/// Exercise actual folder workers and stale open delivery on the GTK context.
#[test]
#[ignore = "requires a GNOME/Wayland session; run separately with --ignored --exact"]
fn large_folder_open_stays_responsive_and_latest_request_wins() {
    gtk::init().unwrap();
    let gtk_app = gtk::Application::builder()
        .application_id("io.github.TheRealShek.Kina.OpenTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    gtk_app.register(gio::Cancellable::NONE).unwrap();
    let mut cfg = Config::default();
    cfg.sort.order = config::SortOrder::Date;
    let app = App::new(&gtk_app, cfg);
    let large = tempfile::tempdir().unwrap();
    for i in 0..20_000 {
        std::fs::write(large.path().join(format!("{i:05}.png")), []).unwrap();
    }
    let latest = tempfile::tempdir().unwrap();
    let decode_gate = gio::Cancellable::new();
    loader::SLOW_TEST.with(|paths| *paths.borrow_mut() = Some((Vec::new(), decode_gate.clone())));
    let context = glib::MainContext::default();
    app.open_path(&large.path().join("00000.png"));
    context.block_on(async {
        let start = std::time::Instant::now();
        let mut last = start;
        let mut max_gap = Duration::ZERO;
        let mut ticks = 0;
        while app.navigation.borrow().directory() != Some(large.path()) {
            glib::timeout_future(Duration::from_millis(1)).await;
            let now = std::time::Instant::now();
            max_gap = max_gap.max(now.duration_since(last));
            last = now;
            ticks += 1;
            assert!(start.elapsed() < Duration::from_secs(30));
        }
        eprintln!(
            "20,000 date-sorted media entries: {:?}, {ticks} GTK ticks, max gap {max_gap:?}",
            start.elapsed()
        );
        assert!(ticks > 1);
        let first = large.path().join("00000.png");
        loader::SLOW_TEST.with(|state| {
            let state = state.borrow();
            let paths = &state.as_ref().unwrap().0;
            assert_eq!(paths.first(), Some(&first));
            assert_eq!(paths.iter().filter(|path| **path == first).count(), 1);
        });
        app.open_path(large.path());
        for _ in 0..100 {
            app.open_path(latest.path());
        }
        while app.navigation.borrow().directory() != Some(latest.path()) {
            glib::timeout_future(Duration::from_millis(1)).await;
            assert!(start.elapsed() < Duration::from_secs(30));
        }
        assert!(matches!(*app.media.borrow(), MediaState::Error(_)));
        app.shutdown();
        loader::SLOW_TEST.with(|paths| paths.borrow_mut().take());
        decode_gate.cancel();
        glib::timeout_future(Duration::from_millis(100)).await;
    });
}

#[test]
#[ignore = "requires a Wayland session"]
fn file_open_holds_early_frames_until_selection_and_discards_invalidations() {
    let app = edit_test_app();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.png");
    write_test_image(&path, 3);
    let context = glib::MainContext::default();

    let finish_early = |path: &Path| {
        app.begin_open_decode(path);
        context.block_on(async {
            let start = std::time::Instant::now();
            while app.opening.borrow().as_ref().unwrap().result.is_none() {
                assert!(start.elapsed() < Duration::from_secs(5));
                glib::timeout_future(Duration::from_millis(5)).await;
            }
        });
    };
    for invalidate in [true, false] {
        finish_early(&path);
        assert!(matches!(*app.media.borrow(), MediaState::Empty));
        assert!(!app.cache.contains(&path));

        if invalidate {
            app.invalidate_decode(&path);
            assert!(app.opening.borrow().as_ref().unwrap().result.is_none());
            app.cancel_open_decode();
            write_test_image(&path, 7);
        }
    }

    app.apply_open_outcome(OpenOutcome::File {
        path: path.clone(),
        folder: Folder::scan(dir.path(), app.cfg.sort).unwrap(),
    });
    assert_eq!(app.view.texture_size(), Some((7, 1)));
    assert!(app.cache.contains(&path));

    let other = tempfile::tempdir().unwrap();
    let broken = other.path().join("broken.png");
    std::fs::write(&broken, []).unwrap();
    write_test_image(&other.path().join("a.png"), 5);
    finish_early(&broken);
    app.apply_open_outcome(OpenOutcome::File {
        path: broken.clone(),
        folder: Folder::scan(other.path(), app.cfg.sort).unwrap(),
    });
    assert!(matches!(&*app.media.borrow(), MediaState::Error(path) if path == &broken));
    assert_eq!(app.name_label.text(), "broken.png");
    assert_eq!(app.pos_label.text(), position_text(1, 2));
    app.shutdown();
}

fn edit_test_app() -> Rc<App> {
    gtk::init().unwrap();
    let gtk_app = gtk::Application::builder()
        .application_id("io.github.TheRealShek.Kina.ExternalEditTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    gtk_app.register(gio::Cancellable::NONE).unwrap();
    App::new(&gtk_app, Config::default())
}

fn test_image(width: i32) -> Rc<Decoded> {
    let stride = usize::try_from(width).unwrap() * 4;
    let texture = gdk::MemoryTexture::new(
        width,
        1,
        gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from_owned(vec![255_u8; stride]),
        stride,
    );
    Rc::new(Decoded::Static {
        texture: texture.into(),
        bytes: stride,
    })
}

fn write_test_image(path: &Path, width: i32) {
    // std::fs::write truncates the existing inode; GDK's path writer replaces
    // atomically, which would miss the in-place-edit regression.
    std::fs::write(path, test_image(width).first_texture().save_to_png_bytes()).unwrap();
}

async fn wait_for_image(app: &App, path: &Path, width: i32) {
    let start = std::time::Instant::now();
    loop {
        if matches!(&*app.media.borrow(), MediaState::Image { path: current, decoded, .. }
            if current == path && decoded.first_texture().width() == width)
        {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "expected image width {width} at {}",
            path.display()
        );
        glib::timeout_future(Duration::from_millis(5)).await;
    }
    assert_eq!(
        app.cache.get(path).unwrap().0.first_texture().width(),
        width
    );
}

#[test]
#[ignore = "requires a GNOME/Wayland session; run separately with --ignored --exact"]
fn external_image_edits_refresh_current_and_cached_contents() {
    let app = edit_test_app();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.png");
    let neighbor = dir.path().join("b.png");
    write_test_image(&path, 2);
    write_test_image(&neighbor, 10);
    app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
    app.show_index(0, Arrival::Direct);
    glib::MainContext::default().block_on(async {
        wait_for_image(&app, &path, 2).await;
        write_test_image(&path, 3);
        wait_for_image(&app, &path, 3).await;

        // An atomic replacement must refresh the same logical destination.
        let replacement = dir.path().join("replacement.tmp");
        write_test_image(&replacement, 4);
        std::fs::rename(&replacement, &path).unwrap();
        wait_for_image(&app, &path, 4).await;

        // Edit a cached neighbor without moving the current destination.
        app.show_index(1, Arrival::Direct);
        wait_for_image(&app, &neighbor, 10).await;
        write_test_image(&path, 5);
        glib::timeout_future(Duration::from_millis(250)).await;
        assert_eq!(
            app.navigation.borrow().current_path(),
            Some(neighbor.as_path())
        );
        assert!(!app.cache.contains(&path));
        app.show_index(0, Arrival::Direct);
        wait_for_image(&app, &path, 5).await;

        // Removal retains the viewed snapshot. Recreating the path must never
        // reattach it or reload the new contents before explicit navigation.
        std::fs::remove_file(&path).unwrap();
        glib::timeout_future(Duration::from_millis(250)).await;
        assert!(app.media.borrow().detached());
        assert!(!app.cache.contains(&path));
        write_test_image(&path, 6);
        glib::timeout_future(Duration::from_millis(250)).await;
        assert!(app.media.borrow().detached());
        assert_eq!(app.navigation.borrow().current_path(), None);
        let index = app.navigation.borrow().index_of(&path).unwrap();
        app.show_index(index, Arrival::Direct);
        wait_for_image(&app, &path, 6).await;
        app.shutdown();
    });
}

#[test]
#[ignore = "requires a GNOME/Wayland session; run separately with --ignored --exact"]
fn content_events_reject_late_successes_and_coalesce_refresh() {
    let app = edit_test_app();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.png");
    write_test_image(&path, 3);
    app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
    // Inject events deterministically; the real monitor path is covered above.
    app.monitor.borrow_mut().take().unwrap().cancel();
    let destination = app.navigation.borrow_mut().select(0).unwrap();
    let set = app.navigation.borrow().set_id().unwrap();
    let file = gio::File::for_path(&path);
    let gate = gio::Cancellable::new();
    loader::SLOW_TEST.with(|paths| *paths.borrow_mut() = Some((Vec::new(), gate.clone())));

    // Deliver a successful old decode through the production completion handler
    // after invalidation, for both foreground and speculative work.
    for foreground in [true, false] {
        let demand = foreground.then(|| {
            (
                path.clone(),
                DecodeTarget::Selected(destination.generation, Arrival::Direct),
            )
        });
        let neighbors = (!foreground).then(|| path.clone());
        app.decodes.borrow_mut().replace(demand, neighbors);
        let job = app.decodes.borrow_mut().start().unwrap();
        *app.media.borrow_mut() = MediaState::Loading {
            path: path.clone(),
            snapshot: None,
        };
        app.on_fs_event(set, &file, None, gio::FileMonitorEvent::Changed);
        assert!(job.cancellable.is_cancelled());
        app.on_decode_completed(path.clone(), Ok((test_image(2), "image/png".into())));
        assert!(!app.cache.contains(&path));
        assert!(matches!(*app.media.borrow(), MediaState::Loading { .. }));
    }
    for _ in 0..100 {
        app.on_fs_event(set, &file, None, gio::FileMonitorEvent::ChangesDoneHint);
    }
    glib::MainContext::default().block_on(async {
        glib::timeout_future(Duration::from_millis(150)).await;
        let starts = loader::SLOW_TEST.with(|paths| paths.borrow().as_ref().unwrap().0.len());
        assert_eq!(
            starts, 1,
            "a content-event burst should launch one replacement"
        );
        loader::SLOW_TEST.with(|paths| paths.borrow_mut().take());
        gate.cancel();
        wait_for_image(&app, &path, 3).await;

        // A queued refresh belongs to its navigation set, even when the same
        // folder is reopened, and cannot survive close.
        app.on_fs_event(set, &file, None, gio::FileMonitorEvent::Changed);
        app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
        assert!(app.fs_refresh_timer.0.borrow().is_none());
        app.show_index(0, Arrival::Direct);
        wait_for_image(&app, &path, 3).await;
        let generation = app.navigation.borrow().generation();
        app.on_fs_event(set, &file, None, gio::FileMonitorEvent::Changed);
        assert_eq!(app.navigation.borrow().generation(), generation);
        assert!(app.cache.contains(&path));
        let current_set = app.navigation.borrow().set_id().unwrap();
        app.on_fs_event(current_set, &file, None, gio::FileMonitorEvent::Changed);
        app.shutdown();
        assert!(app.fs_refresh_timer.0.borrow().is_none());
        glib::timeout_future(Duration::from_millis(150)).await;
        assert!(!app.cache.contains(&path));
    });
}

#[test]
#[ignore = "requires a GNOME/Wayland session; run separately with --ignored --exact"]
fn renamed_image_waits_for_metadata_before_reloading() {
    let app = edit_test_app();
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("old.png");
    let new = dir.path().join("new.png");
    write_test_image(&old, 3);
    app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
    app.monitor.borrow_mut().take().unwrap().cancel();
    app.show_index(0, Arrival::Direct);
    glib::MainContext::default().block_on(async {
        wait_for_image(&app, &old, 3).await;
        let gate = gio::Cancellable::new();
        monitor::SNAPSHOT_TEST_GATE.with(|slot| *slot.borrow_mut() = Some(gate.clone()));
        let set = app.navigation.borrow().set_id().unwrap();
        std::fs::rename(&old, &new).unwrap();
        app.on_fs_event(
            set,
            &gio::File::for_path(&old),
            Some(&gio::File::for_path(&new)),
            gio::FileMonitorEvent::Renamed,
        );
        glib::timeout_future(Duration::from_millis(250)).await;
        assert!(
            matches!(*app.media.borrow(), MediaState::Loading { .. }),
            "must not decode the vanished source while metadata is pending"
        );
        assert!(app.fs_refresh_timer.0.borrow().is_none());
        assert!(!app.cache.contains(&old));
        monitor::SNAPSHOT_TEST_GATE.with(|slot| slot.borrow_mut().take());
        gate.cancel();
        wait_for_image(&app, &new, 3).await;

        // A destination that vanishes before validation detaches the static
        // snapshot instead of leaving it permanently Loading.
        let broken = dir.path().join("broken.png");
        std::fs::rename(&new, &broken).unwrap();
        std::fs::remove_file(&broken).unwrap();
        std::os::unix::fs::symlink("broken.png", &broken).unwrap();
        app.on_fs_event(
            set,
            &gio::File::for_path(&new),
            Some(&gio::File::for_path(&broken)),
            gio::FileMonitorEvent::Renamed,
        );
        let start = std::time::Instant::now();
        while !app.media.borrow().detached() {
            assert!(start.elapsed() < Duration::from_secs(5));
            glib::timeout_future(Duration::from_millis(5)).await;
        }
        app.shutdown();
    });
}

#[test]
#[ignore = "requires a GNOME/Wayland session; run separately with --ignored --exact"]
fn pending_rename_survives_deletion_and_a_second_rename() {
    let app = edit_test_app();
    glib::MainContext::default().block_on(async {
        for mode in 0..4 {
            let deleted = mode == 0;
            let dir = tempfile::tempdir().unwrap();
            let old = dir.path().join("a.png");
            let intermediate = dir.path().join("b.png");
            let final_path = dir.path().join("c.png");
            let neighbor = dir.path().join("z.png");
            write_test_image(&old, 3);
            write_test_image(&neighbor, 10);
            if mode == 3 {
                write_test_image(&final_path, 7);
            }
            app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
            app.monitor.borrow_mut().take().unwrap().cancel();
            app.show_index(0, Arrival::Direct);
            wait_for_image(&app, &old, 3).await;
            let set = app.navigation.borrow().set_id().unwrap();
            let gate = gio::Cancellable::new();
            monitor::SNAPSHOT_TEST_GATE.with(|slot| *slot.borrow_mut() = Some(gate.clone()));
            std::fs::rename(&old, &intermediate).unwrap();
            app.on_fs_event(
                set,
                &gio::File::for_path(&old),
                Some(&gio::File::for_path(&intermediate)),
                gio::FileMonitorEvent::Renamed,
            );
            glib::timeout_future(Duration::from_millis(10)).await;
            if deleted {
                std::fs::remove_file(&intermediate).unwrap();
                app.on_fs_event(
                    set,
                    &gio::File::for_path(&intermediate),
                    None,
                    gio::FileMonitorEvent::Deleted,
                );
                assert!(app.media.borrow().detached());
            } else if mode == 1 {
                std::fs::rename(&intermediate, &final_path).unwrap();
                app.on_fs_event(
                    set,
                    &gio::File::for_path(&intermediate),
                    Some(&gio::File::for_path(&final_path)),
                    gio::FileMonitorEvent::Renamed,
                );
            }
            if mode == 2 {
                write_test_image(&old, 9);
                app.on_fs_event(
                    set,
                    &gio::File::for_path(&old),
                    None,
                    gio::FileMonitorEvent::Created,
                );
            } else if mode == 3 {
                std::fs::rename(&final_path, &intermediate).unwrap();
                app.on_fs_event(
                    set,
                    &gio::File::for_path(&final_path),
                    Some(&gio::File::for_path(&intermediate)),
                    gio::FileMonitorEvent::Renamed,
                );
            }
            glib::timeout_future(Duration::from_millis(150)).await;
            monitor::SNAPSHOT_TEST_GATE.with(|slot| slot.borrow_mut().take());
            gate.cancel();
            if deleted {
                assert!(matches!(&*app.media.borrow(), MediaState::Image { path, decoded, detached: true, .. }
                    if path == &intermediate && decoded.first_texture().width() == 3));
                assert_eq!(app.navigation.borrow().current_path(), None);
                app.dispatch_action(Action::Next);
            }
            let (expected, width) = match mode {
                0 => (&neighbor, 10),
                1 => (&final_path, 3),
                2 => (&intermediate, 3),
                _ => (&intermediate, 7),
            };
            wait_for_image(&app, expected, width).await;
            glib::timeout_future(Duration::from_millis(20)).await;
            if mode == 2 {
                let index = app.navigation.borrow().index_of(&old).unwrap();
                app.show_index(index, Arrival::Direct);
                wait_for_image(&app, &old, 9).await;
            } else {
                assert!(app.navigation.borrow().index_of(&old).is_none());
            }
            if mode <= 1 {
                assert!(app.navigation.borrow().index_of(&intermediate).is_none());
            }
        }
        app.shutdown();
    });
}

#[test]
#[ignore = "requires a GNOME/Wayland session; run separately with --ignored --exact"]
fn folder_replacement_releases_cached_images() {
    let app = edit_test_app();
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let path = old.path().join("a.png");
    write_test_image(&path, 3);
    app.install_folder(Folder::scan(old.path(), app.cfg.sort).unwrap());
    let decoded = test_image(3);
    let weak = Rc::downgrade(&decoded);
    app.cache
        .put_foreground(path.clone(), decoded, "image/png".into());
    app.install_folder(Folder::scan(old.path(), app.cfg.sort).unwrap());
    assert!(
        app.cache.contains(&path),
        "same-folder opens retain cache hits"
    );
    app.install_folder(Folder::scan(new.path(), app.cfg.sort).unwrap());
    assert!(
        weak.upgrade().is_none(),
        "old decoded storage remains cached"
    );
    app.shutdown();
}

#[test]
#[ignore = "requires a GNOME/Wayland session; run separately with --ignored --exact"]
fn folder_cleanup_rejects_late_decodes_and_preserves_operations() {
    let app = edit_test_app();
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let path = old.path().join("a.png");
    write_test_image(&path, 3);
    for foreground in [true, false] {
        app.install_folder(Folder::scan(old.path(), app.cfg.sort).unwrap());
        let destination = app.navigation.borrow_mut().select(0).unwrap();
        app.decodes.borrow_mut().replace(
            foreground.then(|| {
                (
                    path.clone(),
                    DecodeTarget::Selected(destination.generation, Arrival::Direct),
                )
            }),
            (!foreground).then(|| path.clone()),
        );
        let job = app.decodes.borrow_mut().start().unwrap();
        app.install_folder(Folder::scan(new.path(), app.cfg.sort).unwrap());
        assert!(job.cancellable.is_cancelled());
        // Even an immediate return must not revive cancelled work.
        app.install_folder(Folder::scan(old.path(), app.cfg.sort).unwrap());
        app.on_decode_completed(path.clone(), Ok((test_image(2), "image/png".into())));
        assert!(!app.cache.contains(&path));
    }
    app.navigation.borrow_mut().select(0).unwrap();
    let save = app
        .operations
        .borrow_mut()
        .start_save(&app.navigation.borrow(), &path, 1)
        .unwrap();
    app.install_folder(Folder::scan(new.path(), app.cfg.sort).unwrap());
    assert!(
        app.operations
            .borrow_mut()
            .finish_save(&save, &app.navigation.borrow())
            .is_none()
    );

    app.install_folder(Folder::scan(old.path(), app.cfg.sort).unwrap());
    app.navigation.borrow_mut().select(0).unwrap();
    let trash = app
        .operations
        .borrow_mut()
        .start_trash(&app.navigation.borrow(), &path)
        .unwrap();
    app.operations.borrow_mut().finish_test_trash(trash);
    for error in [false, true] {
        app.cache
            .put_foreground(path.clone(), test_image(3), "image/png".into());
        let set = app.navigation.borrow().set_id();
        if error {
            app.show_error(&path, "test error");
        } else {
            app.empty_state("test empty");
        }
        assert!(!app.cache.contains(&path));
        assert_eq!(app.navigation.borrow().set_id(), set);
        assert!(app.operations.borrow().has_undo());
    }
    app.shutdown();
}

/// Exercise pipeline reuse with transport polling on the actual GTK frame clock.
/// Run under an external timeout as a lock inversion can stop GLib timers too.
#[test]
#[ignore = "requires GNOME/Wayland and KINA_TRANSITION_VIDEO; run separately under timeout"]
fn repeated_image_video_transitions_keep_gtk_responsive() {
    let app = edit_test_app();
    let video = PathBuf::from(
        std::env::var_os("KINA_TRANSITION_VIDEO").expect("provide a local test video"),
    );
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("image.png");
    write_test_image(&image, 3);
    let broken_video = dir.path().join("broken.webm");
    std::fs::write(&broken_video, "not a video").unwrap();
    glib::MainContext::default().block_on(async {
        for cycle in 0..10 {
            app.open_path(&video);
            let start = std::time::Instant::now();
            loop {
                glib::timeout_future(Duration::from_millis(10)).await;
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "video did not start in cycle {cycle}"
                );
                if app
                    .player
                    .borrow()
                    .as_ref()
                    .and_then(|p| p.progress())
                    .is_some_and(|(position, _)| position > 0.1)
                {
                    break;
                }
            }
            app.update_transport();
            app.open_path(&image);
            wait_for_image(&app, &image, 3).await;
            glib::timeout_future(Duration::from_millis(50)).await;
            if cycle % 3 == 0 {
                app.open_path(&broken_video);
                let start = std::time::Instant::now();
                while !matches!(&*app.media.borrow(), MediaState::Error(path) if path == &broken_video) {
                    assert!(start.elapsed() < Duration::from_secs(5), "broken video did not report an error");
                    glib::timeout_future(Duration::from_millis(10)).await;
                }
                assert!(!app.player.borrow().as_ref().unwrap().has_video());
                assert!(!app.cache.contains(&image));
            }
        }
        app.shutdown();
    });
}

/// Measures the typed navigation action through compositor presentation feedback,
/// rather than stopping the timer when the decoded cache lookup returns.
#[test]
#[ignore = "requires GNOME/Wayland and KINA_TRANSITION_IMAGES with three images"]
fn cached_navigation_presentation_latency() {
    let app = edit_test_app();
    let directory = PathBuf::from(
        std::env::var_os("KINA_TRANSITION_IMAGES").expect("provide an image fixture folder"),
    );
    app.install_folder(Folder::scan(&directory, app.cfg.sort).unwrap());
    assert_eq!(app.navigation.borrow().len(), 3);
    assert!(app.editable_mimes.borrow().is_none());
    app.present_default();
    let paths: Vec<_> = (0..3)
        .map(|i| app.navigation.borrow().get(i).unwrap().to_path_buf())
        .collect();
    app.show_index(1, Arrival::Direct);
    glib::MainContext::default().block_on(async {
        let start = std::time::Instant::now();
        while !paths.iter().all(|path| app.cache.contains(path)) || !app.win.is_mapped() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "fixtures did not load"
            );
            glib::timeout_future(Duration::from_millis(5)).await;
        }
        glib::timeout_future(Duration::from_millis(250)).await;
        assert!(app.editable_mimes.borrow().is_some());
        let changes = Rc::new(Cell::new(0));
        for widget in [
            app.status_area.upcast_ref::<gtk::Widget>(),
            app.control_bar.upcast_ref(),
        ] {
            let changes = changes.clone();
            widget.connect_visible_notify(move |_| changes.set(changes.get() + 1));
        }
        let clock = app.win.frame_clock().unwrap();
        let mut latencies = Vec::new();
        for i in 0..20 {
            let frame = Rc::new(Cell::new(None));
            let painted = frame.clone();
            let handler = clock.connect_after_paint(move |clock| {
                if painted.get().is_none() {
                    painted.set(Some(clock.frame_counter()));
                }
            });
            let started = glib::monotonic_time();
            app.dispatch_action(if i % 2 == 0 {
                Action::Next
            } else {
                Action::Previous
            });
            assert_eq!(
                changes.get(),
                0,
                "cache hits keep status and controls stable"
            );
            let expected = if i % 2 == 0 { &paths[2] } else { &paths[1] };
            assert_eq!(
                app.navigation.borrow().current_path(),
                Some(expected.as_path())
            );
            while frame.get().is_none() {
                assert!(
                    glib::monotonic_time() - started < 2_000_000,
                    "frame was not painted"
                );
                glib::timeout_future(Duration::from_millis(1)).await;
            }
            clock.disconnect(handler);
            let timings = clock.timings(frame.get().unwrap()).unwrap();
            while !timings.is_complete() {
                assert!(
                    glib::monotonic_time() - started < 2_000_000,
                    "no compositor feedback"
                );
                glib::timeout_future(Duration::from_millis(1)).await;
            }
            let presented = timings.presentation_time();
            assert!(
                presented >= started,
                "compositor did not provide a presentation timestamp"
            );
            latencies.push((presented - started) as f64 / 1000.0);
        }
        eprintln!("cached navigation action-to-presentation ms: {latencies:?}");
        assert!(
            latencies.iter().all(|latency| *latency < 100.0),
            "cached navigation exceeded NFR-1.2"
        );
        app.shutdown();
    });
}

#[test]
#[ignore = "requires GNOME/Wayland, a user trash, and ImageMagick; run separately"]
fn rotate_save_and_trash_undo_reload_after_cache_cleanup() {
    let app = edit_test_app();
    // The home filesystem supports freedesktop Trash; /tmp may be an internal mount.
    let dir = tempfile::tempdir_in(glib::user_cache_dir()).unwrap();
    let path = dir.path().join("image.png");
    write_test_image(&path, 3);
    app.open_path(&path);
    glib::MainContext::default().block_on(async {
        wait_for_image(&app, &path, 3).await;
        let set = app.navigation.borrow().set_id();
        app.dispatch_action(Action::RotateClockwise);
        app.dispatch_action(Action::Save);
        let start = std::time::Instant::now();
        while app.operations.borrow().is_saving() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "save did not settle"
            );
            glib::timeout_future(Duration::from_millis(5)).await;
        }
        wait_for_image(&app, &path, 1).await;
        app.dispatch_action(Action::Trash);
        let start = std::time::Instant::now();
        while !matches!(*app.media.borrow(), MediaState::Empty)
            || !app.operations.borrow().has_undo()
        {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "trash did not reach the empty state"
            );
            glib::timeout_future(Duration::from_millis(5)).await;
        }
        assert!(!path.exists());
        assert!(!app.cache.contains(&path));
        assert_eq!(app.navigation.borrow().set_id(), set);
        app.dispatch_action(Action::Undo);
        wait_for_image(&app, &path, 1).await;
        assert!(path.is_file());
        assert_eq!(app.navigation.borrow().set_id(), set);
        app.shutdown();
    });
}

#[test]
#[ignore = "requires an isolated Wayland session; run separately"]
fn background_presentation_never_shows_an_unpresented_window() {
    let app = edit_test_app();
    let path = PathBuf::from("/tmp/background.png");
    app.apply_decoded(path.clone(), test_image(3), "image/png".into(), 0);
    assert!(
        !app.win.is_visible(),
        "decode completion requested presentation"
    );
    app.show_error(&path, "test error");
    assert!(!app.win.is_visible(), "error requested presentation");
    app.empty_state("test empty");
    assert!(!app.win.is_visible(), "empty state requested presentation");
    app.present_default();
    assert!(app.win.is_visible(), "deliberate activation must present");
    app.shutdown();
    app.win.destroy();
}

#[test]
#[ignore = "requires an isolated Wayland session; run separately"]
fn external_moves_retain_one_static_image_and_disable_source_actions() {
    let app = edit_test_app();
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.png");
    let neighbor = dir.path().join("b.png");
    write_test_image(&path, 3);
    write_test_image(&neighbor, 10);
    app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
    app.show_index(0, Arrival::Direct);
    glib::MainContext::default().block_on(async {
        wait_for_image(&app, &path, 3).await;
        let snapshot = match &*app.media.borrow() {
            MediaState::Image { decoded, .. } => Rc::downgrade(decoded),
            _ => unreachable!(),
        };
        std::fs::rename(&path, outside.path().join("a.png")).unwrap();
        glib::timeout_future(Duration::from_millis(300)).await;
        assert!(matches!(&*app.media.borrow(), MediaState::Image { path: shown, .. } if shown == &path));
        assert!(snapshot.upgrade().is_some());
        for action in [Action::Trash, Action::Save, Action::ShowInFiles, Action::OpenWith, Action::Undo] {
            assert!(!action.enabled(app.workspace_state()), "{action:?}");
            app.dispatch_action(action);
        }
        assert!(neighbor.exists());
        // Recreating the old path and removing every neighbor must leave the
        // same pixels detached, with no cached history or source reattachment.
        write_test_image(&path, 7);
        std::fs::remove_file(&neighbor).unwrap();
        glib::timeout_future(Duration::from_millis(300)).await;
        assert!(matches!(&*app.media.borrow(), MediaState::Image { decoded, .. } if decoded.first_texture().width() == 3));
        app.dispatch_action(Action::Next);
        wait_for_image(&app, &path, 7).await;
        assert!(snapshot.upgrade().is_none());
        std::fs::remove_file(&path).unwrap();
        glib::timeout_future(Duration::from_millis(300)).await;
        assert!(matches!(*app.media.borrow(), MediaState::Image { .. }));
        assert!(app.navigation.borrow().is_empty());
        app.shutdown();
        assert!(matches!(*app.media.borrow(), MediaState::Empty));
    });
    app.win.destroy();
}

#[test]
#[ignore = "requires an isolated Wayland session; run separately"]
fn delayed_navigation_never_trashes_the_loading_destination() {
    let app = edit_test_app();
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.png");
    let b = dir.path().join("b.png");
    write_test_image(&a, 3);
    write_test_image(&b, 10);
    app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
    app.show_index(0, Arrival::Direct);
    glib::MainContext::default().block_on(async {
        wait_for_image(&app, &a, 3).await;
        app.cache.invalidate(&b);
        let gate = gio::Cancellable::new();
        loader::SLOW_TEST.with(|slot| *slot.borrow_mut() = Some((Vec::new(), gate.clone())));
        for _ in 0..5 {
            app.show_index(1, Arrival::Direct);
            assert!(matches!(*app.media.borrow(), MediaState::Loading { .. }));
            assert!(!Action::Trash.enabled(app.workspace_state()));
            app.dispatch_action(Action::Trash);
            app.trash_current();
            assert!(a.exists() && b.exists());
            assert!(
                !app.status_area.get_visible(),
                "loading cue must wait ~200 ms before appearing"
            );
            app.show_index(0, Arrival::Direct);
        }
        app.shutdown();
        loader::SLOW_TEST.with(|slot| slot.borrow_mut().take());
        gate.cancel();
        glib::timeout_future(Duration::from_millis(100)).await;
    });
    app.win.destroy();
}

#[test]
#[ignore = "requires an isolated Wayland session; run separately"]
fn cross_folder_rename_and_late_save_keep_snapshot_until_navigation() {
    let app = edit_test_app();
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let path = dir.path().join("only.png");
    let moved = outside.path().join("only.png");
    write_test_image(&path, 3);
    app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
    app.monitor.borrow_mut().take().unwrap().cancel();
    app.show_index(0, Arrival::Direct);
    glib::MainContext::default().block_on(async {
        wait_for_image(&app, &path, 3).await;
        let save = app
            .operations
            .borrow_mut()
            .start_save(&app.navigation.borrow(), &path, 1)
            .unwrap();
        let set = app.navigation.borrow().set_id().unwrap();
        std::fs::rename(&path, &moved).unwrap();
        app.on_fs_event(
            set,
            &gio::File::for_path(&path),
            Some(&gio::File::for_path(&moved)),
            gio::FileMonitorEvent::Renamed,
        );
        glib::timeout_future(Duration::from_millis(200)).await;
        assert!(app.media.borrow().detached());
        assert!(app.navigation.borrow().is_empty());
        assert!(
            app.operations
                .borrow_mut()
                .finish_save(&save, &app.navigation.borrow())
                .is_none()
        );
        app.dispatch_action(Action::Last);
        assert!(matches!(*app.media.borrow(), MediaState::Empty));
        app.shutdown();
    });
    app.win.destroy();
}

#[test]
#[ignore = "requires an isolated Wayland session; run separately"]
fn delayed_loading_keeps_filename_consistent_and_cancels_stale_timers() {
    let app = edit_test_app();
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.png");
    let b = dir.path().join("b.png");
    let c = dir.path().join("c.png");
    write_test_image(&a, 3);
    write_test_image(&b, 10);
    write_test_image(&c, 15);
    app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
    app.show_index(0, Arrival::Direct);
    glib::MainContext::default().block_on(async {
        wait_for_image(&app, &a, 3).await;
        assert_eq!(app.name_label.text(), "a.png");

        // Slow uncached transition A -> B: before LOADING_DELAY, keep A's
        // pixels and filename paired with no loading flash.
        app.cache.invalidate(&b);
        app.cache.invalidate(&c);
        let gate = gio::Cancellable::new();
        loader::SLOW_TEST.with(|slot| *slot.borrow_mut() = Some((Vec::new(), gate.clone())));
        app.show_index(1, Arrival::Direct);
        assert!(app.loading_timer.is_active());
        assert!(!app.status_area.get_visible());
        assert_eq!(app.name_label.text(), "a.png");
        assert_eq!(app.pos_label.text(), position_text(0, 3));
        assert_eq!(app.view.texture_size(), Some((3, 1)));

        // Metadata opened during the grace period must not show B under A's pill,
        // and updates when the 200 ms loading cue takes over.
        app.info_bar.set_active(true);
        let popover_text = || {
            app.metadata_box
                .first_child()
                .and_then(|row| row.last_child())
                .and_downcast::<gtk::Label>()
                .map(|label| label.text().to_string())
        };
        assert_eq!(popover_text().as_deref(), Some("Loading next item…"));

        // After LOADING_DELAY, clear A's pixels before switching name to B.
        glib::timeout_future(LOADING_DELAY + Duration::from_millis(60)).await;
        assert!(!app.loading_timer.is_active());
        assert!(app.status_area.get_visible());
        assert_eq!(app.status.text(), "Loading…");
        assert_eq!(app.view.texture_size(), None);
        assert_eq!(app.name_label.text(), "b.png");
        assert_eq!(app.pos_label.text(), position_text(1, 3));
        assert_eq!(app.status.accessible_role(), gtk::AccessibleRole::Status);
        let loaded_title = app
            .metadata_box
            .first_child()
            .and_downcast::<gtk::Label>()
            .map(|label| label.text().to_string());
        assert_eq!(loaded_title.as_deref(), Some("b.png"));

        // Rapid navigation B -> uncached C clears B's visible cue so C gets its own grace period.
        app.show_index(2, Arrival::Direct);
        assert!(app.loading_timer.is_active());
        assert!(!app.status_area.get_visible());

        // Rapid navigation C -> cached C cancels loading and shows C immediately.
        app.cache
            .put_foreground(c.clone(), test_image(15), "image/png".into());
        app.show_index(2, Arrival::Direct);
        assert!(!app.loading_timer.is_active());
        assert!(!app.status_area.get_visible());
        assert_eq!(app.name_label.text(), "c.png");
        assert_eq!(app.pos_label.text(), position_text(2, 3));
        assert_eq!(app.view.texture_size(), Some((15, 1)));
        assert!(!app.info_bar.is_active());
        app.info_bar.set_active(true);
        let arrived_title = app
            .metadata_box
            .first_child()
            .and_downcast::<gtk::Label>()
            .map(|label| label.text().to_string());
        assert_eq!(arrived_title.as_deref(), Some("c.png"));

        // Renaming slow uncached B -> D during the grace period must keep C's
        // filename and position over C's pixels and re-arm the loading timer
        // with the post-invalidation generation.
        app.monitor.borrow_mut().take().unwrap().cancel();
        let set = app.navigation.borrow().set_id().unwrap();
        let d = dir.path().join("d.png");
        let snapshot_gate = gio::Cancellable::new();
        monitor::SNAPSHOT_TEST_GATE.with(|slot| *slot.borrow_mut() = Some(snapshot_gate.clone()));
        app.show_index(1, Arrival::Direct);
        assert!(app.loading_timer.is_active());
        assert_eq!(app.name_label.text(), "c.png");
        std::fs::rename(&b, &d).unwrap();
        app.on_fs_event(
            set,
            &gio::File::for_path(&b),
            Some(&gio::File::for_path(&d)),
            gio::FileMonitorEvent::Renamed,
        );
        assert!(app.loading_timer.is_active());
        assert_eq!(app.name_label.text(), "c.png");
        assert_eq!(app.pos_label.text(), position_text(2, 3));
        assert_eq!(app.view.texture_size(), Some((15, 1)));

        // After the grace period, D's loading cue must actually fire even
        // while rename metadata validation is still blocked.
        glib::timeout_future(LOADING_DELAY + Duration::from_millis(60)).await;
        assert!(!app.loading_timer.is_active());
        assert!(app.status_area.get_visible());
        assert_eq!(app.status.text(), "Loading…");
        assert_eq!(app.view.texture_size(), None);
        assert_eq!(app.name_label.text(), "d.png");
        assert_eq!(app.pos_label.text(), position_text(2, 3));

        monitor::SNAPSHOT_TEST_GATE.with(|slot| slot.borrow_mut().take());
        snapshot_gate.cancel();

        // Shutdown cancels a pending loading timer.
        app.cache.invalidate(&c);
        app.show_index(1, Arrival::Direct);
        assert!(app.loading_timer.is_active());
        app.shutdown();
        assert!(!app.loading_timer.is_active());
        loader::SLOW_TEST.with(|slot| slot.borrow_mut().take());
        gate.cancel();
        glib::timeout_future(Duration::from_millis(100)).await;
    });
    app.win.destroy();
}

async fn wait_for_editable_mimes(app: &App) {
    let start = std::time::Instant::now();
    while app
        .editable_mimes
        .borrow()
        .as_ref()
        .is_none_or(BTreeSet::is_empty)
    {
        assert!(start.elapsed() < Duration::from_secs(5));
        glib::timeout_future(Duration::from_millis(10)).await;
    }
}

#[test]
#[ignore = "requires an isolated Wayland session; run separately"]
fn rotation_save_feedback_tracks_captured_angle_and_holds_chrome_and_focus() {
    let app = edit_test_app();
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.png");
    write_test_image(&a, 3);
    app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
    app.show_index(0, Arrival::Direct);
    glib::MainContext::default().block_on(async {
        wait_for_image(&app, &a, 3).await;
        wait_for_editable_mimes(&app).await;
        assert_eq!(
            app.rotation_status_label.accessible_role(),
            gtk::AccessibleRole::Status
        );

        app.dispatch_action(Action::RotateClockwise);
        app.update_save_enabled();
        assert!(app.save_btn.grab_focus());
        let save = app
            .operations
            .borrow_mut()
            .start_save(&app.navigation.borrow(), &a, 1)
            .unwrap();
        app.update_save_enabled();
        app.show_chrome();
        assert!(app.save_btn.get_visible());
        assert_eq!(app.save_btn.label().as_deref(), Some("Saving…"));
        assert_eq!(
            app.save_btn.tooltip_text().as_deref(),
            Some("Saving rotation to file…")
        );
        assert!(!app.save_action.is_enabled());
        assert!(!app.reset_rotation_btn.is_sensitive());
        assert_eq!(app.rotation_status_label.text(), "90° · Saving…");
        assert!(app.rotation_revealer.reveals_child());
        assert!(app.focus_is_inside(&app.view));
        app.hide_chrome();
        assert!(app.chrome_visible(), "chrome stays visible while saving");

        // Rotating again or resetting while saving keeps the captured 90° cue.
        app.dispatch_action(Action::RotateClockwise);
        app.update_save_enabled();
        assert_eq!(app.rotation_status_label.text(), "90° · Saving…");
        app.view.reset_rotation();
        app.update_save_enabled();
        assert!(app.rotation_revealer.reveals_child());
        assert_eq!(app.rotation_status_label.text(), "90° · Saving…");
        assert!(app.save_btn.get_visible());

        // Entering Quick Markup while saving keeps saving feedback visible in
        // the markup hint without hiding markup tools.
        app.dispatch_action(Action::Markup);
        assert!(app.view.is_marking_up());
        assert_eq!(
            app.controls_stack.visible_child_name().as_deref(),
            Some("markup")
        );
        assert!(app.markup_hint_revealer.reveals_child());
        assert_eq!(
            app.markup_hint.text(),
            "Saving 90° rotation… · Markup copies to clipboard"
        );
        app.dispatch_action(Action::Escape);
        assert!(!app.view.is_marking_up());
        assert!(app.rotation_revealer.reveals_child());
        assert_eq!(app.rotation_status_label.text(), "90° · Saving…");
        assert!(app.save_btn.get_visible());
        assert_eq!(app.save_btn.label().as_deref(), Some("Saving…"));

        // Cancelling (error recovery) while Quick Markup is open resets its
        // hint immediately; exiting restores retryable normal controls.
        app.dispatch_action(Action::Markup);
        assert!(app.view.is_marking_up());
        app.dispatch_action(Action::RotateClockwise);
        app.operations.borrow_mut().cancel_save(&save);
        app.update_save_enabled();
        assert_eq!(
            app.markup_hint.text(),
            "Copies to clipboard · Original unchanged"
        );
        app.dispatch_action(Action::Escape);
        assert!(!app.view.is_marking_up());
        assert!(app.save_btn.get_visible());
        assert_eq!(
            app.save_btn.label().as_deref(),
            Some("Save rotation to file")
        );
        assert!(app.save_action.is_enabled());
        assert!(app.reset_rotation_btn.is_sensitive());
        assert_eq!(app.rotation_status_label.text(), "90° preview");
        app.shutdown();
    });
    app.win.destroy();
}

#[test]
#[ignore = "requires an isolated Wayland session; run separately"]
fn rotation_save_feedback_scopes_to_path_across_navigation_and_refresh() {
    let app = edit_test_app();
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.png");
    let b = dir.path().join("b.png");
    write_test_image(&a, 3);
    write_test_image(&b, 10);
    app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
    app.show_index(0, Arrival::Direct);
    glib::MainContext::default().block_on(async {
        wait_for_image(&app, &a, 3).await;
        wait_for_editable_mimes(&app).await;
        app.dispatch_action(Action::RotateClockwise);
        let save = app
            .operations
            .borrow_mut()
            .start_save(&app.navigation.borrow(), &a, 1)
            .unwrap();
        app.update_save_enabled();

        // Navigating to B while A saves hides A's saving state on B and lets B fade.
        app.show_index(1, Arrival::Direct);
        wait_for_image(&app, &b, 10).await;
        app.dispatch_action(Action::RotateClockwise);
        app.update_save_enabled();
        assert!(!app.save_btn.get_visible());
        assert_eq!(
            app.save_btn.label().as_deref(),
            Some("Save rotation to file")
        );
        assert_eq!(app.rotation_status_label.text(), "90° preview");
        assert!(app.reset_rotation_btn.is_sensitive());

        // Returning to A while A's save is still in flight keeps showing saving feedback,
        // even though the navigation generation changed.
        app.show_index(0, Arrival::Direct);
        wait_for_image(&app, &a, 3).await;
        app.update_save_enabled();
        assert!(app.save_btn.get_visible());
        assert_eq!(app.save_btn.label().as_deref(), Some("Saving…"));
        assert_eq!(app.rotation_status_label.text(), "90° · Saving…");
        assert!(
            app.operations
                .borrow_mut()
                .finish_save(&save, &app.navigation.borrow())
                .is_none(),
            "exact generation is still required before reloading"
        );
        app.update_save_enabled();
        assert!(!app.save_btn.get_visible());
        assert!(!app.rotation_revealer.reveals_child());
        app.shutdown();
    });
    app.win.destroy();
}

#[test]
#[ignore = "requires an isolated Wayland session; run separately"]
fn deliberate_open_presents_once_before_delayed_results() {
    let app = edit_test_app();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("image.png");
    write_test_image(&path, 3);
    let alias_dir = tempfile::tempdir().unwrap();
    let alias = alias_dir.path().join("alias.jpg");
    std::os::unix::fs::symlink(&path, &alias).unwrap();
    app.open_path(&alias);
    assert!(app.win.get_visible());
    app.win.set_visible(false);
    glib::MainContext::default().block_on(async {
        wait_for_image(&app, &path, 3).await;
        assert!(!app.win.get_visible(), "decode must not present again");
        app.open_path(dir.path().join("missing.png").as_path());
        assert!(app.win.get_visible());
        app.win.set_visible(false);
        let started = std::time::Instant::now();
        while !matches!(*app.media.borrow(), MediaState::Error(_)) {
            assert!(started.elapsed() < Duration::from_secs(5));
            glib::timeout_future(Duration::from_millis(5)).await;
        }
        assert!(!app.win.get_visible(), "error must not present again");
        app.present_default();
        assert!(app.win.get_visible());
        app.shutdown();
    });
    app.win.destroy();
}

#[test]
#[ignore = "requires an isolated Wayland session; run separately"]
fn removal_during_background_refresh_retains_the_displayed_static_pixels() {
    let app = edit_test_app();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("image.png");
    write_test_image(&path, 3);
    app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
    app.monitor.borrow_mut().take().unwrap().cancel();
    app.show_index(0, Arrival::Direct);
    glib::MainContext::default().block_on(async {
        wait_for_image(&app, &path, 3).await;
        let set = app.navigation.borrow().set_id().unwrap();
        let file = gio::File::for_path(&path);
        app.on_fs_event(set, &file, None, gio::FileMonitorEvent::Changed);
        std::fs::remove_file(&path).unwrap();
        app.on_fs_event(set, &file, None, gio::FileMonitorEvent::Deleted);
        assert!(app.media.borrow().detached());
        assert!(matches!(&*app.media.borrow(), MediaState::Image { decoded, .. } if decoded.first_texture().width() == 3));
        app.open_path(dir.path());
        assert!(matches!(*app.media.borrow(), MediaState::Empty));
        app.shutdown();
    });
    app.win.destroy();
}

/// Holds the actual Trash completion so navigation and monitor events can win.
#[test]
#[ignore = "requires GTK; uses unmapped windows and a test pipeline"]
fn failed_video_trash_recovers_controls_without_touching_newer_media() {
    gtk::init().unwrap();
    let gtk_app = gtk::Application::builder()
        .application_id("io.github.TheRealShek.Kina.TrashFailureTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    gtk_app.register(gio::Cancellable::NONE).unwrap();
    for playing in [false, true] {
        for scenario in [
            "unchanged",
            "navigate",
            "return",
            "monitor",
            "reopen",
            "shutdown",
        ] {
            crate::player::tests::with_player(|player, _| {
                let app = App::new(&gtk_app, Config::default());
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("a.mp4");
                std::fs::write(&path, b"fixture").unwrap();
                if scenario != "monitor" {
                    std::fs::write(dir.path().join("b.mp4"), b"fixture").unwrap();
                }
                app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
                app.navigation.borrow_mut().select(0).unwrap();
                *app.player.borrow_mut() = Some(Rc::new(player));
                app.start_video(&path, None, None);
                if !playing {
                    app.with_video(Player::toggle_pause).unwrap().unwrap();
                }
                app.show_chrome();
                let gate = gio::Cancellable::new();
                fileops::TRASH_FAILURE_TEST.with(|state| *state.borrow_mut() = Some(gate.clone()));
                app.trash_current();
                assert!(
                    app.player
                        .borrow()
                        .as_ref()
                        .is_none_or(|player| !player.has_video())
                );
                assert!(app.transport_tick.borrow().is_none());
                match scenario {
                    "navigate" | "return" => {
                        let next = app.navigation.borrow_mut().select(1).unwrap();
                        app.start_video(&next.path, None, None);
                        if scenario == "return" {
                            app.navigation.borrow_mut().select(0).unwrap();
                            app.start_video(&path, None, None);
                        }
                    }
                    "monitor" => {
                        let set = app.navigation.borrow().set_id().unwrap();
                        app.on_fs_event(
                            set,
                            &gio::File::for_path(&path),
                            None,
                            gio::FileMonitorEvent::Deleted,
                        );
                    }
                    "reopen" => {
                        app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
                        app.navigation.borrow_mut().select(0).unwrap();
                        app.start_video(&path, None, None);
                    }
                    "shutdown" => app.shutdown(),
                    _ => {}
                }
                let generation = app.navigation.borrow().generation();
                gate.cancel();
                glib::MainContext::ref_thread_default().block_on(async {
                    glib::timeout_future(Duration::from_millis(2)).await;
                    let start = std::time::Instant::now();
                    while app.operations.borrow().is_trashing(&path) {
                        assert!(
                            start.elapsed() < Duration::from_secs(5),
                            "Trash did not settle"
                        );
                        glib::timeout_future(Duration::from_millis(2)).await;
                    }
                });
                fileops::TRASH_FAILURE_TEST.with(|state| state.borrow_mut().take());
                assert_eq!(app.navigation.borrow().generation(), generation);
                if scenario == "monitor" || scenario == "shutdown" {
                    assert!(
                        app.player
                            .borrow()
                            .as_ref()
                            .is_none_or(|player| !player.has_video())
                    );
                } else {
                    let expected_playing = scenario != "unchanged" || playing;
                    assert!(app.player.borrow().as_ref().unwrap().has_video());
                    assert_eq!(app.with_video(Player::is_playing), Some(expected_playing));
                    assert!(app.transport.get_visible());
                    assert!(app.transport_tick.borrow().is_some());
                    assert_eq!(
                        app.play_btn.icon_name().as_deref(),
                        Some(if expected_playing {
                            "kina-media-playback-pause-symbolic"
                        } else {
                            "kina-media-playback-start-symbolic"
                        })
                    );
                }
                assert!(path.exists(), "failure must leave source intact");
                app.shutdown();
            });
        }
    }
}

#[test]
#[ignore = "requires GTK, GStreamer codecs and KINA_TRANSITION_VIDEO; run separately under timeout"]
fn failed_video_trash_restores_real_pipeline_position_and_state() {
    use std::os::unix::fs::PermissionsExt;
    let app = edit_test_app();
    let fixture = PathBuf::from(
        std::env::var_os("KINA_TRANSITION_VIDEO").expect("provide a local test video"),
    );
    let dir = tempfile::tempdir_in(glib::user_cache_dir()).unwrap();
    let path = dir.path().join("video.webm");
    std::fs::copy(fixture, &path).unwrap();
    app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
    app.navigation.borrow_mut().select(0).unwrap();
    glib::MainContext::default().block_on(async {
        for playing in [false, true] {
            app.show_video(&path, None);
            let start = std::time::Instant::now();
            while app.with_video(Player::progress).flatten().is_none() {
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "video failed to preroll"
                );
                glib::timeout_future(Duration::from_millis(10)).await;
            }
            if !playing {
                app.with_video(Player::toggle_pause).unwrap().unwrap();
            }
            app.with_video(|player| player.seek_fraction(0.4));
            glib::timeout_future(Duration::from_millis(300)).await;
            let before = app.with_video(Player::progress).flatten().unwrap().0;
            assert!(before > 3.0, "fixture must be at least ten seconds long");
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
            app.show_chrome();
            app.trash_current();
            let start = std::time::Instant::now();
            while app.operations.borrow().is_trashing(&path) {
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "Trash did not settle"
                );
                glib::timeout_future(Duration::from_millis(10)).await;
            }
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
            assert!(path.exists(), "test must exercise failed Trash");
            assert!(app.toast_label.text().contains("trash"));
            glib::timeout_future(Duration::from_millis(300)).await;
            let after = app
                .with_video(Player::progress)
                .flatten()
                .expect("recovered progress")
                .0;
            assert!(
                (after - before).abs() < 1.0,
                "position changed from {before} to {after}"
            );
            assert_eq!(app.with_video(Player::is_playing), Some(playing));
            assert!(app.transport.get_visible());
            assert!(app.transport_tick.borrow().is_some());
            assert_eq!(
                app.play_btn.icon_name().as_deref(),
                Some(if playing {
                    "kina-media-playback-pause-symbolic"
                } else {
                    "kina-media-playback-start-symbolic"
                })
            );
            glib::timeout_future(Duration::from_millis(300)).await;
            let later = app.with_video(Player::progress).flatten().unwrap().0;
            if playing {
                assert!(later > after + 0.1, "playback did not resume");
            } else {
                assert!((later - after).abs() < 0.05, "paused playback advanced");
            }
        }
        app.shutdown();
    });
}

#[test]
#[ignore = "requires GTK; uses an unmapped window and a test pipeline"]
fn refused_seek_shows_feedback_and_reconciles_transport() {
    let app = edit_test_app();
    let weak = Rc::downgrade(&app);
    crate::player::tests::with_player_events(
        move |event| weak.upgrade().unwrap().on_player_event(event),
        |player, pipeline| {
            let player = Rc::new(player);
            *app.player.borrow_mut() = Some(player.clone());
            app.start_video(Path::new("/tmp/refused-seek.mp4"), None, None);
            pipeline.refuse_seeks(true);
            app.execute_command(Command::Seek(action::Step::Forward));
            assert!(app.toast_label.text().contains("Could not seek"));
            assert_eq!(app.time_label.text(), "0:03 / 1:00");
            assert!((app.seek_bar.value() - 0.05).abs() < f64::EPSILON);
            // GtkRange's default handler moves the thumb after change-value.
            // The next transport update must restore the actual position.
            app.seek_bar
                .emit_by_name::<bool>("change-value", &[&gtk::ScrollType::Jump, &0.7_f64]);
            app.update_transport();
            assert!((app.seek_bar.value() - 0.05).abs() < f64::EPSILON);
            assert_eq!(app.time_label.text(), "0:03 / 1:00");
            app.shutdown();
        },
    );
}

#[derive(Default)]
struct SvgTest {
    requests: Vec<(u32, u32)>,
    gate: gio::Cancellable,
}

thread_local! {
    static SVG_TEST: RefCell<Option<SvgTest>> = const { RefCell::new(None) };
}

pub(super) fn svg_test_gate(width: u32, height: u32) -> Option<gio::Cancellable> {
    SVG_TEST.with(|state| {
        let mut state = state.borrow_mut();
        let test = state.as_mut()?;
        test.requests.push((width, height));
        Some(test.gate.clone())
    })
}

#[test]
#[ignore = "requires a Wayland session; creates no mapped window"]
fn svg_zoom_requests_are_bounded_and_superseded_results_never_display() {
    let app = edit_test_app();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.svg");
    std::fs::write(&path, r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="16"><rect width="32" height="16" fill="red"/></svg>"#).unwrap();
    write_test_image(&dir.path().join("b.png"), 7);
    let context = glib::MainContext::default();
    let cancel = gio::Cancellable::new();
    app.view.allocate(16, 8, -1, None);
    let (decoded, mime) = context
        .block_on(loader::decode(
            &path,
            &cancel,
            |nominal| svg_render_size(nominal, app.view.initial_image_zoom(nominal)),
            || None,
        ))
        .unwrap()
        .unwrap();
    assert!(matches!(
        &*decoded,
        Decoded::Svg {
            nominal: (32.0, 16.0),
            ..
        }
    ));
    app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
    let destination = app.navigation.borrow_mut().select(0).unwrap();
    app.apply_decoded(path.clone(), decoded.clone(), mime, destination.generation);
    let settle = || {
        context.block_on(glib::timeout_future(
            SVG_DEBOUNCE + Duration::from_millis(50),
        ))
    };
    let gate = gio::Cancellable::new();
    SVG_TEST.with(|state| {
        *state.borrow_mut() = Some(SvgTest {
            requests: Vec::new(),
            gate: gate.clone(),
        })
    });
    settle();
    assert_eq!(app.view.texture_size(), Some((16, 8)));
    assert!(SVG_TEST.with(|state| state.borrow().as_ref().unwrap().requests.is_empty()));
    app.view.zoom_fit();
    app.view.allocate(8, 4, -1, None);
    settle();
    assert_eq!(
        SVG_TEST.with(|state| state.borrow().as_ref().unwrap().requests.clone()),
        [(8, 4)],
        "debounce uses the latest allocated fit size"
    );
    SVG_TEST.with(|state| state.borrow_mut().take());
    gate.cancel();
    settle();
    app.view.allocate(640, 480, -1, None);
    let gate = gio::Cancellable::new();
    SVG_TEST.with(|state| {
        *state.borrow_mut() = Some(SvgTest {
            requests: Vec::new(),
            gate: gate.clone(),
        })
    });
    for zoom in 2..=8 {
        app.view.zoom_to(f64::from(zoom), None);
        settle();
    }
    assert_eq!(
        SVG_TEST.with(|state| state.borrow().as_ref().unwrap().requests.clone()),
        [(64, 32)]
    );
    assert_eq!(app.view.texture_size(), Some((8, 4)));
    SVG_TEST.with(|state| state.borrow_mut().take());
    gate.cancel();
    context.block_on(async {
        let start = std::time::Instant::now();
        while !app.svg_renders.borrow().is_idle() {
            assert!(start.elapsed() < Duration::from_secs(5));
            glib::timeout_future(Duration::from_millis(10)).await;
        }
    });
    assert_eq!(app.view.texture_size(), Some((256, 128)));

    // A newer zoom invalidates the active result before its debounce fires.
    let gate = gio::Cancellable::new();
    SVG_TEST.with(|state| {
        *state.borrow_mut() = Some(SvgTest {
            requests: Vec::new(),
            gate: gate.clone(),
        })
    });
    app.view.zoom_to(3.0, None);
    settle();
    app.view.zoom_to(4.0, None);
    gate.cancel();
    context.block_on(glib::timeout_future(Duration::from_millis(50)));
    assert_eq!(app.view.texture_size(), Some((256, 128)));
    SVG_TEST.with(|state| state.borrow_mut().take());
    settle();
    assert_eq!(app.view.texture_size(), Some((128, 64)));

    // Navigation cancels pending work but retains the one active slot.
    let gate = gio::Cancellable::new();
    SVG_TEST.with(|state| {
        *state.borrow_mut() = Some(SvgTest {
            requests: Vec::new(),
            gate: gate.clone(),
        })
    });
    app.view.zoom_to(5.0, None);
    settle();
    app.view.zoom_to(6.0, None);
    settle();
    app.show_index(1, Arrival::Direct);
    gate.cancel();
    SVG_TEST.with(|state| state.borrow_mut().take());
    settle();
    assert!(app.svg_renders.borrow().is_idle());
    assert_eq!(app.view.texture_size(), Some((7, 1)));
    assert_eq!(
        Rc::strong_count(&decoded),
        1,
        "obsolete requests released the SVG"
    );
    // Shutdown also rejects an active completion and drops its pending zoom.
    let generation = app.navigation.borrow().generation();
    app.apply_decoded(path, decoded.clone(), "image/svg+xml".into(), generation);
    let gate = gio::Cancellable::new();
    SVG_TEST.with(|state| {
        *state.borrow_mut() = Some(SvgTest {
            requests: Vec::new(),
            gate: gate.clone(),
        })
    });
    app.view.zoom_to(2.0, None);
    settle();
    app.view.zoom_to(3.0, None);
    settle();
    app.shutdown();
    assert!(!app.svg_renders.borrow().is_idle());
    SVG_TEST.with(|state| state.borrow_mut().take());
    gate.cancel();
    settle();
    assert!(app.svg_renders.borrow().is_idle());
    assert_eq!(Rc::strong_count(&decoded), 1);
    assert_eq!(app.view.texture_size(), None);
}

#[test]
#[ignore = "requires Wayland and ImageMagick; creates no mapped window"]
fn high_precision_navigation_evicts_neighbors_and_settles_pss() {
    let app = edit_test_app_with_budget(100);
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("0.tiff");
    assert!(
        std::process::Command::new("magick")
            .args([
                "-size",
                "4000x3000",
                "gradient:red-blue",
                "-alpha",
                "set",
                "-depth",
                "16"
            ])
            .arg(&first)
            .status()
            .unwrap()
            .success()
    );
    for i in 1..4 {
        std::fs::copy(&first, dir.path().join(format!("{i}.tiff"))).unwrap();
    }
    app.install_folder(Folder::scan(dir.path(), app.cfg.sort).unwrap());
    let context = glib::MainContext::default();
    let mut samples = Vec::new();
    for cycle in 0..3 {
        for i in 0..4 {
            app.show_index(i, Arrival::Direct);
            context.block_on(async {
                let start = std::time::Instant::now();
                while !matches!(*app.media.borrow(), MediaState::Image { .. }) {
                    assert!(start.elapsed() < Duration::from_secs(10));
                    glib::timeout_future(Duration::from_millis(20)).await;
                }
                glib::timeout_future(Duration::from_millis(500)).await;
            });
            let media = app.media.borrow();
            let MediaState::Image { decoded, .. } = &*media else {
                unreachable!()
            };
            let Decoded::Static { bytes, texture } = &**decoded else {
                unreachable!()
            };
            assert!(
                *bytes >= 4000 * 3000 * 8,
                "fixture must decode at high precision: {:?}, {bytes}",
                texture.format()
            );
            // Fault in the zero-copy source mapping without mapping a window.
            // An untouched mmap contributes no resident pages to PSS.
            let mut pixels = vec![0; 4000 * 3000 * 4];
            texture.download(&mut pixels, 4000 * 4);
            std::hint::black_box(&pixels);
            drop(pixels);
            let neighbors = (0..4)
                .filter(|n| *n != i && app.cache.contains(&dir.path().join(format!("{n}.tiff"))))
                .count();
            assert!(neighbors <= 1, "100 MiB can hold only one 96 MB neighbor");
        }
        let sample = process_tree_pss(std::process::id());
        eprintln!(
            "high-precision navigation cycle {cycle}: PSS {} KiB across {} processes",
            sample.0, sample.1
        );
        samples.push(sample.0);
    }
    app.clear_media();
    app.shutdown();
    context.block_on(glib::timeout_future(Duration::from_secs(1)));
    let after = process_tree_pss(std::process::id());
    eprintln!(
        "after cleanup: PSS {} KiB across {} processes; settled samples {samples:?}",
        after.0, after.1
    );
    assert!(
        after.0 < *samples.last().unwrap(),
        "cleanup releases decoded buffers"
    );
    assert!((0..4).all(|i| !app.cache.contains(&dir.path().join(format!("{i}.tiff")))));
}

fn edit_test_app_with_budget(budget: u32) -> Rc<App> {
    gtk::init().unwrap();
    let gtk_app = gtk::Application::builder()
        .application_id("io.github.TheRealShek.Kina.MemoryTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    gtk_app.register(gio::Cancellable::NONE).unwrap();
    App::new(
        &gtk_app,
        Config {
            cache_budget_mb: budget,
            ..Config::default()
        },
    )
}

fn process_tree_pss(pid: u32) -> (u64, usize) {
    let status = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap_or_default();
    let pss = status
        .lines()
        .find_map(|line| {
            line.strip_prefix("Pss:")?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
        })
        .unwrap_or(0);
    let mut children = BTreeSet::new();
    if let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) {
        for task in tasks.flatten() {
            let list = std::fs::read_to_string(task.path().join("children")).unwrap_or_default();
            children.extend(
                list.split_whitespace()
                    .filter_map(|child| child.parse::<u32>().ok()),
            );
        }
    }
    children
        .into_iter()
        .map(process_tree_pss)
        .fold((pss, usize::from(pss > 0)), |total, child| {
            (total.0 + child.0, total.1 + child.1)
        })
}

/// Unmapped widgets exercise focus ownership and allocation without taking
/// desktop focus. Real key routing and spoken feedback are separate checks.
fn find_action_widget(root: &impl IsA<gtk::Widget>, action_name: &str) -> Option<gtk::Widget> {
    let mut child = root.as_ref().first_child();
    while let Some(widget) = child {
        if let Ok(actionable) = widget.clone().dynamic_cast::<gtk::Actionable>()
            && actionable.action_name().as_deref() == Some(action_name)
        {
            return Some(widget);
        }
        if let Some(found) = find_action_widget(&widget, action_name) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
}

#[test]
#[ignore = "requires a desktop session; run separately from other GTK tests"]
fn accessible_controls_follow_focus_modes_and_configured_help() {
    gtk::init().unwrap();
    let gtk_app = gtk::Application::builder()
        .application_id("io.github.TheRealShek.Kina.AccessibilityTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    gtk_app.register(gio::Cancellable::NONE).unwrap();
    let mut cfg = Config::default();
    cfg.binds
        .insert("<Control><Alt><Shift>F12".into(), "help".into());
    cfg.binds.insert("question".into(), "none".into());
    cfg.binds
        .insert("<Control><Alt><Shift>F11".into(), "seek-forward".into());
    let app = App::new(&gtk_app, cfg);
    app.hide_status();
    app.view.show_texture(test_image(3).first_texture(), None);
    *app.media.borrow_mut() = MediaState::Image {
        path: PathBuf::from("test.png"),
        decoded: test_image(3),
        mime: "image/png".into(),
        detached: false,
    };
    app.update_control_mode();
    assert!(app.view.grab_focus());
    app.hide_chrome();
    assert!(!app.chrome_visible());
    assert!(app.markup_btn.grab_focus());
    assert!(
        app.chrome_visible(),
        "focus reveals faded controls synchronously"
    );
    app.hide_chrome();
    assert!(app.chrome_visible(), "focused controls must not fade");

    app.dispatch_action(Action::Markup);
    assert!(app.view.is_marking_up());
    assert!(
        app.focus_is_inside(&app.view),
        "entering markup retires its entry button"
    );
    // Stage an enabled actionable, then let the real mode policy disable it.
    // GTK clears focus during set_enabled(false), so recovery must happen first.
    app.markup_copy_action.set_enabled(true);
    let copy = app
        .markup_controls
        .last_child()
        .unwrap()
        .last_child()
        .unwrap();
    assert!(copy.grab_focus());
    app.update_control_mode();
    assert!(
        app.focus_is_inside(&app.view),
        "Copy becoming unavailable returns focus"
    );
    app.undo_action.set_enabled(true);
    let undo = find_action_widget(&app.markup_controls, &Action::Undo.detailed_name())
        .expect("Quick Markup toolbar contains an Undo button");
    assert!(undo.grab_focus());
    app.update_undo_enabled();
    assert!(
        app.focus_is_inside(&app.view),
        "Undo becoming unavailable returns focus"
    );
    assert!(app.markup_box_btn.grab_focus());
    app.dispatch_action(Action::Escape);
    assert!(!app.view.is_marking_up());
    assert!(
        app.focus_is_inside(&app.view),
        "leaving markup retires its toolbar"
    );

    // Video -> image and error/loading transitions must not retain focus in
    // the old transport. No pipeline is needed to test UI ownership.
    *app.media.borrow_mut() = MediaState::Video(PathBuf::from("test.webm"));
    app.update_control_mode();
    assert!(app.seek_bar.grab_focus());
    assert!(app.help.get().is_none());
    app.dispatch_action(Action::Help);
    let help_scroll = app.help_scroll();
    let help_label = help_scroll
        .child()
        .unwrap()
        .first_child()
        .unwrap()
        .downcast::<gtk::Label>()
        .unwrap();
    assert!(app.focus_is_inside(help_scroll));
    app.dispatch_action(Action::Escape);
    assert!(
        app.focus_is_inside(&app.view),
        "an unmapped previous control is unavailable"
    );
    assert!(!help_scroll.get_visible());
    assert!(app.seek_bar.grab_focus());
    *app.media.borrow_mut() = MediaState::Loading {
        path: PathBuf::from("test.png"),
        snapshot: None,
    };
    app.update_control_mode();
    assert!(app.focus_is_inside(&app.view));
    assert!(!app.transport.is_visible());
    app.show_status("Could not open the image");
    let open = app.status_area.last_child().unwrap().first_child().unwrap();
    assert!(open.grab_focus());
    app.hide_status();
    assert!(app.focus_is_inside(&app.view));

    let help_accels = gtk_app.accels_for_action(&Action::Help.detailed_name());
    assert_eq!(help_accels.len(), 1);
    let (key, mods) = gtk::accelerator_parse(&help_accels[0]).unwrap();
    let configured_label = gtk::accelerator_get_label(key, mods);
    assert!(help_label.text().contains(configured_label.as_str()));
    let seek_accels = gtk_app.accels_for_action(&Action::SeekForward.detailed_name());
    assert_eq!(seek_accels.len(), 3, "custom keys extend existing bindings");

    app.dispatch_action(Action::Help);
    let overlay = app.win.child().unwrap();
    overlay.allocate(320, 240, -1, None);
    assert!(help_scroll.width() <= 296);
    assert!(help_scroll.height() <= 216);
    let adjustment = help_scroll.vadjustment();
    assert!(
        adjustment.upper() > adjustment.page_size(),
        "short windows must scroll"
    );
    adjustment.set_value(adjustment.upper());
    assert!(adjustment.value() > 0.0);
    for key in [
        gdk::Key::Up,
        gdk::Key::Down,
        gdk::Key::Page_Up,
        gdk::Key::Page_Down,
        gdk::Key::Home,
        gdk::Key::End,
    ] {
        assert_eq!(
            app.handle_help_key(key, gdk::ModifierType::empty()),
            glib::Propagation::Stop
        );
    }
    assert_eq!(
        app.handle_help_key(gdk::Key::F12, gdk::ModifierType::CONTROL_MASK),
        glib::Propagation::Proceed
    );
    let attributes = gtk::pango::AttrList::new();
    attributes.insert(gtk::pango::AttrFloat::new_scale(2.0));
    help_label.set_attributes(Some(&attributes));
    overlay.allocate(280, 180, -1, None);
    assert!(help_scroll.width() <= 256);
    assert!(help_scroll.height() <= 156);
    assert!(adjustment.upper() > adjustment.page_size());
    app.set_help_visible(false);
    assert!(app.focus_is_inside(&app.view));
    assert!(gtk::test_accessible_has_property(
        &app.seek_bar,
        gtk::AccessibleProperty::Label
    ));
    assert!(gtk::test_accessible_has_property(
        &app.seek_bar,
        gtk::AccessibleProperty::ValueText
    ));
    let assert_value_text = |expected: &str| {
        use glib::translate::{IntoGlib, ToGlibPtr, from_glib_full};
        let expected = std::ffi::CString::new(expected).unwrap();
        // SAFETY: the live accessible and NUL-terminated expected string
        // match the ValueText vararg type. GTK returns an owned diagnostic.
        let error: Option<glib::GString> = unsafe {
            from_glib_full(gtk::ffi::gtk_test_accessible_check_property(
                app.seek_bar
                    .upcast_ref::<gtk::Accessible>()
                    .to_glib_none()
                    .0,
                gtk::AccessibleProperty::ValueText.into_glib(),
                expected.as_ptr(),
            ))
        };
        assert!(error.is_none(), "{error:?}");
    };
    let updates = Rc::new(Cell::new(0));
    let observed = updates.clone();
    app.time_label
        .connect_label_notify(move |_| observed.set(observed.get() + 1));
    for position in [5.0, 5.1, 5.49, 5.5] {
        app.update_time_label(position, 125.0);
    }
    assert_eq!(updates.get(), 2);
    assert_eq!(app.time_label.text(), "0:06 / 2:05");

    app.seek_bar.set_value(0.5);
    app.update_seek_value_text(125.0);
    assert_value_text("1:03 of 2:05");
    app.seek_bar.set_value(1.0);
    app.update_seek_value_text(3725.0);
    assert_value_text("1:02:05 of 1:02:05");
    for duration in [0.0, f64::NAN, f64::INFINITY] {
        app.update_seek_value_text(duration);
        assert_value_text("Duration unknown");
    }
    app.shutdown();
    app.win.destroy();
}
