//! Constructs the application widgets, static menus, styling, and initial signal wiring.

use super::*;

impl App {
    /// Assemble the single Workspace and wire widget adapters to typed actions.
    pub(crate) fn new(gtk_app: &gtk::Application, config: Config) -> Rc<App> {
        let win = gtk::ApplicationWindow::builder()
            .application(gtk_app)
            .title("Kina")
            .decorated(false)
            .build();

        apply_css(&config.background);
        register_icons(&WidgetExt::display(&win));

        let view = ImageView::default();
        view.set_focusable(true);
        view.set_accessible_role(gtk::AccessibleRole::Group);
        view.update_property(&[gtk::accessible::Property::Label("Media viewer")]);
        view.set_default_fit_actual(config.fit == FitMode::Actual);

        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&view));

        let (status_area, status, status_hint) = build_status_area();
        overlay.add_overlay(&status_area);

        // Navigation arrows (FR-3.1).
        let prev_btn = osd_button(
            "kina-go-previous-symbolic",
            &Action::Previous.detailed_name(),
            "Previous image",
        );
        prev_btn.set_halign(gtk::Align::Start);
        prev_btn.set_valign(gtk::Align::Center);
        overlay.add_overlay(&prev_btn);
        let next_btn = osd_button(
            "kina-go-next-symbolic",
            &Action::Next.detailed_name(),
            "Next image",
        );
        next_btn.set_halign(gtk::Align::End);
        next_btn.set_valign(gtk::Align::Center);
        overlay.add_overlay(&next_btn);

        let (info_bar, info_separator, name_label, pos_label, metadata_box) = build_info_bar();
        overlay.add_overlay(&info_bar);

        // Less frequent commands remain discoverable without making the
        // primary strip permanent or wide (FR-6.5, NFR-5.2).
        let overflow_menu = gio::Menu::new();
        let markup_context_menu = gio::Menu::new();
        let audio_menu = gio::Menu::new();
        let audio_context_menu = gio::Menu::new();
        let subtitle_context_menu = gio::Menu::new();
        let (more_menu, context_model) = viewer_menu_models(
            &overflow_menu,
            &markup_context_menu,
            &audio_context_menu,
            &subtitle_context_menu,
        );
        let more_btn = gtk::MenuButton::builder()
            .icon_name("kina-view-more-symbolic")
            .menu_model(&more_menu)
            .tooltip_text("More controls")
            .build();
        more_btn.add_css_class("flat");
        let window_controls = build_window_controls(&more_btn);
        overlay.add_overlay(&window_controls);

        // Bottom contextual rail (FR-6.2).
        let control_bar = gtk::Box::new(gtk::Orientation::Vertical, 6);
        control_bar.set_halign(gtk::Align::Center);
        control_bar.set_valign(gtk::Align::End);
        control_bar.set_margin_bottom(12);
        control_bar.set_margin_start(12);
        control_bar.set_margin_end(12);

        let markup_hint = gtk::Label::new(Some("Copies to clipboard · Original unchanged"));
        markup_hint.set_accessible_role(gtk::AccessibleRole::Status);
        markup_hint.add_css_class("osd-surface");
        markup_hint.add_css_class("markup-hint");
        markup_hint.set_halign(gtk::Align::Center);
        let markup_hint_revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .transition_duration(260)
            .reveal_child(false)
            .halign(gtk::Align::Center)
            .child(&markup_hint)
            .build();
        control_bar.append(&markup_hint_revealer);

        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        bar.add_css_class("osd-surface");
        bar.add_css_class("osd-bar");
        bar.set_halign(gtk::Align::Center);
        control_bar.append(&bar);

        let controls_stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(280)
            .hhomogeneous(false)
            .vhomogeneous(false)
            .interpolate_size(true)
            .build();
        bar.append(&controls_stack);

        let normal_controls = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        controls_stack.add_named(&normal_controls, Some("normal"));

        // Video transport: seek bar + position, hidden for images
        // (FR-10.5). The position tick runs only while this is visible.
        let seek_bar = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.01);
        seek_bar.set_size_request(SEEK_BAR_MAX_WIDTH, -1);
        seek_bar.set_draw_value(false);
        // `with_range` derives round-digits from the step increment, which
        // would quantise the thumb to 1 % of the duration — 36 s of a
        // one-hour video. Scrubbing has to be continuous.
        seek_bar.set_round_digits(-1);
        seek_bar.update_property(&[
            gtk::accessible::Property::Label("Playback position"),
            gtk::accessible::Property::ValueText("Duration unknown"),
        ]);
        let time_label = gtk::Label::new(None);
        time_label.add_css_class("dim");
        // Reserve "0:00 / 0:00" so the bar does not twitch every time a
        // digit rolls over; longer runtimes grow it once and settle.
        time_label.set_width_chars(11);
        let seek_group = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        seek_group.append(&seek_bar);
        seek_group.append(&time_label);

        let play_btn = bar_button(
            "kina-media-playback-pause-symbolic",
            &Action::PlayPause.detailed_name(),
            "Play / pause",
        );
        let mute_btn = bar_button(
            "kina-audio-volume-high-symbolic",
            &Action::Mute.detailed_name(),
            "Mute",
        );
        let (volume_btn, volume_scale, volume_value_label) = build_volume_button();
        let speed_menu = playback_speed_menu();
        let speed_label = gtk::Label::new(Some("1×"));
        let speed_btn = gtk::MenuButton::builder()
            .child(&speed_label)
            .menu_model(&speed_menu)
            .tooltip_text("Playback speed")
            .build();
        speed_btn.set_always_show_arrow(true);
        speed_btn.add_css_class("flat");
        speed_btn.add_css_class("text-control");

        let subtitle_menu = gio::Menu::new();
        let tracks_menu = gio::Menu::new();
        let tracks_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let tracks_icon = gtk::Image::from_icon_name("kina-media-view-subtitles-symbolic");
        let tracks_label = gtk::Label::new(Some("Tracks"));
        tracks_box.append(&tracks_icon);
        tracks_box.append(&tracks_label);
        let tracks_btn = gtk::MenuButton::builder()
            .child(&tracks_box)
            .menu_model(&tracks_menu)
            .tooltip_text("Subtitles and audio tracks")
            .build();
        tracks_btn.set_always_show_arrow(true);
        tracks_btn.add_css_class("flat");
        tracks_btn.add_css_class("text-control");

        let transport = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let video_top_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        video_top_row.set_halign(gtk::Align::Center);
        video_top_row.set_visible(false);
        let video_main_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        video_main_row.set_halign(gtk::Align::Center);
        video_main_row.append(&play_btn);
        video_main_row.append(&seek_group);
        video_main_row.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        video_main_row.append(&speed_btn);
        video_main_row.append(&mute_btn);
        video_main_row.append(&volume_btn);
        video_main_row.append(&tracks_btn);
        transport.append(&video_top_row);
        transport.append(&video_main_row);
        transport.set_visible(false);
        normal_controls.append(&transport);

        let photo = build_photo_controls();
        normal_controls.append(&photo.container);

        let (markup_controls, markup_controls_separator, markup_box_btn, markup_arrow_btn) =
            build_markup_controls();
        controls_stack.add_named(&markup_controls, Some("markup"));

        control_bar.set_visible(false);
        overlay.add_overlay(&control_bar);

        // Zoom / edge-cue indicator (FR-4.4, FR-3.3).
        let indicator = gtk::Label::new(None);
        indicator.add_css_class("indicator");
        indicator.add_css_class("invisible");
        indicator.set_halign(gtk::Align::Center);
        indicator.set_valign(gtk::Align::Start);
        indicator.set_can_target(false);
        overlay.add_overlay(&indicator);

        let (toast_revealer, toast_label, toast_undo) = build_toast();
        overlay.add_overlay(&toast_revealer);

        win.set_child(Some(&overlay));

        for widget in [
            prev_btn.upcast_ref::<gtk::Widget>(),
            next_btn.upcast_ref(),
            info_bar.upcast_ref(),
            window_controls.upcast_ref(),
            control_bar.upcast_ref(),
        ] {
            widget.add_css_class("chrome");
            widget.add_css_class("invisible");
            widget.set_can_target(false);
        }

        let subtitle_action = gio::SimpleAction::new_stateful(
            Action::SubtitleSelect.name(),
            Some(glib::VariantTy::STRING),
            &"auto".to_variant(),
        );
        let audio_action = gio::SimpleAction::new_stateful(
            Action::AudioSelect.name(),
            Some(glib::VariantTy::STRING),
            &"auto".to_variant(),
        );
        let speed_action = gio::SimpleAction::new_stateful(
            Action::SpeedSet.name(),
            Some(glib::VariantTy::DOUBLE),
            &1.0_f64.to_variant(),
        );
        let app = Rc::new(App {
            win: win.clone(),
            view: view.clone(),
            navigation: RefCell::new(Navigation::default()),
            monitor: RefCell::new(None),
            fs_queries: RefCell::new(FsQueryVersions::default()),
            handoff: RefCell::new(None),
            fs_refresh_timer: TimerSlot::default(),
            open_scans: RefCell::new(open::ScanQueue::default()),
            sidecar_scans: RefCell::new(open::ScanQueue::default()),
            subtitle_attachments: RefCell::new(open::ScanQueue::default()),
            media: RefCell::new(MediaState::Empty),
            animation: RefCell::new(None),
            animation_btn: photo.animation_btn,
            cache: loader::Cache::new(16, cache_budget_bytes(config.cache_budget_mb)),
            decodes: RefCell::new(loader::Scheduler::default()),
            opening: RefCell::new(None),
            editable_mimes: RefCell::new(None),
            player: RefCell::new(None),
            operations: RefCell::new(OperationCoordinator::default()),
            presented: Cell::new(false),
            status_area,
            status,
            status_hint,
            info_bar: info_bar.clone(),
            info_separator,
            name_label,
            pos_label,
            metadata_box,
            metadata_position_value: RefCell::new(None),
            metadata_request_id: Cell::new(0),
            metadata_cancellable: RefCell::new(None),
            prev_btn: prev_btn.clone(),
            next_btn: next_btn.clone(),
            controls_stack,
            normal_controls,
            photo_controls: photo.container,
            animation_separator: photo.animation_separator,
            zoom_label: photo.zoom_label,
            rotate_ccw_btn: photo.rotate_ccw_btn,
            rotation_revealer: photo.rotation_revealer,
            rotation_controls: photo.rotation_controls,
            rotation_controls_separator: photo.rotation_controls_separator,
            rotation_status_label: photo.rotation_status_label,
            reset_rotation_btn: photo.reset_rotation_btn.clone(),
            markup_separator: photo.markup_separator,
            markup_btn: photo.markup_btn,
            markup_hint_revealer,
            markup_hint,
            markup_controls,
            markup_controls_separator,
            markup_box_btn,
            markup_arrow_btn,
            transport,
            video_top_row,
            video_main_row,
            seek_group,
            play_btn,
            mute_btn,
            volume_scale: volume_scale.clone(),
            volume_value_label,
            updating_volume_scale: Cell::new(false),
            speed_btn: speed_btn.clone(),
            speed_label,
            speed_menu,
            displayed_rate: Cell::new(1.0),
            speed_action,
            tracks_btn: tracks_btn.clone(),
            tracks_menu,
            overflow_menu,
            narrow_image: Cell::new(false),
            narrow_video_seek_wrapped: Cell::new(false),
            narrow_video_speed_overflow: Cell::new(false),
            narrow_video_tracks_overflow: Cell::new(false),
            markup_context_menu,
            audio_menu,
            audio_context_menu,
            audio_action,
            subtitle_menu,
            subtitle_context_menu,
            subtitle_action,
            save_btn: photo.save_btn,
            fitted_for: Cell::new(None),
            control_bar: control_bar.clone(),
            seek_bar,
            time_label,
            clock_seconds: Cell::new(None),
            seek_seconds: Cell::new(None),
            transport_tick: RefCell::new(None),
            scrubbing: Cell::new(false),
            pointer_on_chrome: Cell::new(false),
            pointer_on_status: Cell::new(false),
            open_menus: Cell::new(0),
            pointer: Cell::new((0.0, 0.0)),
            inhibit_cookie: Cell::new(None),
            wayland_idle: RefCell::new(None),
            idle_probe_running: Cell::new(false),
            shutting_down: Cell::new(false),
            sized_from_media: Cell::new(false),
            pending_media_size: Cell::new(None),
            indicator,
            toast_revealer,
            toast_label,
            toast_undo,
            toast_undo_id: Cell::new(None),
            overlay,
            help: OnceCell::new(),
            help_previous_focus: RefCell::new(None),
            forwarded_key_targets: RefCell::new(BTreeMap::new()),
            chrome: vec![
                prev_btn.upcast(),
                next_btn.upcast(),
                info_bar.clone().upcast(),
                window_controls.upcast(),
                control_bar.upcast(),
            ],
            chrome_timer: TimerSlot::default(),
            indicator_timer: TimerSlot::default(),
            toast_timer: TimerSlot::default(),
            undo_timer: TimerSlot::default(),
            loading_timer: TimerSlot::default(),
            svg_timer: TimerSlot::default(),
            svg_renders: RefCell::new(ScanQueue::default()),
            markup_action: gio::SimpleAction::new(Action::Markup.name(), None),
            markup_box_action: gio::SimpleAction::new(Action::MarkupBox.name(), None),
            markup_arrow_action: gio::SimpleAction::new(Action::MarkupArrow.name(), None),
            markup_copy_action: gio::SimpleAction::new(Action::MarkupCopy.name(), None),
            markup_clear_action: gio::SimpleAction::new(Action::MarkupClear.name(), None),
            save_action: gio::SimpleAction::new(Action::Save.name(), None),
            undo_action: gio::SimpleAction::new(Action::Undo.name(), None),
            cfg: config,
        });

        app.setup_actions(gtk_app);
        app.setup_controllers();
        app.connect_window_signals(
            &info_bar,
            &photo.zoom_btn,
            &photo.reset_rotation_btn,
            &more_btn,
            &tracks_btn,
            &speed_btn,
            &volume_btn,
            &volume_scale,
            context_model,
        );

        app
    }

    #[allow(clippy::too_many_arguments)]
    fn connect_window_signals(
        self: &Rc<Self>,
        info_bar: &gtk::MenuButton,
        zoom_btn: &gtk::MenuButton,
        reset_rotation_btn: &gtk::Button,
        more_btn: &gtk::MenuButton,
        tracks_btn: &gtk::MenuButton,
        speed_btn: &gtk::MenuButton,
        volume_btn: &gtk::MenuButton,
        volume_scale: &gtk::Scale,
        context_model: gio::Menu,
    ) {
        let app = self;
        // Every close route eventually emits close-request, including the
        // window manager and the typed close/escape actions. Tear playback
        // down while GTK's main loop and GStreamer libraries are still fully
        // alive; waiting for `Player::drop` can race process-wide destructors.
        app.win.connect_close_request(clone!(
            #[strong(rename_to = app)]
            app,
            move |_| {
                app.shutdown();
                glib::Propagation::Proceed
            }
        ));

        app.win.connect_suspended_notify(clone!(
            #[weak]
            app,
            move |win| {
                if let Some(playback) = app.animation.borrow().as_ref() {
                    playback.suspend(win.is_suspended());
                }
            }
        ));
        info_bar.connect_active_notify(clone!(
            #[strong(rename_to = app)]
            app,
            move |button| {
                let active = button.is_active();
                if active {
                    app.refresh_metadata_popover();
                } else {
                    app.cancel_metadata_query(false);
                }
                app.on_menu_active(active);
            }
        ));
        for button in [more_btn, zoom_btn, tracks_btn, speed_btn, volume_btn] {
            button.connect_active_notify(clone!(
                #[strong(rename_to = app)]
                app,
                move |button| {
                    app.on_menu_active(button.is_active());
                }
            ));
        }
        reset_rotation_btn.connect_clicked(clone!(
            #[strong(rename_to = app)]
            app,
            move |_| {
                app.execute_command(Command::ResetRotation);
            }
        ));
        volume_scale.connect_value_changed(clone!(
            #[strong(rename_to = app)]
            app,
            move |scale| {
                if app.updating_volume_scale.get() {
                    return;
                }
                let percent = scale.value().round();
                app.volume_value_label.set_text(&format!("{percent:.0}%"));
                app.execute_command(Command::SetVolume(percent / 100.0));
            }
        ));
        app.win.connect_default_width_notify(clone!(
            #[weak]
            app,
            move |_| {
                app.fitted_for.set(None);
                app.fit_seek_bar();
            }
        ));
        let context_menu = OnceCell::new();
        let context_click = gtk::GestureClick::new();
        context_click.set_button(gdk::BUTTON_SECONDARY);
        context_click.connect_pressed(clone!(
            #[strong(rename_to = app)]
            app,
            move |gesture, _, x, y| {
                let showing_media = matches!(
                    *app.media.borrow(),
                    MediaState::Image { .. } | MediaState::Video(_)
                );
                if !showing_media || app.view.is_marking_up() {
                    return;
                }
                gesture.set_state(gtk::EventSequenceState::Claimed);
                let context_menu = context_menu.get_or_init(|| {
                    let context_menu = gtk::PopoverMenu::from_model(Some(&context_model));
                    context_menu.set_parent(&app.view);
                    context_menu.connect_visible_notify(clone!(
                        #[weak]
                        app,
                        move |menu| {
                            app.on_menu_active(menu.is_visible());
                        }
                    ));

                    context_menu
                });
                context_menu.set_pointing_to(Some(&gdk::Rectangle::new(
                    window_dimension(x, 0),
                    window_dimension(y, 0),
                    1,
                    1,
                )));
                context_menu.popup();
            }
        ));
        app.view.add_controller(context_click);

        app.win.connect_realize(clone!(
            #[weak]
            app,
            move |win| {
                let Some(toplevel) = win.surface().and_downcast::<gdk::Toplevel>() else {
                    return;
                };
                // GtkWindow installs its handler during realize. Run after it
                // so the one-time media request is not overwritten by GTK.
                toplevel.connect_compute_size(clone!(
                    #[weak]
                    app,
                    move |toplevel, size| app.compute_initial_size(toplevel, size)
                ));
            }
        ));

        // A command-line video can start before GTK maps its window. Retry
        // with the native surface once the compositor can see it.
        app.win.connect_map(clone!(
            #[weak]
            app,
            move |_| {
                if app
                    .player
                    .borrow()
                    .as_ref()
                    .is_some_and(|player| player.is_playing())
                {
                    app.start_idle_inhibition();
                }
            }
        ));

        if app.cfg.start_fullscreen {
            app.win.fullscreen();
        }

        // Clicking or dragging the seek bar seeks. Proceed — not Stop —
        // because GtkRange only moves the thumb to the pointer in its
        // default handler, which a handled signal would suppress. There is
        // no feedback loop: programmatic set_value does not fire
        // change-value.
        app.seek_bar.connect_change_value(clone!(
            #[strong(rename_to = app)]
            app,
            move |_, _, value| {
                app.with_video(|player| player.seek_fraction(value));
                glib::Propagation::Proceed
            }
        ));
        app.seek_bar.connect_value_changed(clone!(
            #[weak]
            app,
            move |_| {
                let duration = app.with_video(Player::duration).flatten().unwrap_or(0.0);
                app.update_seek_value_text(duration);
            }
        ));

        // Knowing when the pointer holds the bar keeps playback from
        // dragging the thumb back mid-scrub. GtkRange claims the pointer
        // sequence for its own drag, which would cancel a GestureClick of
        // ours — watching the raw events is what survives that.
        let press = gtk::EventControllerLegacy::new();
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        press.connect_event(clone!(
            #[strong(rename_to = app)]
            app,
            move |_, event| {
                match event.event_type() {
                    gdk::EventType::ButtonPress | gdk::EventType::TouchBegin => {
                        app.scrubbing.set(true)
                    }
                    gdk::EventType::ButtonRelease
                    | gdk::EventType::TouchEnd
                    | gdk::EventType::TouchCancel => {
                        app.scrubbing.set(false);
                        // Restart the fade-out that was held off while the
                        // bar was under the pointer.
                        app.show_chrome();
                    }
                    _ => {}
                }
                glib::Propagation::Proceed
            }
        ));
        app.seek_bar.add_controller(press);

        app.view.connect_interaction_changed(clone!(
            #[strong]
            app,
            move || app.update_cursor()
        ));
        app.view.connect_view_changed(clone!(
            #[strong]
            app,
            move |zoom_percent| {
                app.update_zoom_label();
                app.update_rotation_controls();
                if app.view.is_pannable() {
                    app.flash(&format!("{zoom_percent:.0}% · Drag or use arrows to pan"));
                } else {
                    app.flash(&format!("{zoom_percent:.0}%"));
                }
                app.update_save_enabled();
                app.schedule_svg_rerender();
            }
        ));
        app.view.connect_annotation_changed(clone!(
            #[strong]
            app,
            move |status| app.on_markup_changed(status)
        ));
        app.view.connect_navigate(clone!(
            #[strong]
            app,
            move |direction| {
                app.dispatch_action(if direction > 0 {
                    Action::Next
                } else {
                    Action::Previous
                });
            }
        ));
        // A video is on screen before the pipeline knows how big it is;
        // the size arrives with preroll (FR-6.6).
        app.view.connect_source_size(clone!(
            #[strong]
            app,
            move |size| app.size_to_media(size)
        ));
    }

    fn setup_actions(self: &Rc<Self>, gtk_app: &gtk::Application) {
        const MANAGED_ACTIONS: &[Action] = &[
            Action::Markup,
            Action::MarkupBox,
            Action::MarkupArrow,
            Action::MarkupCopy,
            Action::MarkupClear,
            Action::Save,
            Action::Undo,
        ];
        for (name, _) in Action::CONFIGURABLE {
            if MANAGED_ACTIONS.contains(name) {
                continue;
            }
            let action = gio::SimpleAction::new(name.name(), None);
            let app = self.clone();
            let name = *name;
            action.connect_activate(move |_, _| app.dispatch_action(name));
            self.win.add_action(&action);
        }

        let app = self.clone();
        self.markup_action
            .connect_activate(move |_, _| app.dispatch_action(Action::Markup));
        self.win.add_action(&self.markup_action);

        let app = self.clone();
        self.markup_box_action.connect_activate(move |_, _| {
            app.dispatch_action(Action::MarkupBox);
        });
        self.win.add_action(&self.markup_box_action);

        let app = self.clone();
        self.markup_arrow_action.connect_activate(move |_, _| {
            app.dispatch_action(Action::MarkupArrow);
        });
        self.win.add_action(&self.markup_arrow_action);

        let app = self.clone();
        self.markup_copy_action
            .connect_activate(move |_, _| app.dispatch_action(Action::MarkupCopy));
        self.win.add_action(&self.markup_copy_action);

        let app = self.clone();
        self.markup_clear_action.connect_activate(move |_, _| {
            app.dispatch_action(Action::MarkupClear);
        });
        self.win.add_action(&self.markup_clear_action);

        let app = self.clone();
        self.save_action.set_enabled(false);
        self.save_action
            .connect_activate(move |_, _| app.dispatch_action(Action::Save));
        self.win.add_action(&self.save_action);

        let app = self.clone();
        self.undo_action.set_enabled(false);
        self.undo_action.connect_activate(move |_, _| {
            app.dispatch_action(Action::Undo);
        });
        self.win.add_action(&self.undo_action);

        let app = self.clone();
        self.subtitle_action.connect_activate(move |_, parameter| {
            let Some(target) = parameter.and_then(glib::Variant::str) else {
                return;
            };
            let choice = match target {
                "auto" => SubtitleChoice::Automatic,
                "off" => SubtitleChoice::Off,
                target => {
                    let Some(id) = target.strip_prefix("track:") else {
                        return;
                    };
                    SubtitleChoice::Track(id.to_string())
                }
            };
            app.dispatch_subtitle(choice);
        });
        self.win.add_action(&self.subtitle_action);

        let app = self.clone();
        self.audio_action.connect_activate(move |_, parameter| {
            let Some(target) = parameter.and_then(glib::Variant::str) else {
                return;
            };
            let choice = match target {
                "auto" => AudioChoice::Automatic,
                target => {
                    let Some(id) = target.strip_prefix("track:") else {
                        return;
                    };
                    AudioChoice::Track(id.to_string())
                }
            };
            app.dispatch_audio(choice);
        });
        self.win.add_action(&self.audio_action);

        let app = self.clone();
        self.speed_action.connect_activate(move |_, parameter| {
            let Some(rate) = parameter.and_then(glib::Variant::get::<f64>) else {
                return;
            };
            app.dispatch_speed(rate);
        });
        self.win.add_action(&self.speed_action);

        // Defaults merged with user binds (FR-8.2); a user bind takes
        // the key over from the default action.
        let mut key_to_action: BTreeMap<&str, Action> = Action::DEFAULT_BINDS
            .iter()
            .map(|(key, action)| (*key, *action))
            .collect();
        for (key, action) in &self.cfg.binds {
            if gtk::accelerator_parse(key).is_none() {
                eprintln!("kina: config: cannot parse key `{key}`");
                continue;
            }
            // `bind=<key> none` takes a key away without replacing it —
            // otherwise a default binding can only ever be overridden.
            if action == "none" {
                key_to_action.remove(key.as_str());
                continue;
            }
            let Some(action) = Action::parse(action) else {
                eprintln!("kina: config: unknown action `{action}` for bind `{key}`");
                continue;
            };
            key_to_action.insert(key.as_str(), action);
        }
        let mut action_to_keys: BTreeMap<Action, Vec<&str>> = BTreeMap::new();
        for (key, action) in &key_to_action {
            action_to_keys.entry(*action).or_default().push(key);
        }
        for (action, keys) in &action_to_keys {
            gtk_app.set_accels_for_action(&action.detailed_name(), keys);
        }
        self.update_control_mode();
    }

    pub(super) fn help_scroll(&self) -> &gtk::ScrolledWindow {
        self.help.get_or_init(|| {
            // Keybinding cheat sheet (NFR-5.2).
            let help_label = gtk::Label::new(None);
            help_label.set_wrap(true);
            help_label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            help_label.set_max_width_chars(74);
            let help_scroll = gtk::ScrolledWindow::builder()
                .child(&help_label)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .vscrollbar_policy(gtk::PolicyType::Automatic)
                .propagate_natural_width(true)
                .propagate_natural_height(true)
                .max_content_width(760)
                .max_content_height(600)
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .margin_start(12)
                .margin_end(12)
                .margin_top(12)
                .margin_bottom(12)
                .visible(false)
                .build();
            help_scroll.add_css_class("help");
            help_scroll.set_accessible_role(gtk::AccessibleRole::Group);
            help_scroll.update_property(&[gtk::accessible::Property::Label("Keyboard shortcuts")]);
            self.overlay.add_overlay(&help_scroll);

            let gtk_app = self
                .win
                .application()
                .expect("Kina windows belong to an application");
            help_label.set_markup(&Self::build_help(&gtk_app));
            help_scroll
        })
    }

    fn build_help(gtk_app: &gtk::Application) -> String {
        let mut rows: Vec<(String, &str)> = Vec::new();
        for (action, description) in Action::CONFIGURABLE {
            if description.is_empty() {
                continue;
            }
            let accels = gtk_app.accels_for_action(&action.detailed_name());
            if accels.is_empty() {
                continue;
            }
            // "<Control>z" is the binding syntax, not something to read;
            // GTK renders it the way the rest of the desktop writes it.
            let keys: Vec<String> = accels
                .iter()
                .map(|accel| match gtk::accelerator_parse(accel) {
                    Some((key, mods)) => gtk::accelerator_get_label(key, mods).to_string(),
                    None => accel.to_string(),
                })
                .collect();
            rows.push((keys.join(", "), description));
        }
        let width = rows
            .iter()
            .map(|(keys, _)| keys.chars().count())
            .max()
            .unwrap_or(0);
        let mut lines = Vec::with_capacity(rows.len() + 8);
        lines.push("<b>Keys</b>".to_string());
        lines.push(String::new());
        lines.extend(
            rows.iter()
                .map(|(keys, description)| help_line(keys, description, width)),
        );
        lines.push(String::new());
        lines.push(
            "<tt>Escape</tt> cancels Quick Markup, leaves fullscreen, then closes".to_string(),
        );
        lines.push("Scroll: zoom · horizontal scroll: navigate".to_string());
        lines.push("Left-drag: pan (zoomed) · middle-drag: move window".to_string());
        lines.push("Middle-click: fit/actual size · double-click: fullscreen".to_string());
        lines.push("Drag an edge or corner: resize the window".to_string());
        lines.join("\n")
    }

    /// Give native controls and help priority before adapting Viewer input.
    fn setup_controllers(self: &Rc<Self>) {
        // Run before application accelerators: native control keys belong
        // to the focused widget, and help's navigation must never change media.
        let control_keys = gtk::EventControllerKey::new();
        control_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        control_keys.connect_key_pressed(clone!(
            #[weak(rename_to = app)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |controller, key, keycode, mods| {
                if app.help_visible() {
                    return app.handle_help_key(key, mods);
                }
                if !matches!(key, gdk::Key::Tab | gdk::Key::ISO_Left_Tab)
                    && app.forwarded_key_targets.borrow().len() < MAX_FORWARDED_KEYS
                    && (app.chrome.iter().any(|w| app.focus_is_inside(w))
                        || app.focus_is_inside(&app.status_area)
                        || app.focus_is_inside(&app.toast_revealer))
                {
                    let mut widget = RootExt::focus(&app.win);
                    while let Some(current) = widget {
                        if current == *app.win.upcast_ref::<gtk::Widget>() {
                            break;
                        }
                        if controller.forward(&current) {
                            app.forwarded_key_targets
                                .borrow_mut()
                                .insert(keycode, current.downgrade());
                            return glib::Propagation::Stop;
                        }
                        widget = current.parent();
                    }
                }
                glib::Propagation::Proceed
            }
        ));
        // The window controller consumes matching releases after a handled
        // press. Complete the pair at its original recipient, even if the
        // action moved focus. Weak references do not retain retired widgets.
        control_keys.connect_key_released(clone!(
            #[weak(rename_to = app)]
            self,
            move |controller, _, keycode, _| {
                let target = app.forwarded_key_targets.borrow_mut().remove(&keycode);
                if let Some(target) = target.and_then(|target| target.upgrade()) {
                    controller.forward(&target);
                }
            }
        ));
        self.win.add_controller(control_keys);
        self.win.connect_focus_widget_notify(clone!(
            #[weak(rename_to = app)]
            self,
            move |_| app.show_chrome()
        ));

        // Mouse movement and keyboard focus reveal the chrome (FR-6.2).
        let motion = gtk::EventControllerMotion::new();
        // Keep pointer position and idle feedback current even after a child
        // gesture claims panning or drawing and stops bubble propagation.
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        motion.connect_motion(clone!(
            #[strong(rename_to = app)]
            self,
            move |_, x, y| {
                app.pointer.set((x, y));
                app.show_chrome();
                app.update_cursor();
            }
        ));
        motion.connect_leave(clone!(
            #[strong(rename_to = app)]
            self,
            move |_| {
                // Order matters: hide_chrome re-decides the cursor from
                // the last known position, so the reset goes after it.
                app.hide_chrome();
                if !app.view.is_panning() {
                    app.win.set_cursor_from_name(None);
                }
            }
        ));
        self.win.add_controller(motion);

        // A frameless window has no decorations to grab, so the edges are
        // the app's job (FR-6.4). Capture phase, and claiming only inside
        // the margin, puts the edge ahead of the pan and window-move
        // drags that start on the image while leaving them untouched
        // everywhere else.
        let resize = gtk::GestureDrag::new();
        resize.set_propagation_phase(gtk::PropagationPhase::Capture);
        resize.connect_drag_begin(clone!(
            #[strong(rename_to = app)]
            self,
            move |gesture, x, y| {
                let Some(edge) = app.resize_edge(x, y) else {
                    return;
                };
                let Some(surface) = app.win.surface() else {
                    return;
                };
                let Ok(toplevel) = surface.downcast::<gdk::Toplevel>() else {
                    return;
                };
                let Some(device) = gesture.device() else {
                    return;
                };
                gesture.set_state(gtk::EventSequenceState::Claimed);
                // The compositor owns the drag from here (Wayland has no
                // client-side window geometry).
                toplevel.begin_resize(
                    edge,
                    Some(&device),
                    i32::try_from(gdk::BUTTON_PRIMARY).unwrap_or(1),
                    x,
                    y,
                    gesture.current_event_time(),
                );
            }
        ));
        self.win.add_controller(resize);

        // A pointer parked on the controls generates no motion, so the
        // fade timer would run out under it and take the click target
        // away. Hovering holds them until the pointer moves off.
        for w in &self.chrome {
            let hover = gtk::EventControllerMotion::new();
            hover.connect_enter(clone!(
                #[strong(rename_to = app)]
                self,
                move |_, _, _| {
                    app.pointer_on_chrome.set(true);
                    app.update_cursor();
                }
            ));
            hover.connect_leave(clone!(
                #[strong(rename_to = app)]
                self,
                move |_| {
                    app.pointer_on_chrome.set(false);
                    app.show_chrome();
                    app.update_cursor();
                }
            ));
            w.add_controller(hover);
        }
        // The status actions do not fade with media chrome, but resting the
        // pointer on one must still keep the cursor visible until it leaves.
        let status_hover = gtk::EventControllerMotion::new();
        status_hover.connect_enter(clone!(
            #[strong(rename_to = app)]
            self,
            move |_, _, _| app.pointer_on_status.set(true)
        ));
        status_hover.connect_leave(clone!(
            #[strong(rename_to = app)]
            self,
            move |_| {
                app.pointer_on_status.set(false);
                app.show_chrome();
            }
        ));
        self.status_area.add_controller(status_hover);

        // Double-click: fullscreen. Middle-click: fit/100% toggle (FR-4.3).
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        click.connect_pressed(clone!(
            #[strong(rename_to = app)]
            self,
            move |_, n_press, _, _| {
                if n_press == 2 {
                    WidgetExt::activate_action(&app.win, &Action::Fullscreen.detailed_name(), None)
                        .ok();
                }
            }
        ));
        self.win.add_controller(click);
        let middle = gtk::GestureClick::new();
        middle.set_button(gdk::BUTTON_MIDDLE);
        // Toggle only on release: a middle drag must leave the zoom alone.
        middle.connect_released(clone!(
            #[strong(rename_to = app)]
            self,
            move |_, _, _, _| app.view.toggle_fit_actual()
        ));
        self.win.add_controller(middle);

        // Middle-button canvas drag moves the window at any zoom, including
        // during Quick Markup. Primary drag remains owned by the Viewer.
        let drag = gtk::GestureDrag::new();
        drag.set_button(gdk::BUTTON_MIDDLE);
        let began = Rc::new(Cell::new(false));
        drag.connect_drag_begin(clone!(
            #[strong]
            began,
            move |_, _, _| began.set(false)
        ));
        drag.connect_drag_update(clone!(
            #[strong(rename_to = app)]
            self,
            #[strong]
            began,
            move |gesture, dx, dy| {
                if began.get() || dx.hypot(dy) < crate::viewer::DRAG_THRESHOLD {
                    return;
                }
                // Claim before attempting the compositor handoff, so release
                // cannot toggle zoom even when moving is unavailable.
                began.set(true);
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if app.win.is_fullscreen() {
                    return;
                }
                let Some(surface) = app.win.surface() else {
                    return;
                };
                let Ok(toplevel) = surface.downcast::<gdk::Toplevel>() else {
                    return;
                };
                let Some(device) = gesture.device() else {
                    return;
                };
                let (start_x, start_y) = gesture.start_point().unwrap_or((0.0, 0.0));
                toplevel.begin_move(
                    &device,
                    i32::try_from(gdk::BUTTON_MIDDLE).unwrap_or(2),
                    start_x,
                    start_y,
                    gesture.current_event_time(),
                );
            }
        ));
        self.win.add_controller(drag);

        // Nautilus sends `GdkFileList`, even for one file. Accept that
        // native payload for real Files drags; keep GioFile as a fallback
        // for sources that advertise only a single file (FR-1.5/10.7).
        let file_list_drop =
            gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        file_list_drop.connect_drop(clone!(
            #[strong(rename_to = app)]
            self,
            move |_, value, _, _| {
                if let Ok(files) = value.get::<gdk::FileList>() {
                    return app.handle_dropped_files(files.files());
                }
                false
            }
        ));
        self.win.add_controller(file_list_drop);

        let single_file_drop =
            gtk::DropTarget::new(gio::File::static_type(), gdk::DragAction::COPY);
        single_file_drop.connect_drop(clone!(
            #[strong(rename_to = app)]
            self,
            move |_, value, _, _| value
                .get::<gio::File>()
                .is_ok_and(|file| app.handle_dropped_files(vec![file]))
        ));
        self.win.add_controller(single_file_drop);
    }
}

