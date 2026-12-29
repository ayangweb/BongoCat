use super::*;

/// The random-behavior patch both of its controls edit.
///
/// The mode and the interval are one persisted object, so a change to one of them
/// has to travel in the same typed command as a change to the other: two separate
/// commands would let a rapid mode-then-interval click commit the second write
/// from a snapshot the first write had already moved past, and the user's first
/// choice would be silently reverted. The control therefore starts from the value
/// still in flight when there is one, and the debouncer collapses the rest into a
/// single follow-up.
pub(super) fn random_behavior_settings_after_mode_change(
    persisted: SettingsRandomBehavior,
    pending: Option<SettingsRandomBehavior>,
    mode: SettingsRandomBehaviorMode,
) -> SettingsRandomBehavior {
    let mut settings = pending.unwrap_or(persisted);
    settings.mode = mode;
    settings
}

impl SettingsView {
    /// Attach this window to the running plugin service.
    ///
    /// The service outlives the window, so a window that opens attaches to what is
    /// already running rather than starting anything of its own. A window opened
    /// with no service attached shows the center's unavailable state, which is what
    /// a build without the plugin service looks like.
    pub(super) fn set_plugin_host(&mut self, host: PluginHost) {
        self.plugin_host = host;
    }

    /// Keep the plugin center's copy of the service's state current.
    ///
    /// The service owns the plugins and ticks them on its own thread; this is only
    /// how the page notices that a plugin's own view changed — a countdown's
    /// remaining time, a control it re-labelled. The poll stops while the window is
    /// hidden, exactly as the snapshot poll does: nothing it renders can be seen.
    pub(super) fn start_plugin_center_polling(&self, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        let host = self.plugin_host.clone();
        cx.spawn(async move |this, cx| {
            loop {
                executor.timer(Duration::from_millis(200)).await;
                let visible = match this.update(cx, |view, _| !view.window_hidden()) {
                    Ok(visible) => visible,
                    Err(_) => break,
                };
                if !visible || !host.is_available() {
                    continue;
                }
                let poll = host.clone();
                let changed = executor
                    .spawn(async move {
                        let before = poll.snapshot();
                        poll.refresh();
                        poll.snapshot() != before || poll.has_failures()
                    })
                    .await;
                if changed && this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn update_plugin_host(
        &self,
        operation: impl FnOnce(PluginHost) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let executor = cx.background_executor().clone();
        let host = self.plugin_host.clone();
        cx.spawn(async move |this, cx| {
            executor
                .spawn(async move {
                    operation(host);
                })
                .await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub(super) fn preview_plugin(
        &mut self,
        plugin: &str,
        key: &str,
        value: &str,
        hovered: bool,
        lifetime: std::sync::Weak<()>,
        cx: &mut Context<Self>,
    ) {
        if self
            .plugin_host
            .queue_preview(plugin, key, value, hovered, lifetime)
        {
            self.update_plugin_host(move |host| host.drain_previews(), cx);
        }
    }

    /// Keep the rendered snapshot current while the window is on screen.
    ///
    /// The window is created for each open and destroyed on close. The poll still
    /// stops while it is being prepared or closed: nothing it renders can be seen,
    /// the runtime keeps running, and a newly created window refreshes before it is
    /// shown. Without this a window waiting for its first snapshot could ask the
    /// service for a full snapshot — model catalog scan included — while invisible.
    ///
    /// The poll probes the revision before it asks for a snapshot. Building a
    /// snapshot walks the model store on disk, so a window left open would
    /// otherwise pay a directory scan every second to render a value that did not
    /// move. Everything that advances the revision is observed by the probe
    /// itself, so a snapshot is requested exactly when one would have changed.
    pub(super) fn start_snapshot_polling(&self, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let mut last_revision: Option<u64> = None;
            loop {
                executor.timer(Duration::from_secs(1)).await;
                let visible = match this.update(cx, |view, _| !view.window_hidden()) {
                    Ok(visible) => visible,
                    Err(_) => break,
                };
                // A revision observed while the window cannot render it is not
                // consumed: the next visible tick still has to fetch it.
                if !visible {
                    continue;
                }
                let Ok(revision) = client.read_snapshot_revision().await else {
                    continue;
                };
                if last_revision == Some(revision) {
                    continue;
                }
                // Only a refresh that was actually issued consumes the revision,
                // so a poll suppressed by an in-flight operation or a model
                // import still refreshes once that operation finishes.
                let issued = match this.update(cx, |view, cx| {
                    if view.window_hidden() || view.refresh_is_disabled() {
                        return false;
                    }
                    view.refresh(cx);
                    true
                }) {
                    Ok(issued) => issued,
                    Err(_) => break,
                };
                if issued {
                    last_revision = Some(revision);
                }
            }
        })
        .detach();
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refresh_is_disabled() {
            return;
        }
        self.start_request(PendingOperation::Refresh, None, cx);
    }

    pub(super) fn refresh_is_disabled(&self) -> bool {
        matches!(self.pending, Some(PendingOperation::Refresh))
            || self.model_import.is_running()
            || self.model_import.is_picker_open()
    }

    pub(super) fn set_language(&mut self, language: SettingsLanguage, cx: &mut Context<Self>) {
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        if self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.language == language)
        {
            return;
        }
        self.start_request(
            PendingOperation::Language,
            Some(SettingValue::Language {
                expected_config_revision,
                language,
            }),
            cx,
        );
    }

    pub(super) fn set_appearance_theme(&mut self, theme: SettingsTheme, cx: &mut Context<Self>) {
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        if self
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot.appearance_theme)
            == Some(theme)
        {
            return;
        }
        apply_optimistic_component_theme(theme, cx);
        self.start_request(
            PendingOperation::AppearanceTheme,
            Some(SettingValue::AppearanceTheme {
                expected_config_revision,
                theme,
            }),
            cx,
        );
    }

    pub(super) fn set_overlay_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        self.start_request(
            PendingOperation::OverlayVisibility,
            Some(SettingValue::OverlayVisible {
                expected_config_revision,
                visible,
            }),
            cx,
        );
    }

    pub(super) fn set_status_icon_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        if self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.status_icon_visible == visible)
        {
            return;
        }
        self.start_request(
            PendingOperation::StatusIconVisibility,
            Some(SettingValue::StatusIconVisible {
                expected_config_revision,
                visible,
            }),
            cx,
        );
    }

