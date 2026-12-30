use super::*;

impl SettingsView {
    pub(super) fn set_navigation_memory(&mut self, memory: SettingsNavigationMemory) {
        self.navigation_memory = memory;
    }

    /// The display language for the frame being rendered.
    ///
    /// The snapshot answers as soon as it exists; before that the window renders the
    /// language it was opened with, so the first frame is already the user's. See
    /// [`SettingsWindowSeed`].
    pub(super) fn display_language(&self) -> SettingsLanguage {
        self.snapshot
            .as_ref()
            .map_or(self.seed.language, |snapshot| snapshot.resolved_language)
    }

    /// The appearance for the frame being rendered, with the same rule as
    /// [`Self::display_language`].
    pub(super) fn display_appearance_theme(&self) -> SettingsTheme {
        self.snapshot
            .as_ref()
            .map_or(self.seed.appearance_theme, |snapshot| {
                snapshot.appearance_theme
            })
    }

    pub(super) fn sync_component_theme(
        &mut self,
        theme: SettingsTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.applied_theme == Some(theme) {
            return;
        }
        apply_component_theme(theme, window, cx);
        self.applied_theme = Some(theme);
    }

    pub(super) fn sync_component_inputs(
        &mut self,
        snapshot: &SettingsSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.set_window_title(bongocat_i18n::text(
            snapshot.resolved_language.catalog_locale(),
            "navigation.settings.title",
        ));
        self.syncing_component_inputs = true;
        #[cfg(target_os = "windows")]
        self.window_background_color.update(cx, |picker, cx| {
            let rgb = self
                .window_background_debouncer
                .pending_value()
                .copied()
                .unwrap_or(snapshot.overlay.window_background_color);
            let color = super::window_mode::rgb_color(rgb);
            if picker.value() != Some(color) {
                picker.set_value(color, window, cx);
            }
        });
        self.language_select.update(cx, |select, cx| {
            select.set_items(
                SearchableVec::new(
                    SettingsLanguage::ALL
                        .into_iter()
                        .map(|language| {
                            crate::settings_language_display_name(
                                language,
                                snapshot.resolved_language,
                            )
                        })
                        .collect::<Vec<_>>(),
                ),
                window,
                cx,
            );
            select.set_selected_value(
                &crate::settings_language_display_name(
                    snapshot.language,
                    snapshot.resolved_language,
                ),
                window,
                cx,
            )
        });
        self.theme_select.update(cx, |select, cx| {
            select.set_items(
                SearchableVec::new(theme_options(snapshot.resolved_language)),
                window,
                cx,
            );
            select.set_selected_value(
                &theme_display_name(snapshot.appearance_theme, snapshot.resolved_language),
                window,
                cx,
            )
        });
        self.logging_level_select.update(cx, |select, cx| {
            select.set_items(
                SearchableVec::new(logging_level_options(snapshot.resolved_language)),
                window,
                cx,
            );
            select.set_selected_value(
                &logging_level_display_name(snapshot.logging.level, snapshot.resolved_language),
                window,
                cx,
            )
        });
        self.random_behavior_mode_select.update(cx, |select, cx| {
            select.set_items(
                SearchableVec::new(random_behavior_mode_options(snapshot.resolved_language)),
                window,
                cx,
            );
            select.set_selected_value(
                &random_behavior_mode_display_name(
                    snapshot.random_behavior.mode,
                    snapshot.resolved_language,
                ),
                window,
                cx,
            )
        });
        for (state, select) in [
            (
                GamepadConnectionState::Connected,
                &self.gamepad_connected_model_select,
            ),
            (
                GamepadConnectionState::Disconnected,
                &self.gamepad_disconnected_model_select,
            ),
        ] {
            let configured = state.target(&snapshot.gamepad_auto_switch);
            let options =
                gamepad_auto_switch_choices(Some(snapshot), state, snapshot.resolved_language);
            // The list is rebuilt from the catalog, so the committed value has to
            // be looked up in the new list rather than carried over by position.
            let selected = options
                .iter()
                .find(|option| option.target == *configured)
                .cloned();
            select.update(cx, |select, cx| {
                select.set_items(SearchableVec::new(options), window, cx);
                if let Some(selected) = selected {
                    select.set_selected_value(&selected, window, cx);
                }
            });
        }
        {
            let options = window_tracking_target_options(
                &self.trackable_windows,
                &snapshot.window_tracking,
                snapshot.resolved_language,
            );
            let selected = options
                .iter()
                .find(|option| option.matches_settings(&snapshot.window_tracking))
                .cloned();
            self.window_tracking_target_select.update(cx, |select, cx| {
                select.set_items(SearchableVec::new(options), window, cx);
                if let Some(selected) = selected {
                    select.set_selected_value(&selected, window, cx);
                }
            });
        }
        self.window_tracking_anchor_select.update(cx, |select, cx| {
            select.set_items(
                SearchableVec::new(window_tracking_anchor_options(snapshot.resolved_language)),
                window,
                cx,
            );
            select.set_selected_value(
                &window_tracking_anchor_display_name(
                    snapshot.window_tracking.anchor,
                    snapshot.resolved_language,
                ),
                window,
                cx,
            )
        });
        self.syncing_component_inputs = false;
    }