/// Empty / error state (FR-1.4/1.5). Real buttons give both choices distinct
/// accessible names and normal keyboard focus.
fn build_status_area() -> (gtk::Box, gtk::Label, gtk::Label) {
    let status = gtk::Label::new(Some("Open a file or folder…"));
    status.set_wrap(true);
    status.set_justify(gtk::Justification::Center);
    status.set_accessible_role(gtk::AccessibleRole::Status);
    status.add_css_class("status");
    let status_hint = gtk::Label::new(Some("Or drag and drop a photo or video here"));
    status_hint.set_wrap(true);
    status_hint.set_justify(gtk::Justification::Center);
    status_hint.add_css_class("status-hint");
    let open_file_btn = gtk::Button::with_label("Open File…");
    open_file_btn.set_action_name(Some(&Action::OpenFile.detailed_name()));
    let open_folder_btn = gtk::Button::with_label("Open Folder…");
    open_folder_btn.set_action_name(Some(&Action::OpenFolder.detailed_name()));
    let status_actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    status_actions.set_halign(gtk::Align::Center);
    status_actions.add_css_class("status-actions");
    status_actions.append(&open_file_btn);
    status_actions.append(&open_folder_btn);
    let status_area = gtk::Box::new(gtk::Orientation::Vertical, 12);
    status_area.set_halign(gtk::Align::Center);
    status_area.set_valign(gtk::Align::Center);
    status_area.set_margin_start(16);
    status_area.set_margin_end(16);
    status_area.append(&status);
    status_area.append(&status_hint);
    status_area.append(&status_actions);
    (status_area, status, status_hint)
}