    #[cfg(target_os = "windows")]
    pub(super) fn set_taskbar_icon_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if window_mode_active(self.snapshot.as_ref().map(|s| s.overlay)) {
            return;
        }
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        if self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.taskbar_icon_visible == visible)
        {
            return;
        }
        self.start_request(
            PendingOperation::TaskbarIconVisibility,
            Some(SettingValue::TaskbarIconVisible {
                expected_config_revision,
                visible,
            }),
            cx,
        );
    }

    #[cfg(target_os = "macos")]
    pub(super) fn set_dock_icon_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        if self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.dock_icon_visible == visible)
        {
            return;
        }
        self.start_request(
            PendingOperation::DockIconVisibility,
            Some(SettingValue::DockIconVisible {
                expected_config_revision,
                visible,
            }),
            cx,
        );
    }

    pub(super) fn set_check_for_updates_automatically(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if self.editing_blocked(self.snapshot.as_ref()) {
            return;
        }
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        if self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.check_for_updates_automatically == enabled)
        {
            return;
        }
        if !enabled {
            // A value still waiting in the debounce window belongs to the old
            // enabled schedule. Do not let it race the switch-off command and
            // resurrect an edit after automatic checks have been disabled.
            self.check_for_updates_interval_debouncer.discard_pending();
            self.check_for_updates_interval_timer_generation = self
                .check_for_updates_interval_timer_generation
                .saturating_add(1);
        }
        self.start_request(
            PendingOperation::AutomaticUpdateCheck,
            Some(SettingValue::CheckForUpdatesAutomatically {
                expected_config_revision,
                enabled,
            }),
            cx,
        );
    }

    pub(super) fn set_check_for_updates_interval_hours(
        &mut self,
        raw: f64,
        cx: &mut Context<Self>,
    ) {
        if self.editing_blocked(self.snapshot.as_ref()) {
            return;
        }
        let value = normalize_check_for_updates_interval_hours(raw);
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if !snapshot.check_for_updates_automatically
            || snapshot.check_for_updates_interval_hours == value
        {
            return;
        }
        let expected_config_revision = snapshot.config_revision;
        let should_send = self
            .check_for_updates_interval_debouncer
            .observe(value, Instant::now())
            .filter(|_| self.pending.is_none())
            .and_then(|interval_hours| {
                expected_config_revision.map(|expected_config_revision| {
                    self.start_request(
                        PendingOperation::CheckForUpdatesIntervalHours,
                        Some(SettingValue::CheckForUpdatesIntervalHours {
                            expected_config_revision,
                            interval_hours,
                        }),
                        cx,
                    );
                })
            })
            .is_some();
        if !should_send {
            self.schedule_check_for_updates_interval_flush(cx);
        }
    }

    pub(super) fn set_logging_level(&mut self, level: SettingsLogLevel, cx: &mut Context<Self>) {
        let Some((persisted, _)) = self
            .snapshot
            .as_ref()
            .map(|snapshot| (snapshot.logging, snapshot.config_revision))
        else {
            return;
        };
        let mut settings = self
            .logging_settings_debouncer
            .pending_value()
            .copied()
            .unwrap_or(persisted);
        settings.level = level;
        self.queue_logging_settings(settings, cx);
    }

    pub(super) fn set_logging_retention_days_value(&mut self, raw: f64, cx: &mut Context<Self>) {
        if self.model_import.is_running() {
            return;
        }
        let Some((persisted, _)) = self
            .snapshot
            .as_ref()
            .map(|snapshot| (snapshot.logging, snapshot.config_revision))
        else {
            return;
        };
        let mut settings = self
            .logging_settings_debouncer
            .pending_value()
            .copied()
            .unwrap_or(persisted);
        settings.retention_days = normalize_logging_retention_days(raw);
        self.queue_logging_settings(settings, cx);
    }

    fn queue_logging_settings(&mut self, settings: SettingsLogging, cx: &mut Context<Self>) {
        let Some((persisted, expected_config_revision)) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| Some((snapshot.logging, snapshot.config_revision?)))
        else {
            return;
        };
        if settings == persisted && self.pending != Some(PendingOperation::LoggingSettings) {
            self.logging_settings_debouncer.discard_pending();
            return;
        }
        let should_send = self
            .logging_settings_debouncer
            .observe(settings, Instant::now())
            .filter(|_| self.pending.is_none())
            .map(|settings| {
                self.start_request(
                    PendingOperation::LoggingSettings,
                    Some(SettingValue::LoggingSettings {
                        expected_config_revision,
                        settings,
                    }),
                    cx,
                );
            })
            .is_some();
        if !should_send {
            self.schedule_logging_settings_flush(cx);
        }
    }

    /// Turn the gamepad-connection model switch on or off.
    ///
    /// Only the gate moves. Both targets are kept exactly as the user left them,
    /// which is the unified gate rule: switching a feature off never rewrites what
    /// it controls.
    pub(super) fn set_gamepad_auto_switch_enabled(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if snapshot.gamepad_auto_switch.enabled == enabled {
            return;
        }
        let Some(expected_config_revision) = snapshot.config_revision else {
            return;
        };
        self.start_request(
            PendingOperation::GamepadAutoSwitch,
            Some(SettingValue::GamepadAutoSwitch {
                expected_config_revision,
                settings: SettingsGamepadAutoSwitch {
                    enabled,
                    ..snapshot.gamepad_auto_switch.clone()
                },
            }),
            cx,
        );
    }

    /// Point one connection state at a model, or back at "the last model used".
    pub(super) fn set_gamepad_auto_switch_model(
        &mut self,
        state: GamepadConnectionState,
        model: Option<SettingsModelKey>,
        cx: &mut Context<Self>,
    ) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if *state.target(&snapshot.gamepad_auto_switch) == model {
            return;
        }
        let Some(expected_config_revision) = snapshot.config_revision else {
            return;
        };
        let mut settings = snapshot.gamepad_auto_switch.clone();
        match state {
            GamepadConnectionState::Connected => settings.connected_model = model,
            GamepadConnectionState::Disconnected => settings.disconnected_model = model,
        }
        self.start_request(
            PendingOperation::GamepadAutoSwitch,
            Some(SettingValue::GamepadAutoSwitch {
                expected_config_revision,
                settings,
            }),
            cx,
        );
    }

    pub(super) fn set_overlay_settings(
        &mut self,
        settings: SettingsOverlay,
        cx: &mut Context<Self>,
    ) {
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        self.start_request(
            PendingOperation::OverlaySettings,
            Some(SettingValue::OverlaySettings {
                expected_config_revision,
                settings,
            }),
            cx,
        );
    }

    pub(super) fn set_window_tracking(
        &mut self,
        settings: SettingsWindowTracking,
        cx: &mut Context<Self>,
    ) {
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        if self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.window_tracking == settings)
        {
            return;
        }
        self.start_request(
            PendingOperation::WindowTracking,
            Some(SettingValue::WindowTracking {
                expected_config_revision,
                settings,
            }),
            cx,
        );
    }

    pub(super) fn refresh_trackable_windows(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let Ok(windows) = client.list_trackable_windows().await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                if view.trackable_windows != windows {
                    view.trackable_windows = windows;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn set_overlay_scale_value(&mut self, raw: f64, cx: &mut Context<Self>) {
        if self.model_import.is_running() {
            return;
        }
        let value = raw.round().clamp(25.0, 400.0) as u16;
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if snapshot.overlay.scale_percent == value {
            return;
        }
        let expected_config_revision = snapshot.config_revision;
        let current_overlay = snapshot.overlay;
        let should_send = self
            .overlay_scale_debouncer
            .observe(value, Instant::now())
            .filter(|_| self.pending.is_none())
            .and_then(|scale_percent| {
                expected_config_revision.map(|expected_config_revision| {
                    let mut settings = current_overlay;
                    settings.scale_percent = scale_percent;
                    self.start_request(
                        PendingOperation::OverlayScale,
                        Some(SettingValue::OverlayScale {
                            expected_config_revision,
                            scale_percent,
                            settings,
                        }),
                        cx,
                    );
                })
            })
            .is_some();
        if !should_send {
            self.schedule_overlay_scale_flush(cx);
        }
    }

    pub(super) fn set_overlay_opacity_value(&mut self, raw: f64, cx: &mut Context<Self>) {
        if window_mode_active(self.snapshot.as_ref().map(|s| s.overlay)) {
            return;
        }
        if self.model_import.is_running() {
            return;
        }
        let value = raw.round().clamp(1.0, 100.0) as u8;
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if snapshot.overlay.opacity_percent == value {
            return;
        }
        let expected_config_revision = snapshot.config_revision;
        let current_overlay = snapshot.overlay;
        let should_send = self
            .overlay_opacity_debouncer
            .observe(value, Instant::now())
            .filter(|_| self.pending.is_none())
            .and_then(|opacity_percent| {
                expected_config_revision.map(|expected_config_revision| {
                    let mut settings = current_overlay;
                    settings.opacity_percent = opacity_percent;
                    self.start_request(
                        PendingOperation::OverlayOpacity,
                        Some(SettingValue::OverlayOpacity {
                            expected_config_revision,
                            opacity_percent,
                            settings,
                        }),
                        cx,
                    );
                })
            })
            .is_some();
        if !should_send {
            self.schedule_overlay_opacity_flush(cx);
        }
    }

    /// Apply a corner radius typed or stepped in the overlay settings page.
    ///
    /// The legacy window rounding was a percentage of the window box, so the
    /// value is clamped to the range the configuration accepts: `0` keeps square
    /// corners and `50` is the full inscribed ellipse.
    pub(super) fn set_overlay_corner_radius_value(&mut self, raw: f64, cx: &mut Context<Self>) {
        if window_mode_active(self.snapshot.as_ref().map(|s| s.overlay)) {
            return;
        }
        if self.model_import.is_running() {
            return;
        }
        let value = raw.round().clamp(0.0, 50.0) as u8;
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if snapshot.overlay.corner_radius_percent == value {
            return;
        }
        let expected_config_revision = snapshot.config_revision;
        let current_overlay = snapshot.overlay;
        let should_send = self
            .overlay_corner_radius_debouncer
            .observe(value, Instant::now())
            .filter(|_| self.pending.is_none())
            .and_then(|corner_radius_percent| {
                expected_config_revision.map(|expected_config_revision| {
                    let mut settings = current_overlay;
                    settings.corner_radius_percent = corner_radius_percent;
                    self.start_request(
                        PendingOperation::OverlayCornerRadius,
                        Some(SettingValue::OverlayCornerRadius {
                            expected_config_revision,
                            corner_radius_percent,
                            settings,
                        }),
                        cx,
                    );
                })
            })
            .is_some();
        if !should_send {
            self.schedule_overlay_corner_radius_flush(cx);
        }
    }

    /// Apply a hover-hide delay typed or stepped in the overlay settings page.
    ///
    /// The delay is the time the pointer has to rest on the overlay before it
    /// hides, so the value is clamped to the range the configuration accepts:
    /// `0` hides as soon as the pointer enters, and the upper bound is the
    /// shared `hide_on_pointer_hover_delay_seconds` limit rather than a
    /// UI-local number. The field is whole-second valued, so a fractional entry
    /// is rounded before it is compared with the current configuration.
    pub(super) fn set_overlay_hover_hide_delay_value(&mut self, raw: f64, cx: &mut Context<Self>) {
        if window_mode_active(self.snapshot.as_ref().map(|s| s.overlay)) {
            return;
        }
        if self.model_import.is_running() {
            return;
        }
        let value = raw.round().clamp(
            0.0,
            f64::from(bongocat_config::MAXIMUM_HIDE_ON_POINTER_HOVER_DELAY_SECONDS),
        ) as u32;
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if snapshot.overlay.hide_on_pointer_hover_delay_seconds == value {
            return;
        }
        let expected_config_revision = snapshot.config_revision;
        let current_overlay = snapshot.overlay;
        let should_send = self
            .overlay_hover_hide_delay_debouncer
            .observe(value, Instant::now())
            .filter(|_| self.pending.is_none())
            .and_then(|hide_on_pointer_hover_delay_seconds| {
                expected_config_revision.map(|expected_config_revision| {
                    let mut settings = current_overlay;
                    settings.hide_on_pointer_hover_delay_seconds =
                        hide_on_pointer_hover_delay_seconds;
                    self.start_request(
                        PendingOperation::OverlayHoverHideDelay,
                        Some(SettingValue::OverlayHoverHideDelay {
                            expected_config_revision,
                            hide_on_pointer_hover_delay_seconds,
                            settings,
                        }),
                        cx,
                    );
                })
            })
            .is_some();
        if !should_send {
            self.schedule_overlay_hover_hide_delay_flush(cx);
        }
    }

    /// Apply an idle-hide delay typed or stepped in the overlay settings page.
    ///
    /// The delay is how long the mouse, keyboard and gamepad may stay
    /// untouched before the overlay fades out, so the value is clamped to the
    /// range the configuration accepts: `0` hides as soon as input stops, and
    /// the upper bound is the shared `hide_on_idle_delay_seconds` limit rather
    /// than a UI-local number. The field is whole-second valued, so a
    /// fractional entry is rounded before it is compared with the current
    /// configuration.
    pub(super) fn set_overlay_idle_hide_delay_value(&mut self, raw: f64, cx: &mut Context<Self>) {
        if window_mode_active(self.snapshot.as_ref().map(|s| s.overlay)) {
            return;
        }
        if self.model_import.is_running() {
            return;
        }
        let value = raw.round().clamp(
            0.0,
            f64::from(bongocat_config::MAXIMUM_HIDE_ON_IDLE_DELAY_SECONDS),
        ) as u32;
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if snapshot.overlay.hide_on_idle_delay_seconds == value {
            return;
        }
        let expected_config_revision = snapshot.config_revision;
        let current_overlay = snapshot.overlay;
        let should_send = self
            .overlay_idle_hide_delay_debouncer
            .observe(value, Instant::now())
            .filter(|_| self.pending.is_none())
            .and_then(|hide_on_idle_delay_seconds| {
                expected_config_revision.map(|expected_config_revision| {
                    let mut settings = current_overlay;
                    settings.hide_on_idle_delay_seconds = hide_on_idle_delay_seconds;
                    self.start_request(
                        PendingOperation::OverlayIdleHideDelay,
                        Some(SettingValue::OverlayIdleHideDelay {
                            expected_config_revision,
                            hide_on_idle_delay_seconds,
                            settings,
                        }),
                        cx,
                    );
                })
            })
            .is_some();
        if !should_send {
            self.schedule_overlay_idle_hide_delay_flush(cx);
        }
    }

    pub(super) fn set_motion_audio_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        self.start_request(
            PendingOperation::MotionAudio,
            Some(SettingValue::MotionAudioEnabled {
                expected_config_revision,
                enabled,
            }),
            cx,
        );
    }

    /// Whether a model returns to the expression the user last chose for it.
    ///
    /// Sent without a debounce, like the other switches: one click is one write.
    /// The remembered expressions themselves are never edited here, so there is
    /// nothing to keep in step with the switch.
    pub(super) fn set_remember_last_expression(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        self.start_request(
            PendingOperation::RememberLastExpression,
            Some(SettingValue::RememberLastExpression {
                expected_config_revision,
                enabled,
            }),
            cx,
        );
    }

    /// Whether triggering the expression already showing turns it off.
    ///
    /// Sent without a debounce, like the other switches: one click is one write.
    /// It is a switch of its own rather than a detail of the remembered-expression
    /// one above it, because the two answer different questions — where a model
    /// starts, and what a repeat trigger does while it is already wearing a face.
    pub(super) fn set_toggle_repeated_expression(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        self.start_request(
            PendingOperation::ToggleRepeatedExpression,
            Some(SettingValue::ToggleRepeatedExpression {
                expected_config_revision,
                enabled,
            }),
            cx,
        );
    }

    pub(super) fn set_allow_motion_overlap(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        self.start_request(
            PendingOperation::AllowMotionOverlap,
            Some(SettingValue::AllowMotionOverlap {
                expected_config_revision,
                enabled,
            }),
            cx,
        );
    }

    /// Whether the application command bindings reach the platform table.
    ///
    /// The Shortcuts page renders this gate as "disable window shortcuts", so
    /// the row calls this with the configuration truth: `enabled` is what the
    /// config stores, not what the switch shows.
    pub(super) fn set_command_shortcuts_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        if self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.command_shortcuts_enabled == enabled)
        {
            return;
        }
        self.start_request(
            PendingOperation::CommandShortcuts,
            Some(SettingValue::CommandShortcutsEnabled {
                expected_config_revision,
                enabled,
            }),
            cx,
        );
    }

    pub(super) fn set_behavior_shortcuts_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        if self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.behavior_shortcuts_enabled == enabled)
        {
            return;
        }
        self.start_request(
            PendingOperation::BehaviorShortcuts,
            Some(SettingValue::BehaviorShortcutsEnabled {
                expected_config_revision,
                enabled,
            }),
            cx,
        );
    }

    /// Change what the model plays on its own, including turning it off.
    ///
    /// This is the row that owns the gate, so unlike the interval below it the
    /// mutator stays reachable while the current mode is `Off` — otherwise the
    /// user could never turn the behavior back on.
    pub(super) fn set_random_behavior_mode(
        &mut self,
        mode: SettingsRandomBehaviorMode,
        cx: &mut Context<Self>,
    ) {
        if self.editing_blocked(self.snapshot.as_ref()) {
            return;
        }
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        let settings = random_behavior_settings_after_mode_change(
            snapshot.random_behavior,
            self.random_behavior_debouncer.pending_value().copied(),
            mode,
        );
        self.patch_random_behavior(settings, cx);
    }

    pub(super) fn set_random_behavior_interval_value(&mut self, raw: f64, cx: &mut Context<Self>) {
        if self.editing_blocked(self.snapshot.as_ref()) {
            return;
        }
        let value = raw.round().clamp(
            f64::from(bongocat_config::MINIMUM_RANDOM_BEHAVIOR_INTERVAL_SECONDS),
            f64::from(bongocat_config::MAXIMUM_RANDOM_BEHAVIOR_INTERVAL_SECONDS),
        ) as u32;
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        // The interval is inert while the mode is off, so the mutator refuses it
        // then — the reason the row renders disabled rather than accepting a value
        // nothing reads.
        if !snapshot.random_behavior.mode.is_active() {
            return;
        }
        let mut settings = self
            .random_behavior_debouncer
            .pending_value()
            .copied()
            .unwrap_or(snapshot.random_behavior);
        if settings.interval_seconds == value {
            return;
        }
        settings.interval_seconds = value;
        self.patch_random_behavior(settings, cx);
    }

    /// Hand one whole random-behavior patch to the service, or hold it for the
    /// debounce window.
    ///
    /// Both controls above end here so the in-flight guard, the debounce and the
    /// typed command are written once. A patch that matches what the snapshot
    /// already shows is dropped: the control has been re-confirmed, and re-sending
    /// it would move the configuration revision for no reason.
    fn patch_random_behavior(&mut self, settings: SettingsRandomBehavior, cx: &mut Context<Self>) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if settings == snapshot.random_behavior && self.pending.is_none() {
            self.random_behavior_debouncer.discard_pending();
            return;
        }
        let Some(expected_config_revision) = snapshot.config_revision else {
            return;
        };
        let should_send = self
            .random_behavior_debouncer
            .observe(settings, Instant::now())
            .filter(|_| self.pending.is_none())
            .is_some();
        if should_send {
            self.start_request(
                PendingOperation::RandomBehavior,
                Some(SettingValue::RandomBehaviorSettings {
                    expected_config_revision,
                    settings,
                }),
                cx,
            );
        } else {
            self.schedule_random_behavior_flush(cx);
        }
    }

    pub(super) fn set_maximum_fps_value(&mut self, raw: f64, cx: &mut Context<Self>) {
        if self.model_import.is_running() {
            return;
        }
        let value = raw.round().clamp(15.0, 240.0) as u16;
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if snapshot.maximum_fps == value {
            return;
        }
        let expected_config_revision = snapshot.config_revision;
        let should_send = self
            .maximum_fps_debouncer
            .observe(value, Instant::now())
            .filter(|_| self.pending.is_none())
            .and_then(|maximum_fps| {
                expected_config_revision.map(|expected_config_revision| {
                    self.start_request(
                        PendingOperation::MaximumFps,
                        Some(SettingValue::MaximumFps {
                            expected_config_revision,
                            maximum_fps,
                        }),
                        cx,
                    );
                })
            })
            .is_some();
        if !should_send {
            self.schedule_maximum_fps_flush(cx);
        }
    }

    pub(super) fn set_model_settings(
        &mut self,
        settings: SettingsModelSettings,
        cx: &mut Context<Self>,
    ) {
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        self.start_request(
            PendingOperation::ModelSettings,
            Some(SettingValue::ModelSettings {
                expected_config_revision,
                settings,
            }),
            cx,
        );
    }

    pub(super) fn set_cursor_settings(
        &mut self,
        settings: SettingsCursorSettings,
        cx: &mut Context<Self>,
    ) {
        let Some(expected_config_revision) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.config_revision)
        else {
            return;
        };
        self.start_request(
            PendingOperation::CursorSettings,
            Some(SettingValue::CursorSettings {
                expected_config_revision,
                settings,
            }),
            cx,
        );
    }

    pub(super) fn set_gamepad_dead_zone_value(
        &mut self,
        stick: bool,
        raw: f64,
        cx: &mut Context<Self>,
    ) {
        if self.model_import.is_running() {
            return;
        }
        let value = raw.round().clamp(0.0, 99.0) as u8;
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        let mut settings = snapshot.gamepad_axis_settings;
        let current = if stick {
            &mut settings.stick_dead_zone_percent
        } else {
            &mut settings.trigger_dead_zone_percent
        };
        if *current == value {
            return;
        }
        *current = value;
        let expected_config_revision = snapshot.config_revision;
        let should_send = self
            .gamepad_dead_zone_debouncer
            .observe(settings, Instant::now())
            .filter(|_| self.pending.is_none())
            .and_then(|settings| {
                expected_config_revision.map(|expected_config_revision| {
                    self.start_request(
                        PendingOperation::GamepadAxisSettings,
                        Some(SettingValue::GamepadAxisSettings {
                            expected_config_revision,
                            settings,
                        }),
                        cx,
                    );
                })
            })
            .is_some();
        if !should_send {
            self.schedule_gamepad_dead_zone_flush(cx);
        }
    }

    pub(super) fn set_startup_item_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.start_request(
            PendingOperation::StartupItem,
            Some(SettingValue::StartupItemEnabled(enabled)),
            cx,
        );
    }

    pub(super) fn shortcut_commands_available(&self) -> bool {
        self.pending.is_none()
            && !self.model_import.is_running()
            && self
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.config_revision.is_some())
    }
}