    pub(super) fn new(
        client: SettingsClient,
        seed: SettingsWindowSeed,
        request_quit: Rc<dyn Fn(&mut App)>,
        request_update: SettingsWindowRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        #[cfg(target_os = "windows")]
        let window_background_color = cx.new(|cx| {
            gpui_kit::component::color_picker::ColorPickerState::new(window, cx)
                .default_value(super::window_mode::rgb_color([0, 255, 0]))
        });
        #[cfg(target_os = "windows")]
        cx.subscribe_in(
            &window_background_color,
            window,
            |view, _, event: &gpui_kit::component::color_picker::ColorPickerEvent, _, cx| {
                let gpui_kit::component::color_picker::ColorPickerEvent::Change(Some(color)) =
                    event
                else {
                    return;
                };
                view.set_window_background_color(*color, cx);
            },
        )
        .detach();
        // Every component built here is seeded with the window's language for the same
        // reason as the frame itself: they are constructed before the first snapshot
        // exists, and a component built in the default language would be replaced —
        // visibly — by the values the first snapshot carries.
        let language_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(
                    SettingsLanguage::ALL
                        .into_iter()
                        .map(|language| {
                            crate::settings_language_display_name(language, seed.language)
                        })
                        .collect::<Vec<_>>(),
                ),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let theme_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(theme_options(seed.language)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let logging_level_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(logging_level_options(seed.language)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        // The mode dropdown opens on the first catalogue entry, which is the
        // product default: a fresh configuration has never had its mode chosen,
        // so the first frame already shows the state the configuration is in.
        let random_behavior_mode_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(random_behavior_mode_options(seed.language)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        // Both gamepad auto switch dropdowns open on their "last used" choice,
        // which is the configured default: the first frame already shows the
        // state a fresh configuration is in.
        let gamepad_connected_model_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(gamepad_auto_switch_options(
                    &[],
                    GamepadConnectionState::Connected,
                    None,
                    seed.language,
                )),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let gamepad_disconnected_model_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(gamepad_auto_switch_options(
                    &[],
                    GamepadConnectionState::Disconnected,
                    None,
                    seed.language,
                )),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let window_tracking_target_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(window_tracking_target_options(
                    &[],
                    &SettingsWindowTracking::default(),
                    seed.language,
                )),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let window_tracking_anchor_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(window_tracking_anchor_options(seed.language)),
                Some(IndexPath::new(5)),
                window,
                cx,
            )
        });
        cx.subscribe(
            &language_select,
            |view, _, event: &SelectEvent<SearchableVec<&'static str>>, cx| {
                if view.syncing_component_inputs {
                    return;
                }
                let display_language = view.display_language();
                if let SelectEvent::Confirm(Some(name)) = event
                    && let Some(language) =
                        crate::settings_language_from_display_name(name, display_language)
                {
                    view.set_language(language, cx);
                }
            },
        )
        .detach();
        cx.subscribe(
            &theme_select,
            |view, _, event: &SelectEvent<SearchableVec<&'static str>>, cx| {
                if view.syncing_component_inputs {
                    return;
                }
                let display_language = view.display_language();
                if let SelectEvent::Confirm(Some(name)) = event
                    && let Some(theme) = theme_from_display_name(name, display_language)
                {
                    view.set_appearance_theme(theme, cx);
                }
            },
        )
        .detach();
        cx.subscribe(
            &logging_level_select,
            |view, _, event: &SelectEvent<SearchableVec<&'static str>>, cx| {
                if view.syncing_component_inputs {
                    return;
                }
                let display_language = view.display_language();
                if let SelectEvent::Confirm(Some(name)) = event
                    && let Some(level) = logging_level_from_display_name(name, display_language)
                {
                    view.set_logging_level(level, cx);
                }
            },
        )
        .detach();
        cx.subscribe(
            &random_behavior_mode_select,
            |view, _, event: &SelectEvent<SearchableVec<&'static str>>, cx| {
                if view.syncing_component_inputs {
                    return;
                }
                let display_language = view.display_language();
                if let SelectEvent::Confirm(Some(name)) = event
                    && let Some(mode) =
                        random_behavior_mode_from_display_name(name, display_language)
                {
                    view.set_random_behavior_mode(mode, cx);
                }
            },
        )
        .detach();
        for (state, select) in [
            (
                GamepadConnectionState::Connected,
                &gamepad_connected_model_select,
            ),
            (
                GamepadConnectionState::Disconnected,
                &gamepad_disconnected_model_select,
            ),
        ] {
            cx.subscribe(
                select,
                move |view, _, event: &SelectEvent<SearchableVec<GamepadModelChoice>>, cx| {
                    if view.syncing_component_inputs {
                        return;
                    }
                    if let SelectEvent::Confirm(Some(choice)) = event {
                        view.set_gamepad_auto_switch_model(state, choice.target.clone(), cx);
                    }
                },
            )
            .detach();
        }
        cx.subscribe(
            &window_tracking_target_select,
            |view, _, event: &SelectEvent<SearchableVec<TrackedWindowChoice>>, cx| {
                if view.syncing_component_inputs {
                    return;
                }
                if let SelectEvent::Confirm(Some(choice)) = event
                    && let Some(snapshot) = view.snapshot.as_ref()
                {
                    let mut settings = snapshot.window_tracking.clone();
                    apply_tracked_window_choice(&mut settings, choice);
                    view.set_window_tracking(settings, cx);
                }
            },
        )
        .detach();
        cx.subscribe(
            &window_tracking_anchor_select,
            |view, _, event: &SelectEvent<SearchableVec<&'static str>>, cx| {
                if view.syncing_component_inputs {
                    return;
                }
                let display_language = view.display_language();
                if let SelectEvent::Confirm(Some(name)) = event
                    && let Some(anchor) =
                        window_tracking_anchor_from_display_name(name, display_language)
                    && let Some(snapshot) = view.snapshot.as_ref()
                {
                    let mut settings = snapshot.window_tracking.clone();
                    settings.anchor = anchor;
                    settings.offset_x = 0;
                    settings.offset_y = 0;
                    view.set_window_tracking(settings, cx);
                }
            },
        )
        .detach();
        Self {
            #[cfg(target_os = "windows")]
            window_background_color,
            #[cfg(target_os = "windows")]
            window_background_debouncer: crate::SettingsPatchDebouncer::default(),
            #[cfg(target_os = "windows")]
            window_background_timer_generation: 0,
            client,
            seed,
            snapshot: None,
            pending: None,
            pending_notification: None,
            model_import_success_pending: false,
            model_import_failed_pending: false,
            about_copy_success_pending: false,
            model_import: ModelImportDraft::default(),
            model_drag: None,
            check_for_updates_interval_debouncer: crate::SettingsPatchDebouncer::default(),
            check_for_updates_interval_timer_generation: 0,
            overlay_scale_debouncer: crate::SettingsPatchDebouncer::default(),
            overlay_scale_timer_generation: 0,
            overlay_opacity_debouncer: crate::SettingsPatchDebouncer::default(),
            overlay_opacity_timer_generation: 0,
            overlay_corner_radius_debouncer: crate::SettingsPatchDebouncer::default(),
            overlay_corner_radius_timer_generation: 0,
            overlay_hover_hide_delay_debouncer: crate::SettingsPatchDebouncer::default(),
            overlay_hover_hide_delay_timer_generation: 0,
            overlay_idle_hide_delay_debouncer: crate::SettingsPatchDebouncer::default(),
            overlay_idle_hide_delay_timer_generation: 0,
            gamepad_dead_zone_debouncer: crate::SettingsPatchDebouncer::default(),
            gamepad_dead_zone_timer_generation: 0,
            maximum_fps_debouncer: crate::SettingsPatchDebouncer::default(),
            maximum_fps_timer_generation: 0,
            random_behavior_debouncer: crate::SettingsPatchDebouncer::default(),
            random_behavior_timer_generation: 0,
            logging_settings_debouncer: crate::SettingsPatchDebouncer::default(),
            logging_settings_timer_generation: 0,
            flush_pending_requested: false,
            quit_after_flush: false,
            model_delete_confirmation: None,
            model_row_focus: BTreeMap::new(),
            model_edit: None,
            behavior_name: None,
            model_catalog_error_reported: false,
            shortcut_capture: None,
            shortcut_capture_blur_subscription: None,
            shortcut_row_focus: BTreeMap::new(),
            shortcut_rows: BTreeMap::new(),
            shortcut_play_focus: BTreeMap::new(),
            shortcut_clear_focus: BTreeMap::new(),
            hold_modifier_recording: false,
            hold_modifier_recorder_focus: cx.focus_handle(),
            hold_modifier_clear_focus: cx.focus_handle(),
            hold_modifier_blur_subscription: None,
            hold_modifier_recording_generation: 0,
            plugin_host: PluginHost::default(),
            plugin_settings: None,
            window_hidden: true,
            navigation_memory: SettingsNavigationMemory::default(),
            applied_theme: None,
            language_select,
            theme_select,
            logging_level_select,
            random_behavior_mode_select,
            gamepad_connected_model_select,
            gamepad_disconnected_model_select,
            trackable_windows: Vec::new(),
            window_tracking_target_select,
            window_tracking_anchor_select,
            request_quit,
            request_update,
            overlay_focus: cx.focus_handle().tab_index(10).tab_stop(true),
            import_card_focus: cx.focus_handle().tab_index(20).tab_stop(true),
            pending_model_reveal: BTreeSet::new(),
            completed_model_cover_captures: BTreeSet::new(),
            syncing_component_inputs: false,
        }
    }
}

pub(super) fn apply_tracked_window_choice(
    settings: &mut SettingsWindowTracking,
    choice: &TrackedWindowChoice,
) {
    if choice.window_id.is_none() && choice.owner_name.is_none() {
        settings.enabled = false;
    }
    settings.target_window_id = choice.window_id;
    settings.target_owner_name = choice.owner_name.clone();
    settings.target_window_title = choice.title.clone();
    settings.offset_x = 0;
    settings.offset_y = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selecting_none_in_settings_disables_window_tracking() {
        let mut settings = SettingsWindowTracking {
            enabled: true,
            target_window_id: Some(42),
            target_owner_name: Some("Safari".to_owned()),
            target_window_title: Some("GitHub".to_owned()),
            offset_x: 20,
            offset_y: -15,
            ..SettingsWindowTracking::default()
        };
        let none = TrackedWindowChoice::none(SettingsLanguage::English);
        apply_tracked_window_choice(&mut settings, &none);

        assert!(!settings.enabled);
        assert_eq!(settings.target_window_id, None);
        assert_eq!(settings.target_owner_name, None);
        assert_eq!(settings.target_window_title, None);
        assert_eq!((settings.offset_x, settings.offset_y), (0, 0));
    }
}