/// Top-left clickable pill showing filename, position, and local metadata popover.
fn build_info_bar() -> (
    gtk::MenuButton,
    gtk::Separator,
    gtk::Label,
    gtk::Label,
    gtk::Box,
) {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let name_label = gtk::Label::new(None);
    name_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    name_label.set_max_width_chars(28);
    content.append(&name_label);
    let info_separator = gtk::Separator::new(gtk::Orientation::Vertical);
    content.append(&info_separator);
    let pos_label = gtk::Label::new(None);
    pos_label.add_css_class("position");
    content.append(&pos_label);

    let metadata_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let popover = gtk::Popover::builder()
        .child(&metadata_box)
        .autohide(true)
        .build();
    popover.add_css_class("osd-popover");
    popover.add_css_class("metadata-popover");

    let info_bar = gtk::MenuButton::builder()
        .child(&content)
        .popover(&popover)
        .tooltip_text("File details")
        .build();
    info_bar.add_css_class("info-bar");
    info_bar.set_halign(gtk::Align::Start);
    info_bar.set_valign(gtk::Align::Start);
    info_bar.set_visible(false);
    (
        info_bar,
        info_separator,
        name_label,
        pos_label,
        metadata_box,
    )
}

/// Top-right controls: More, separator, fullscreen, close across all media types.
fn build_window_controls(more_btn: &gtk::MenuButton) -> gtk::Box {
    let window_controls = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    window_controls.add_css_class("osd-surface");
    window_controls.add_css_class("window-controls");
    window_controls.set_halign(gtk::Align::End);
    window_controls.set_valign(gtk::Align::Start);
    window_controls.append(more_btn);
    window_controls.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    let fullscreen_btn = bar_button(
        "kina-view-fullscreen-symbolic",
        &Action::Fullscreen.detailed_name(),
        "Fullscreen",
    );
    window_controls.append(&fullscreen_btn);
    let close_btn = bar_button(
        "kina-window-close-symbolic",
        &Action::Close.detailed_name(),
        "Close",
    );
    window_controls.append(&close_btn);
    window_controls
}

