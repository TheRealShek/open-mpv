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

        let (status_area, status) = build_status_area();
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

        let (info_bar, name_label, pos_label) = build_info_bar();
        overlay.add_overlay(&info_bar);

        let window_controls = build_window_controls();
        overlay.add_overlay(&window_controls);

        // Bottom media controls (FR-6.2). Photo and video actions occupy
        // the same place but never appear together.
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        bar.add_css_class("osd-surface");
        bar.add_css_class("osd-bar");
        bar.set_halign(gtk::Align::Center);
        bar.set_valign(gtk::Align::End);
        let normal_controls = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        bar.append(&normal_controls);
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
        // A seek bar with no play button was the clearest hole in the
        // overlay: pausing was keyboard-only (FR-6.5). Icons track the
        // pipeline in update_transport.
        let play_btn = bar_button(
            "kina-media-playback-pause-symbolic",
            &Action::PlayPause.detailed_name(),
            "Play / pause",
        );
        let animation_btn = bar_button(
            "kina-media-playback-pause-symbolic",
            &Action::PlayPause.detailed_name(),
            "Pause animation",
        );
        animation_btn.set_visible(false);
        normal_controls.append(&animation_btn);
        let mute_btn = bar_button(
            "kina-audio-volume-high-symbolic",
            &Action::Mute.detailed_name(),
            "Mute",
        );
        let speed_menu = playback_speed_menu();
        let speed_label = gtk::Label::new(Some("1×"));
        let speed_btn = gtk::MenuButton::builder()
            .child(&speed_label)
            .menu_model(&speed_menu)
            .tooltip_text("Playback speed")
            .build();
        speed_btn.add_css_class("flat");
        let subtitle_menu = gio::Menu::new();
        let subtitle_btn = gtk::MenuButton::builder()
            .icon_name("kina-media-view-subtitles-symbolic")
            .menu_model(&subtitle_menu)
            .tooltip_text("Subtitles")
            .build();
        subtitle_btn.add_css_class("flat");
        subtitle_btn.set_visible(false);
        let transport = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        transport.append(&play_btn);
        transport.append(&seek_bar);
        transport.append(&time_label);
        transport.append(&speed_btn);
        transport.append(&subtitle_btn);
        transport.append(&mute_btn);
        transport.set_visible(false);
        normal_controls.append(&transport);

        let (photo_controls, markup_btn, save_btn) = build_photo_controls();
        normal_controls.append(&photo_controls);

        let separator = gtk::Separator::new(gtk::Orientation::Vertical);
        normal_controls.append(&separator);
        normal_controls.append(&bar_button(
            "kina-user-trash-symbolic",
            &Action::Trash.detailed_name(),
            "Move to trash",
        ));

        // Less frequent commands remain discoverable without making the
        // primary strip permanent or wide (FR-6.5, NFR-5.2).
        // Context sections retain their existing media availability rules.
        let markup_context_menu = gio::Menu::new();
        let audio_menu = gio::Menu::new();
        let audio_context_menu = gio::Menu::new();
        let subtitle_context_menu = gio::Menu::new();
        let (more_menu, context_model) = viewer_menu_models(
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
        normal_controls.append(&more_btn);

        let (markup_controls, markup_box_btn, markup_arrow_btn) = build_markup_controls();
        bar.append(&markup_controls);

        bar.set_visible(false);
        overlay.add_overlay(&bar);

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
            bar.upcast_ref(),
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
            animation_btn,
            cache: loader::Cache::new(16, cache_budget_bytes(config.cache_budget_mb)),
            decodes: RefCell::new(loader::Scheduler::default()),
            opening: RefCell::new(None),
            editable_mimes: RefCell::new(None),
            player: RefCell::new(None),
            operations: RefCell::new(OperationCoordinator::default()),
            presented: Cell::new(false),
            status_area,
            status,
            info_bar: info_bar.clone(),
            name_label,
            pos_label,
            prev_btn: prev_btn.clone(),
            next_btn: next_btn.clone(),
            normal_controls,
            photo_controls,
            markup_btn,
            markup_controls,
            markup_box_btn,
            markup_arrow_btn,
            transport,
            play_btn,
            mute_btn,
            speed_btn: speed_btn.clone(),
            speed_label,
            displayed_rate: Cell::new(1.0),
            speed_action,
            subtitle_btn: subtitle_btn.clone(),
            markup_context_menu,
            audio_menu,
            audio_context_menu,
            audio_action,
            subtitle_menu,
            subtitle_context_menu,
            subtitle_action,
            save_btn,
            fitted_for: Cell::new(None),
            control_bar: bar.clone(),
            seek_bar,
            time_label,
            clock_seconds: Cell::new(None),
            seek_seconds: Cell::new(None),
            transport_tick: RefCell::new(None),
            scrubbing: Cell::new(false),
            pointer_on_chrome: Cell::new(false),
            pointer_on_status: Cell::new(false),
            menu_open: Cell::new(false),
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
                info_bar.upcast(),
                window_controls.upcast(),
                bar.upcast(),
            ],
            chrome_timer: TimerSlot::default(),
            indicator_timer: TimerSlot::default(),
            toast_timer: TimerSlot::default(),
            undo_timer: TimerSlot::default(),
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
        app.connect_window_signals(&more_btn, &subtitle_btn, &speed_btn, context_model);

        app
    }

    fn connect_window_signals(
        self: &Rc<Self>,
        more_btn: &gtk::MenuButton,
        subtitle_btn: &gtk::MenuButton,
        speed_btn: &gtk::MenuButton,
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
        more_btn.connect_active_notify(clone!(
            #[strong(rename_to = app)]
            app,
            move |button| {
                app.menu_open.set(button.is_active());
                // Opening can move the pointer onto the popover surface
                // before GTK reports it active, briefly firing the window
                // leave handler. Reveal again after that race; while open,
                // menu_open blocks every later fade. Closing starts a fresh
                // timeout in the same call.
                app.show_chrome();
            }
        ));
        subtitle_btn.connect_active_notify(clone!(
            #[strong(rename_to = app)]
            app,
            move |button| {
                app.menu_open.set(button.is_active());
                app.show_chrome();
            }
        ));
        speed_btn.connect_active_notify(clone!(
            #[strong(rename_to = app)]
            app,
            move |button| {
                app.menu_open.set(button.is_active());
                app.show_chrome();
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
                            app.menu_open.set(menu.is_visible());
                            app.show_chrome();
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
                app.flash(&format!("{zoom_percent:.0}%"));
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
fn build_status_area() -> (gtk::Box, gtk::Label) {
    let status = gtk::Label::new(Some("Open a file or folder…"));
    status.set_wrap(true);
    status.set_justify(gtk::Justification::Center);
    status.add_css_class("status");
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
    status_area.append(&status);
    status_area.append(&status_actions);
    (status_area, status)
}

/// Top-left pill showing the current filename and folder position (FR-3.4, FR-6.2).
fn build_info_bar() -> (gtk::Box, gtk::Label, gtk::Label) {
    let info_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    info_bar.add_css_class("osd-surface");
    info_bar.add_css_class("info-bar");
    info_bar.set_halign(gtk::Align::Start);
    info_bar.set_valign(gtk::Align::Start);
    info_bar.set_visible(false);
    let name_label = gtk::Label::new(None);
    name_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    name_label.set_max_width_chars(28);
    info_bar.append(&name_label);
    let pos_label = gtk::Label::new(None);
    pos_label.add_css_class("position");
    info_bar.append(&pos_label);
    (info_bar, name_label, pos_label)
}

/// Top-right window controls (fullscreen, close) separated from media actions (FR-6.3/6.7).
fn build_window_controls() -> gtk::Box {
    let window_controls = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    window_controls.add_css_class("osd-surface");
    window_controls.add_css_class("window-controls");
    window_controls.set_halign(gtk::Align::End);
    window_controls.set_valign(gtk::Align::Start);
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

fn build_photo_controls() -> (gtk::Box, gtk::Button, gtk::Button) {
    let photo_controls = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let rotate_ccw = bar_button(
        "kina-object-rotate-left-symbolic",
        &Action::RotateCounterclockwise.detailed_name(),
        "Rotate left",
    );
    let rotate_cw = bar_button(
        "kina-object-rotate-right-symbolic",
        &Action::RotateClockwise.detailed_name(),
        "Rotate right",
    );
    photo_controls.append(&rotate_ccw);
    photo_controls.append(&rotate_cw);
    let markup_btn = bar_button(
        "kina-document-edit-symbolic",
        &Action::Markup.detailed_name(),
        "Quick Markup",
    );
    photo_controls.append(&markup_btn);
    // Save appears only once an editable image has a pending rotation;
    // an inert floppy icon reads as a broken control (FR-5.4).
    let save_btn = bar_button(
        "kina-document-save-symbolic",
        &Action::Save.detailed_name(),
        "Save rotation to file",
    );
    save_btn.set_visible(false);
    photo_controls.append(&save_btn);
    photo_controls.set_visible(false);
    (photo_controls, markup_btn, save_btn)
}

/// Focused Quick Markup toolbar that replaces normal controls while drawing.
fn build_markup_controls() -> (gtk::Box, gtk::ToggleButton, gtk::ToggleButton) {
    let markup_controls = gtk::Box::new(gtk::Orientation::Vertical, 4);
    markup_controls.add_css_class("markup-controls");
    let markup_tools = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    markup_tools.set_halign(gtk::Align::Center);
    let markup_decisions = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    markup_decisions.set_halign(gtk::Align::Center);
    let markup_box_btn = gtk::ToggleButton::with_label("Box");
    markup_box_btn.set_action_name(Some(&Action::MarkupBox.detailed_name()));
    markup_box_btn.set_tooltip_text(Some("Draw a box (B)"));
    markup_box_btn.add_css_class("flat");
    markup_box_btn.set_active(true);
    let markup_arrow_btn = gtk::ToggleButton::with_label("Arrow");
    markup_arrow_btn.set_group(Some(&markup_box_btn));
    markup_arrow_btn.set_action_name(Some(&Action::MarkupArrow.detailed_name()));
    markup_arrow_btn.set_tooltip_text(Some("Draw an arrow (Shift+A)"));
    markup_arrow_btn.add_css_class("flat");
    markup_tools.append(&markup_box_btn);
    markup_tools.append(&markup_arrow_btn);
    markup_tools.append(&bar_button(
        "kina-edit-undo-symbolic",
        &Action::Undo.detailed_name(),
        "Undo last annotation (Ctrl+Z)",
    ));
    markup_decisions.append(&bar_button(
        "kina-edit-clear-all-symbolic",
        &Action::MarkupClear.detailed_name(),
        "Clear all annotations; Ctrl+Z restores them (C)",
    ));
    markup_decisions.append(&bar_button(
        "kina-window-close-symbolic",
        &Action::Markup.detailed_name(),
        "Cancel Quick Markup (A or Escape)",
    ));
    let copy_markup_btn = bar_button(
        "kina-edit-copy-symbolic",
        &Action::MarkupCopy.detailed_name(),
        "Copy annotated image (Ctrl+C)",
    );
    copy_markup_btn.remove_css_class("flat");
    copy_markup_btn.add_css_class("markup-copy");
    markup_decisions.append(&copy_markup_btn);
    markup_controls.append(&markup_tools);
    markup_controls.append(&markup_decisions);
    markup_controls.set_visible(false);
    (markup_controls, markup_box_btn, markup_arrow_btn)
}

/// Transient bottom toast with an undo action (FR-5.2).
fn build_toast() -> (gtk::Revealer, gtk::Label, gtk::Button) {
    let toast_label = gtk::Label::new(None);
    let toast_undo = gtk::Button::with_label("Undo");
    toast_undo.set_action_name(Some(&Action::Undo.detailed_name()));
    let toast_box = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    toast_box.add_css_class("toast");
    toast_box.append(&toast_label);
    toast_box.append(&toast_undo);
    let toast_revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .margin_bottom(56)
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

fn apply_css(background: &str) {
    let css = format!(
        r#"
        window {{ background-color: {background}; }}
        .chrome {{ transition: opacity 200ms ease; opacity: 1; }}
        .chrome.invisible {{ opacity: 0; }}
        .osd-surface, .osd-btn {{ background-color: rgba(0, 0, 0, 0.62);
            color: #eeeeee; border-radius: 9px; }}
        .osd-btn:hover {{ background-color: rgba(0, 0, 0, 0.78); }}
        .info-bar {{ padding: 7px 11px; margin: 12px; }}
        .info-bar .position {{ opacity: 0.68; }}
        .window-controls {{ padding: 2px; margin: 12px; }}
        .window-controls button, .osd-bar button, .osd-bar menubutton > button {{
            min-width: 36px; min-height: 36px; padding: 0; border-radius: 7px;
            color: #eeeeee; background-color: transparent;
            background-image: none; border: none; box-shadow: none; }}
        .window-controls image, .osd-bar image, .osd-btn image {{
            -gtk-icon-size: 16px; }}
        .window-controls button:hover, .osd-bar button:hover,
        .osd-bar menubutton > button:hover {{
            background-color: rgba(255, 255, 255, 0.14); }}
        .window-controls button:active, .osd-bar button:active,
        .osd-bar menubutton > button:active, .osd-btn:active {{
            background-color: rgba(255, 255, 255, 0.24); }}
        .window-controls button:focus-visible, .osd-bar button:focus-visible,
        .osd-bar menubutton > button:focus-visible, .osd-btn:focus-visible {{
            outline: 2px solid #eeeeee; outline-offset: -3px; }}
        .window-controls button:disabled, .osd-bar button:disabled,
        .osd-bar menubutton > button:disabled, .osd-btn:disabled {{
            color: rgba(238, 238, 238, 0.38); }}
        .indicator {{ transition: opacity 200ms ease; opacity: 1;
            background-color: rgba(0, 0, 0, 0.55); color: #eeeeee;
            padding: 4px 12px; margin: 12px; border-radius: 6px; }}
        .indicator.invisible {{ opacity: 0; }}
        .osd-btn {{ min-width: 36px; min-height: 36px; padding: 0;
            background-image: none; border: none; box-shadow: none; }}
        .osd-bar {{ padding: 4px 6px; margin: 12px; }}
        .markup-controls button:checked {{ background-color: rgba(255, 255, 255, 0.22); }}
        .osd-bar .markup-copy {{ background-color: rgba(255, 255, 255, 0.16); }}
        .osd-bar separator {{ min-width: 1px; margin: 5px 2px;
            background-color: rgba(255, 255, 255, 0.2); }}
        .toast {{ background-color: rgba(25, 25, 25, 0.92); color: #eeeeee;
            padding: 8px 14px; border-radius: 8px; }}
        .status {{ color: #999999; font-size: 1.1em; }}
        .status-actions button {{ background-color: rgba(25, 25, 25, 0.92);
            color: #eeeeee; border-radius: 7px; }}
        .status-actions button:hover {{ background-color: rgba(55, 55, 55, 0.96); }}
        .help {{ background-color: rgba(0, 0, 0, 0.85); color: #dddddd;
            padding: 18px 24px; border-radius: 10px; }}
        "#
    );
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

/// Both menus share command models and dynamic sections, while right-click
/// retains direct photo controls for use when the toolbar is hidden.
fn viewer_menu_models(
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

    let more = gio::Menu::new();
    more.append_section(None, &open);
    let groups = gio::Menu::new();
    groups.append_submenu(Some("File"), &file);
    groups.append_submenu(Some("View"), &view);
    groups.append_submenu(Some("Navigate"), &navigate);
    more.append_section(None, &groups);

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

    for menu in [&more, &context] {
        menu.append_section(None, audio);
        menu.append_section(None, subtitles);
        menu.append_section(None, &help);
    }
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
    fn still_image_more_menu_has_six_rows_and_one_level_of_typed_groups() {
        let markup = gio::Menu::new();
        rebuild_markup_context(&markup, true);
        let (more, context) = viewer_menu_models(&markup, &gio::Menu::new(), &gio::Menu::new());
        let rows = menu_rows(more.upcast_ref());
        assert_eq!(
            rows.iter().map(|row| row.0.as_str()).collect::<Vec<_>>(),
            [
                "Open File…",
                "Open Folder…",
                "File",
                "View",
                "Navigate",
                "Keyboard Shortcuts"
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
    fn both_menus_follow_shared_context_sections_across_media_changes() {
        let markup = gio::Menu::new();
        let audio_context = gio::Menu::new();
        let subtitle_context = gio::Menu::new();
        let (more, context) = viewer_menu_models(&markup, &audio_context, &subtitle_context);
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

            for menu in [&more, &context] {
                let rows = menu_rows(menu.upcast_ref());
                assert_eq!(
                    rows.iter().any(|row| row.0 == "Audio Track"),
                    video && tracks > 1
                );
                assert_eq!(rows.iter().any(|row| row.0 == "Subtitles"), video);
            }
            assert!(!menu_actions(more.upcast_ref()).contains(&Action::Markup.detailed_name()));
            assert_eq!(
                menu_actions(context.upcast_ref()).contains(&Action::Markup.detailed_name()),
                marking
            );
        }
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