fn build_volume_button() -> (gtk::MenuButton, gtk::Scale, gtk::Label) {
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 150.0, 1.0);
    scale.set_size_request(140, -1);
    scale.set_draw_value(false);
    scale.set_value(100.0);
    scale.update_property(&[gtk::accessible::Property::Label("Volume")]);
    let value_label = gtk::Label::new(Some("100%"));
    value_label.set_width_chars(4);
    value_label.add_css_class("dim");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.append(&scale);
    row.append(&value_label);
    let popover = gtk::Popover::builder().child(&row).autohide(true).build();
    popover.add_css_class("osd-popover");
    popover.add_css_class("volume-popover");
    let button = gtk::MenuButton::builder()
        .popover(&popover)
        .tooltip_text("Adjust volume")
        .build();
    button.set_direction(gtk::ArrowType::Up);
    button.set_always_show_arrow(true);
    button.add_css_class("flat");
    button.add_css_class("volume-chevron");
    (button, scale, value_label)
}

fn zoom_menu_model() -> gio::Menu {
    let menu = gio::Menu::new();
    let modes = gio::Menu::new();
    modes.append(
        Some("Fit to Window"),
        Some(&Action::ZoomFit.detailed_name()),
    );
    modes.append(
        Some("Actual Size (100%)"),
        Some(&Action::ZoomActual.detailed_name()),
    );
    let steps = gio::Menu::new();
    steps.append(Some("Zoom In"), Some(&Action::ZoomIn.detailed_name()));
    steps.append(Some("Zoom Out"), Some(&Action::ZoomOut.detailed_name()));
    menu.append_section(None, &modes);
    menu.append_section(None, &steps);
    menu
}

struct PhotoControls {
    container: gtk::Box,
    animation_btn: gtk::Button,
    animation_separator: gtk::Separator,
    zoom_btn: gtk::MenuButton,
    zoom_label: gtk::Label,
    rotate_ccw_btn: gtk::Button,
    rotation_revealer: gtk::Revealer,
    rotation_controls: gtk::Box,
    rotation_controls_separator: gtk::Separator,
    rotation_status_label: gtk::Label,
    reset_rotation_btn: gtk::Button,
    markup_separator: gtk::Separator,
    markup_btn: gtk::Button,
    save_btn: gtk::Button,
}

fn build_photo_controls() -> PhotoControls {
    let container = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    container.set_halign(gtk::Align::Center);
    let main_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    main_row.set_halign(gtk::Align::Center);
    let animation_btn = bar_button(
        "kina-media-playback-pause-symbolic",
        &Action::PlayPause.detailed_name(),
        "Pause animation",
    );
    animation_btn.set_visible(false);
    let animation_separator = gtk::Separator::new(gtk::Orientation::Vertical);
    animation_separator.set_visible(false);
    main_row.append(&animation_btn);
    main_row.append(&animation_separator);

    let zoom_label = gtk::Label::new(Some("Fit"));
    let zoom_menu = zoom_menu_model();
    let zoom_btn = gtk::MenuButton::builder()
        .child(&zoom_label)
        .menu_model(&zoom_menu)
        .tooltip_text("Zoom level")
        .build();
    zoom_btn.set_always_show_arrow(true);
    zoom_btn.add_css_class("flat");
    zoom_btn.add_css_class("text-control");
    main_row.append(&zoom_btn);

    main_row.append(&gtk::Separator::new(gtk::Orientation::Vertical));

    let rotate_ccw_btn = bar_button(
        "kina-object-rotate-left-symbolic",
        &Action::RotateCounterclockwise.detailed_name(),
        "Rotate left (Shift+R)",
    );
    let rotate_cw_btn = bar_button(
        "kina-object-rotate-right-symbolic",
        &Action::RotateClockwise.detailed_name(),
        "Rotate right (R)",
    );
    main_row.append(&rotate_ccw_btn);
    main_row.append(&rotate_cw_btn);

    let rotation_controls = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    rotation_controls.set_halign(gtk::Align::Center);
    let rotation_controls_separator = gtk::Separator::new(gtk::Orientation::Vertical);
    rotation_controls.append(&rotation_controls_separator);
    let rotation_status_label = gtk::Label::new(None);
    rotation_status_label.set_accessible_role(gtk::AccessibleRole::Status);
    rotation_status_label.add_css_class("rotation-status");
    rotation_controls.append(&rotation_status_label);
    let reset_rotation_btn = gtk::Button::with_label("Reset");
    reset_rotation_btn.set_tooltip_text(Some("Reset pending view rotation"));
    reset_rotation_btn.add_css_class("flat");
    reset_rotation_btn.add_css_class("text-control");
    rotation_controls.append(&reset_rotation_btn);
    let save_btn = gtk::Button::with_label("Save rotation to file");
    save_btn.set_action_name(Some(&Action::Save.detailed_name()));
    save_btn.set_tooltip_text(Some("Save rotation to file (S)"));
    save_btn.add_css_class("flat");
    save_btn.add_css_class("text-control");
    save_btn.add_css_class("accent-action");
    save_btn.set_visible(false);
    rotation_controls.append(&save_btn);
    let rotation_revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideRight)
        .transition_duration(280)
        .reveal_child(false)
        .child(&rotation_controls)
        .build();

    let markup_separator = gtk::Separator::new(gtk::Orientation::Vertical);
    main_row.append(&markup_separator);

    let markup_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let markup_icon = gtk::Image::from_icon_name("kina-document-edit-symbolic");
    let markup_label = gtk::Label::new(Some("Markup"));
    markup_box.append(&markup_icon);
    markup_box.append(&markup_label);
    let markup_btn = gtk::Button::builder()
        .child(&markup_box)
        .tooltip_text("Quick Markup (A)")
        .build();
    markup_btn.set_action_name(Some(&Action::Markup.detailed_name()));
    markup_btn.add_css_class("flat");
    markup_btn.add_css_class("text-control");
    main_row.append(&markup_btn);

    container.append(&main_row);
    container.append(&rotation_revealer);
    container.set_visible(false);
    PhotoControls {
        container,
        animation_btn,
        animation_separator,
        zoom_btn,
        zoom_label,
        rotate_ccw_btn,
        rotation_revealer,
        rotation_controls,
        rotation_controls_separator,
        rotation_status_label,
        reset_rotation_btn,
        markup_separator,
        markup_btn,
        save_btn,
    }
}

/// Focused Quick Markup toolbar that replaces normal controls while drawing.
fn build_markup_controls() -> (
    gtk::Box,
    gtk::Separator,
    gtk::ToggleButton,
    gtk::ToggleButton,
) {
    let markup_controls = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    markup_controls.set_halign(gtk::Align::Center);
    markup_controls.add_css_class("markup-controls");
    let markup_tools = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    markup_tools.set_halign(gtk::Align::Center);
    let markup_decisions = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    markup_decisions.set_halign(gtk::Align::Center);

    let markup_box_btn = gtk::ToggleButton::with_label("Box");
    markup_box_btn.set_action_name(Some(&Action::MarkupBox.detailed_name()));
    markup_box_btn.set_tooltip_text(Some("Draw a box (B)"));
    markup_box_btn.add_css_class("flat");
    markup_box_btn.add_css_class("text-control");
    markup_box_btn.set_active(true);

    let markup_arrow_btn = gtk::ToggleButton::with_label("Arrow");
    markup_arrow_btn.set_group(Some(&markup_box_btn));
    markup_arrow_btn.set_action_name(Some(&Action::MarkupArrow.detailed_name()));
    markup_arrow_btn.set_tooltip_text(Some("Draw an arrow (Shift+A)"));
    markup_arrow_btn.add_css_class("flat");
    markup_arrow_btn.add_css_class("text-control");

    markup_tools.append(&markup_box_btn);
    markup_tools.append(&markup_arrow_btn);
    markup_tools.append(&bar_button(
        "kina-edit-undo-symbolic",
        &Action::Undo.detailed_name(),
        "Undo last annotation (Ctrl+Z)",
    ));
    let clear_btn = gtk::Button::with_label("Clear all");
    clear_btn.set_action_name(Some(&Action::MarkupClear.detailed_name()));
    clear_btn.set_tooltip_text(Some("Clear all annotations; Ctrl+Z restores them (C)"));
    clear_btn.add_css_class("flat");
    clear_btn.add_css_class("text-control");
    markup_tools.append(&clear_btn);

    let cancel_btn = gtk::Button::with_label("Cancel");
    cancel_btn.set_action_name(Some(&Action::Markup.detailed_name()));
    cancel_btn.set_tooltip_text(Some("Cancel Quick Markup (A or Escape)"));
    cancel_btn.add_css_class("flat");
    cancel_btn.add_css_class("text-control");
    markup_decisions.append(&cancel_btn);

    let copy_markup_btn = gtk::Button::with_label("Copy image");
    copy_markup_btn.set_action_name(Some(&Action::MarkupCopy.detailed_name()));
    copy_markup_btn.set_tooltip_text(Some("Copy annotated image (Ctrl+C)"));
    copy_markup_btn.add_css_class("flat");
    copy_markup_btn.add_css_class("text-control");
    copy_markup_btn.add_css_class("accent-action");
    markup_decisions.append(&copy_markup_btn);

    let markup_controls_separator = gtk::Separator::new(gtk::Orientation::Vertical);
    markup_controls.append(&markup_tools);
    markup_controls.append(&markup_controls_separator);
    markup_controls.append(&markup_decisions);
    (
        markup_controls,
        markup_controls_separator,
        markup_box_btn,
        markup_arrow_btn,
    )
}

/// Transient bottom toast with an undo action (FR-5.2).
fn build_toast() -> (gtk::Revealer, gtk::Label, gtk::Button) {
    let toast_label = gtk::Label::new(None);
    let toast_undo = gtk::Button::with_label("Undo");
    toast_undo.set_action_name(Some(&Action::Undo.detailed_name()));
    toast_undo.add_css_class("accent-action");
    let toast_box = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    toast_box.add_css_class("osd-surface");
    toast_box.add_css_class("toast");
    toast_box.append(&toast_label);
    toast_box.append(&toast_undo);
    let toast_revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(240)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .margin_bottom(76)
        .child(&toast_box)
        .build();
    (toast_revealer, toast_label, toast_undo)
}

/// Register the embedded icon bundle once, including when tests construct a Workspace.
fn register_icons(display: &gdk::Display) {
    static RESOURCES: std::sync::Once = std::sync::Once::new();
    RESOURCES.call_once(|| {
        gio::resources_register_include!("kina.gresource")
            .expect("the embedded viewer icon resource is valid");
    });
    gtk::IconTheme::for_display(display).add_resource_path("/io/github/TheRealShek/Kina/icons");
}

fn osd_button(icon: &str, action: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_action_name(Some(action));
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("flat");
    button.add_css_class("osd-btn");
    button.set_margin_start(12);
    button.set_margin_end(12);
    button.set_margin_top(12);
    button.set_margin_bottom(12);
    button
}

/// One cheat-sheet row, padded to `width`. The keys are padded *before*
/// escaping, so markup entities never count toward the column — `&lt;` is
/// one character on screen and four in the string. The width is measured
/// from the rows themselves rather than fixed, so a long accelerator
/// list widens the column instead of spilling out of it.
fn help_line(keys: &str, description: &str, width: usize) -> String {
    let escaped = glib::markup_escape_text(keys);
    let padding = width.saturating_sub(keys.chars().count());
    let mut line = String::with_capacity(escaped.len() + padding + description.len() + 10);
    line.push_str("<tt>");
    line.push_str(&escaped);
    line.extend(std::iter::repeat_n(' ', padding));
    line.push_str("</tt> ");
    line.push_str(description);
    line
}

fn bar_button(icon: &str, action: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_action_name(Some(action));
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("flat");
    button
}

pub(super) fn playback_speed_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    for rate in PLAYBACK_RATES {
        let item = gio::MenuItem::new(Some(&format_playback_rate(*rate)), None);
        item.set_action_and_target_value(
            Some(&Action::SpeedSet.detailed_name()),
            Some(&rate.to_variant()),
        );
        menu.append_item(&item);
    }
    menu
}

fn viewer_css(background: &str) -> String {
    format!(
        r#"
        window {{ background-color: {background}; }}
        .chrome {{
            transition: opacity 220ms cubic-bezier(0.22, 1, 0.36, 1);
            opacity: 1;
        }}
        .chrome.invisible {{
            transition: opacity 320ms cubic-bezier(0.4, 0, 0.2, 1);
            opacity: 0;
        }}
        .osd-surface, .osd-btn, menubutton.info-bar > button {{
            background-color: rgba(12, 14, 18, 0.48);
            border: 1px solid rgba(255, 255, 255, 0.14);
            box-shadow: 0 4px 16px rgba(0, 0, 0, 0.24);
            color: #f4f6fa;
            border-radius: 11px;
            background-image: none;
            transition:
                background-color 140ms ease-out,
                border-color 140ms ease-out,
                color 140ms ease-out,
                box-shadow 140ms ease-out,
                opacity 140ms ease-out,
                transform 100ms ease-out;
        }}
        .osd-btn:hover, menubutton.info-bar > button:hover {{
            background-color: rgba(24, 28, 36, 0.64);
            border-color: rgba(255, 255, 255, 0.20);
        }}
        menubutton.info-bar {{
            background: transparent;
            border: none;
            box-shadow: none;
            padding: 0;
            margin: 12px;
        }}
        menubutton.info-bar > button {{
            padding: 0 13px;
            min-height: 38px;
        }}
        menubutton.info-bar > button:active {{
            background-color: rgba(34, 40, 50, 0.72);
            transform: scale(0.97);
        }}
        menubutton.info-bar > button:focus-visible {{
            outline: 2px solid var(--accent-bg-color, #b7e5d4);
            outline-offset: -3px;
        }}
        .info-bar .position {{ opacity: 0.70; }}
        .info-bar separator {{
            min-width: 1px;
            margin: 10px 2px;
            background-color: rgba(255, 255, 255, 0.22);
        }}
        .window-controls {{ padding: 2px; margin: 12px; }}
        .window-controls button, .window-controls menubutton > button,
        .osd-bar button, .osd-bar menubutton > button {{
            min-width: 38px;
            min-height: 38px;
            padding: 0;
            border-radius: 8px;
            color: #f4f6fa;
            background-color: transparent;
            background-image: none;
            border: none;
            box-shadow: none;
            transition:
                background-color 140ms ease-out,
                color 140ms ease-out,
                opacity 140ms ease-out,
                transform 100ms ease-out;
        }}
        .osd-bar button.text-control, .osd-bar menubutton.text-control > button,
        .osd-bar .markup-controls togglebutton.text-control {{
            min-width: 0;
            padding: 0 11px;
            font-weight: 500;
        }}
        .osd-bar menubutton.volume-chevron > button {{
            min-width: 24px;
            padding: 0 4px;
        }}
        .window-controls image, .osd-bar image, .osd-btn image {{
            -gtk-icon-size: 18px;
        }}
        .window-controls button:hover, .window-controls menubutton > button:hover,
        .osd-bar button:hover, .osd-bar menubutton > button:hover {{
            background-color: rgba(255, 255, 255, 0.13);
        }}
        .window-controls button:active, .window-controls menubutton > button:active,
        .osd-bar button:active, .osd-bar menubutton > button:active, .osd-btn:active {{
            background-color: rgba(255, 255, 255, 0.22);
            transform: scale(0.95);
        }}
        .window-controls button:focus-visible, .window-controls menubutton > button:focus-visible,
        .osd-bar button:focus-visible, .osd-bar menubutton > button:focus-visible,
        .osd-btn:focus-visible {{
            outline: 2px solid var(--accent-bg-color, #b7e5d4);
            outline-offset: -3px;
        }}
        .window-controls button:disabled, .window-controls menubutton > button:disabled,
        .osd-bar button:disabled, .osd-bar menubutton > button:disabled, .osd-btn:disabled {{
            color: rgba(244, 246, 250, 0.38);
        }}
        .osd-bar separator, .window-controls separator {{
            min-width: 1px;
            margin: 8px 2px;
            background-color: rgba(255, 255, 255, 0.20);
        }}
        .indicator {{
            transition: opacity 180ms cubic-bezier(0.22, 1, 0.36, 1);
            opacity: 1;
            background-color: rgba(12, 14, 18, 0.56);
            border: 1px solid rgba(255, 255, 255, 0.14);
            box-shadow: 0 4px 16px rgba(0, 0, 0, 0.24);
            color: #f4f6fa;
            padding: 6px 14px;
            margin: 12px;
            border-radius: 9px;
            font-weight: 500;
        }}
        .indicator.invisible {{
            transition: opacity 300ms ease;
            opacity: 0;
        }}
        .osd-btn {{
            min-width: 38px;
            min-height: 38px;
            padding: 0;
        }}
        .osd-bar {{ padding: 3px 5px; }}
        .markup-hint {{
            padding: 4px 12px;
            border-radius: 9px;
            font-size: 0.9em;
            color: rgba(244, 246, 250, 0.90);
        }}
        .rotation-status {{
            padding: 0 6px;
            font-size: 0.92em;
            color: rgba(244, 246, 250, 0.84);
        }}
        .markup-controls togglebutton:checked,
        .osd-bar button.accent-action,
        .toast button.accent-action {{
            background-color: var(--accent-bg-color, #b7e5d4);
            color: var(--accent-fg-color, #102a23);
            font-weight: 600;
        }}
        .markup-controls togglebutton:checked:hover,
        .osd-bar button.accent-action:hover,
        .toast button.accent-action:hover {{
            opacity: 0.92;
        }}
        .osd-bar button.accent-action:disabled {{
            background-color: rgba(255, 255, 255, 0.12);
            color: rgba(244, 246, 250, 0.38);
        }}
        .toast {{
            background-color: rgba(14, 17, 23, 0.72);
            padding: 8px 14px;
        }}
        .toast button.accent-action {{
            border-radius: 7px;
            padding: 4px 12px;
            border: none;
            box-shadow: none;
            background-image: none;
        }}
        .status {{ color: #d8dee9; font-size: 1.1em; }}
        .status-hint {{ color: rgba(216, 222, 233, 0.65); font-size: 0.95em; }}
        .status-actions button {{
            background-color: rgba(12, 14, 18, 0.54);
            border: 1px solid rgba(255, 255, 255, 0.16);
            color: #f4f6fa;
            border-radius: 9px;
            padding: 6px 14px;
            background-image: none;
            transition:
                background-color 140ms ease-out,
                border-color 140ms ease-out,
                transform 100ms ease-out;
        }}
        .status-actions button:hover {{ background-color: rgba(28, 32, 42, 0.72); }}
        .status-actions button:active {{ transform: scale(0.96); }}
        .help {{
            background-color: rgba(12, 14, 18, 0.78);
            border: 1px solid rgba(255, 255, 255, 0.14);
            box-shadow: 0 6px 24px rgba(0, 0, 0, 0.32);
            color: #edf1f7;
            padding: 18px 24px;
            border-radius: 12px;
        }}
        popover.osd-popover > contents {{
            background-color: rgba(14, 17, 23, 0.78);
            border: 1px solid rgba(255, 255, 255, 0.15);
            box-shadow: 0 6px 24px rgba(0, 0, 0, 0.32);
            color: #f4f6fa;
            border-radius: 12px;
            transition: opacity 160ms cubic-bezier(0.22, 1, 0.36, 1);
        }}
        popover.osd-popover > arrow {{
            background-color: rgba(14, 17, 23, 0.78);
            border-color: rgba(255, 255, 255, 0.15);
        }}
        popover.metadata-popover > contents {{ padding: 12px 14px; }}
        .metadata-title {{ font-weight: 600; margin-bottom: 4px; }}
        .metadata-key {{ opacity: 0.68; min-width: 84px; }}
        .metadata-warning {{
            color: var(--accent-bg-color, #b7e5d4);
            font-size: 0.9em;
            margin-bottom: 4px;
        }}
        popover.volume-popover > contents {{ padding: 8px 12px; }}
        "#
    )
}

fn apply_css(background: &str) {
    let css = viewer_css(background);
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&css);
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// Both menus share command groups and put Move to Trash last after a divider.
/// `More` shows dynamic overflow sections only when narrow windows hide controls;
/// right-click keeps direct media actions available when the toolbar is hidden.
fn viewer_menu_models(
    overflow: &gio::Menu,
    markup: &gio::Menu,
    audio: &gio::Menu,
    subtitles: &gio::Menu,
) -> (gio::Menu, gio::Menu) {
    let open = open_menu_model();
    let file = handoff_menu_model();
    let view = gio::Menu::new();
    view.append(
        Some("Fit to Window"),
        Some(&Action::ZoomFit.detailed_name()),
    );
    view.append(
        Some("Actual Size"),
        Some(&Action::ZoomActual.detailed_name()),
    );
    let navigate = gio::Menu::new();
    navigate.append(Some("First File"), Some(&Action::First.detailed_name()));
    navigate.append(Some("Last File"), Some(&Action::Last.detailed_name()));
    let help = gio::Menu::new();
    help.append(
        Some("Keyboard Shortcuts"),
        Some(&Action::Help.detailed_name()),
    );
    let trash = gio::Menu::new();
    trash.append(Some("Move to Trash"), Some(&Action::Trash.detailed_name()));

    let more = gio::Menu::new();
    more.append_section(None, &open);
    let groups = gio::Menu::new();
    groups.append_submenu(Some("File"), &file);
    groups.append_submenu(Some("View"), &view);
    groups.append_submenu(Some("Navigate"), &navigate);
    more.append_section(None, &groups);
    more.append_section(None, overflow);
    more.append_section(None, &help);
    more.append_section(None, &trash);

    let context = gio::Menu::new();
    context.append_section(None, &open);
    context.append_section(None, &file);
    context.append_section(None, &view);
    let rotation = gio::Menu::new();
    rotation.append(
        Some("Rotate Left"),
        Some(&Action::RotateCounterclockwise.detailed_name()),
    );
    rotation.append(
        Some("Rotate Right"),
        Some(&Action::RotateClockwise.detailed_name()),
    );
    context.append_section(None, &rotation);
    context.append_section(None, &navigate);
    context.append_section(None, markup);
    context.append_section(None, audio);
    context.append_section(None, subtitles);
    context.append_section(None, &help);
    context.append_section(None, &trash);

    (more, context)
}

fn handoff_menu_model() -> gio::Menu {
    let menu = gio::Menu::new();
    menu.append(
        Some("Show in Files"),
        Some(&Action::ShowInFiles.detailed_name()),
    );
    menu.append(Some("Open With…"), Some(&Action::OpenWith.detailed_name()));
    menu
}

fn open_menu_model() -> gio::Menu {
    let menu = gio::Menu::new();
    menu.append(Some("Open File…"), Some(&Action::OpenFile.detailed_name()));
    menu.append(
        Some("Open Folder…"),
        Some(&Action::OpenFolder.detailed_name()),
    );
    menu
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk4::prelude::MenuModelExt;

    #[test]
    #[ignore = "requires a Wayland session; run separately with --ignored --exact"]
    fn bundled_icons_render_monochrome_across_themes_and_scales() {
        gtk::init().expect("icon rendering test requires GTK");
        let display = gdk::Display::default().expect("Wayland display");
        register_icons(&display);
        let renderer = gtk::gsk::CairoRenderer::new();
        renderer
            .realize_for_display(&display)
            .expect("offscreen icon renderer");
        let directory = "/io/github/TheRealShek/Kina/icons/scalable/actions";
        let files = gio::resources_enumerate_children(directory, gio::ResourceLookupFlags::NONE)
            .expect("embedded viewer icons");

        for theme_name in ["Adwaita", "Yaru", "hicolor"] {
            let theme = gtk::IconTheme::new();
            theme.set_theme_name(Some(theme_name));
            theme.add_resource_path("/io/github/TheRealShek/Kina/icons");
            for file in &files {
                let name = file.strip_suffix(".svg").expect("SVG icon");
                for (logical_size, scale) in [(16, 1), (24, 1), (16, 2)] {
                    let icon = theme.lookup_icon(
                        name,
                        &[],
                        logical_size,
                        scale,
                        gtk::TextDirection::Ltr,
                        gtk::IconLookupFlags::empty(),
                    );
                    assert_eq!(
                        icon.file().expect("icon file").uri(),
                        format!("resource://{directory}/{file}"),
                        "{theme_name}: {name} must use the bundled artwork"
                    );
                    let size = logical_size * scale;
                    let snapshot = gtk::Snapshot::new();
                    icon.snapshot_symbolic(
                        &snapshot,
                        f64::from(size),
                        f64::from(size),
                        &[gdk::RGBA::WHITE; 4],
                    );
                    let node = snapshot.to_node().expect("visible icon");
                    let bounds = gtk::graphene::Rect::new(0.0, 0.0, size as f32, size as f32);
                    let texture = renderer.render_texture(&node, Some(&bounds));
                    let mut downloader = gdk::TextureDownloader::new(&texture);
                    downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
                    let (pixels, stride) = downloader.download_bytes();
                    let mut visible = 0;
                    for row in pixels.chunks(stride) {
                        for pixel in row[..size as usize * 4].as_chunks::<4>().0 {
                            if pixel[3] > 0 {
                                assert_eq!(pixel[0], pixel[1], "{name} contains color");
                                assert_eq!(pixel[1], pixel[2], "{name} contains color");
                                visible += 1;
                            }
                        }
                    }
                    assert!(visible > 10, "{theme_name}: {name} at {size}px is empty");
                    if name.contains("object-rotate-") {
                        let center = size as usize / 2;
                        assert_eq!(
                            pixels[center * stride + center * 4 + 3],
                            0,
                            "{name} must retain its open outline"
                        );
                    }
                }
            }
        }
        renderer.unrealize();
    }

    // Sections add separators, not rows or submenu depth.
    fn menu_rows(model: &gio::MenuModel) -> Vec<(String, Option<String>, Option<gio::MenuModel>)> {
        let mut rows = Vec::new();
        for index in 0..model.n_items() {
            if let Some(section) = model.item_link(index, gio::MENU_LINK_SECTION.as_str()) {
                rows.extend(menu_rows(&section));
                continue;
            }
            let attribute = |name| {
                model
                    .item_attribute_value(index, name, Some(glib::VariantTy::STRING))
                    .and_then(|value| value.str().map(str::to_owned))
            };
            // GTK resolves accelerators from the configured application actions.
            assert!(model.item_attribute_value(index, "accel", None).is_none());
            rows.push((
                attribute("label").expect("menu row has a label"),
                attribute("action"),
                model.item_link(index, gio::MENU_LINK_SUBMENU.as_str()),
            ));
        }
        rows
    }

    fn menu_actions(model: &gio::MenuModel) -> Vec<String> {
        menu_rows(model)
            .into_iter()
            .flat_map(|(_, action, submenu)| {
                if let Some(submenu) = submenu {
                    menu_actions(&submenu)
                } else {
                    action.into_iter().collect()
                }
            })
            .collect()
    }

    #[test]
    fn still_image_more_menu_has_expected_groups_and_trash_last() {
        let overflow = gio::Menu::new();
        let markup = gio::Menu::new();
        rebuild_markup_context(&markup, true);
        let (more, context) =
            viewer_menu_models(&overflow, &markup, &gio::Menu::new(), &gio::Menu::new());
        let rows = menu_rows(more.upcast_ref());
        assert_eq!(
            rows.iter().map(|row| row.0.as_str()).collect::<Vec<_>>(),
            [
                "Open File…",
                "Open Folder…",
                "File",
                "View",
                "Navigate",
                "Keyboard Shortcuts",
                "Move to Trash",
            ]
        );
        for (index, actions) in [
            (2, [Action::ShowInFiles, Action::OpenWith]),
            (3, [Action::ZoomFit, Action::ZoomActual]),
            (4, [Action::First, Action::Last]),
        ] {
            let children = menu_rows(rows[index].2.as_ref().unwrap());
            assert_eq!(children.len(), 2);
            for (child, action) in children.iter().zip(actions) {
                assert_eq!(child.1.as_deref(), Some(action.detailed_name().as_str()));
                assert!(child.2.is_none());
            }
        }
        for (index, action) in [
            (0, Action::OpenFile),
            (1, Action::OpenFolder),
            (5, Action::Help),
            (6, Action::Trash),
        ] {
            assert_eq!(
                rows[index].1.as_deref(),
                Some(action.detailed_name().as_str())
            );
        }
        let more_actions = menu_actions(more.upcast_ref());
        let context_actions = menu_actions(context.upcast_ref());
        let mut expected_context = more_actions.clone();
        for action in [
            Action::RotateCounterclockwise,
            Action::RotateClockwise,
            Action::Markup,
        ] {
            assert!(!more_actions.contains(&action.detailed_name()));
            expected_context.push(action.detailed_name());
        }
        expected_context.sort();
        let mut actual_context = context_actions;
        actual_context.sort();
        assert_eq!(actual_context, expected_context);
    }

    #[test]
    fn context_menu_and_overflow_menu_follow_media_and_narrow_state() {
        let overflow = gio::Menu::new();
        let markup = gio::Menu::new();
        let audio_context = gio::Menu::new();
        let subtitle_context = gio::Menu::new();
        let (more, context) =
            viewer_menu_models(&overflow, &markup, &audio_context, &subtitle_context);
        let speed = playback_speed_menu();
        let audio = gio::Menu::new();
        let subtitles = gio::Menu::new();
        let changes = Rc::new(Cell::new(0));
        for section in [&markup, &audio_context, &subtitle_context] {
            let changes = changes.clone();
            section.connect_items_changed(move |_, _, _, _| changes.set(changes.get() + 1));
        }

        for (video, tracks, marking) in [
            (false, 0, true),
            (true, 1, false),
            (true, 2, false),
            (false, 0, false),
            (false, 0, true),
        ] {
            rebuild_markup_context(&markup, marking);
            rebuild_audio_context(&audio_context, &audio, video, tracks);
            rebuild_subtitle_context(&subtitle_context, &subtitles, video);
            let before = changes.get();
            rebuild_markup_context(&markup, marking);
            rebuild_audio_context(&audio_context, &audio, video, tracks);
            rebuild_subtitle_context(&subtitle_context, &subtitles, video);
            assert_eq!(changes.get(), before, "unchanged menu sections stay intact");

            let context_rows = menu_rows(context.upcast_ref());
            assert_eq!(
                context_rows.iter().any(|row| row.0 == "Audio Track"),
                video && tracks > 1
            );
            assert_eq!(context_rows.iter().any(|row| row.0 == "Subtitles"), video);
            assert!(!menu_actions(more.upcast_ref()).contains(&Action::Markup.detailed_name()));
            assert_eq!(
                menu_actions(context.upcast_ref()).contains(&Action::Markup.detailed_name()),
                marking
            );
            assert_eq!(
                context_rows.last().map(|row| row.0.as_str()),
                Some("Move to Trash")
            );
        }

        // Narrow image overflow exposes Rotate Left once in More.
        rebuild_overflow_menu(
            &overflow, true, false, false, false, &speed, &subtitles, &audio, 0,
        );
        let narrow_image_rows = menu_rows(more.upcast_ref());
        assert_eq!(
            narrow_image_rows
                .iter()
                .filter(|row| row.0 == "Rotate Left")
                .count(),
            1
        );

        // Narrow video overflow groups Speed and Tracks under Settings.
        rebuild_overflow_menu(
            &overflow, false, true, true, true, &speed, &subtitles, &audio, 2,
        );
        let narrow_video_rows = menu_rows(more.upcast_ref());
        let settings = narrow_video_rows
            .iter()
            .find(|row| row.0 == "Settings")
            .and_then(|row| row.2.as_ref())
            .expect("narrow video overflow adds Settings submenu");
        let settings_labels = menu_rows(settings)
            .into_iter()
            .map(|row| row.0)
            .collect::<Vec<_>>();
        assert_eq!(
            settings_labels,
            ["Playback Speed", "Subtitles", "Audio Track"]
        );
    }

    #[test]
    fn file_size_formatter_uses_human_readable_units() {
        assert_eq!(format_file_size(0), "0 B");
        assert_eq!(format_file_size(512), "512 B");
        assert_eq!(format_file_size(2048), "2.0 KiB");
        assert_eq!(format_file_size(5 * 1024 * 1024), "5.0 MiB");
    }

    #[test]
    #[ignore = "requires GTK/Wayland; run separately with --ignored --exact"]
    fn viewer_css_parses_without_errors() {
        gtk::init().expect("CSS parsing test requires GTK");
        let errors = Rc::new(RefCell::new(Vec::new()));
        let provider = gtk::CssProvider::new();
        let errors_clone = errors.clone();
        provider.connect_parsing_error(move |_, section, error| {
            errors_clone
                .borrow_mut()
                .push(format!("{}: {}", section.to_str(), error.message()));
        });
        provider.load_from_string(&viewer_css("#121212"));
        assert!(
            errors.borrow().is_empty(),
            "CSS parse errors: {:?}",
            errors.borrow()
        );
    }

    #[test]
    fn handoff_menu_uses_configurable_typed_actions() {
        let menu = handoff_menu_model();
        assert_eq!(menu.n_items(), 2);
        for (index, action) in [Action::ShowInFiles, Action::OpenWith]
            .into_iter()
            .enumerate()
        {
            let name = menu
                .item_attribute_value(index as i32, "action", Some(gtk4::glib::VariantTy::STRING))
                .unwrap();
            assert_eq!(name.str(), Some(action.detailed_name().as_str()));
            assert_eq!(Action::parse(action.name()), Some(action));
        }
    }

    #[test]
    fn both_open_actions_share_the_more_and_context_menu_model() {
        let menu = open_menu_model();
        assert_eq!(menu.n_items(), 2);
        let action = |index| {
            menu.item_attribute_value(index, "action", Some(gtk4::glib::VariantTy::STRING))
                .and_then(|value| value.str().map(str::to_owned))
        };
        assert_eq!(action(0), Some("win.open-file".to_string()));
        assert_eq!(action(1), Some("win.open-folder".to_string()));
    }

    #[test]
    fn cheat_sheet_rows_align_regardless_of_markup_escaping() {
        use super::help_line;

        // What the user actually sees in the key column, entities
        // resolved back to the one character each stands for.
        let visible = |s: &str| {
            s.split("<tt>")
                .nth(1)
                .unwrap()
                .split("</tt>")
                .next()
                .unwrap()
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&")
                .chars()
                .count()
        };
        let plain = help_line("Right", "Next image", 22);
        let escaped = help_line("<Control>z", "Undo", 22);
        assert!(plain.ends_with("</tt> Next image"), "{plain}");
        assert!(
            escaped.contains("&lt;Control&gt;z"),
            "markup must be escaped: {escaped}"
        );
        assert_eq!(visible(&plain), 22);
        assert_eq!(
            visible(&escaped),
            22,
            "an escaped key must occupy the same column: {escaped}"
        );
    }
}
