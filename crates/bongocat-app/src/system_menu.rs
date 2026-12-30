//! The system tray menu: its items, their labels and what each one does.
//!
//! The labels are read from the settings snapshot rather than translated here, so
//! the menu and the settings window cannot disagree about the product's language.

use super::*;

pub(crate) fn system_menu_presentation(snapshot: &SettingsSnapshot) -> SystemMenuPresentation {
    // `catalog_locale` is the protocol's own answer to "which catalog does this
    // resolved language read from". Restating that mapping here is what left the
    // tray menu in English for every language other than Chinese.
    let locale = snapshot.resolved_language.catalog_locale();
    let text = |key| bongocat_i18n::text(locale, key).to_owned();
    SystemMenuPresentation {
        title: text("system_menu.title"),
        tooltip: text("system_menu.title"),
        open_settings: text("system_menu.open_settings"),
        model_window: text("navigation.model_window.title"),
        hide_overlay: text("settings.overlay.hide_model_window.label"),
        click_through: text("settings.overlay.click_through.label"),
        always_on_top: text("settings.overlay.always_on_top.label"),
        hide_on_pointer_hover: text("settings.overlay.hide_on_mouse_hover.label"),
        window_tracking: text("settings.overlay.window_tracking.title"),
        window_tracking_none: text("settings.overlay.window_tracking.target.none"),
        window_tracking_scale_with_window: text(
            "settings.overlay.window_tracking.scale_with_window.label",
        ),
        window_tracking_hide_when_unavailable: text(
            "settings.overlay.window_tracking.hide_when_unavailable.label",
        ),
        check_for_updates: text("update.about.label"),
        quit: text("system_menu.quit"),
        overlay_visible: snapshot.overlay_visible,
        click_through_enabled: snapshot.overlay.click_through,
        always_on_top_enabled: snapshot.overlay.always_on_top,
        hide_on_pointer_hover_enabled: snapshot.overlay.hide_on_pointer_hover,
        window_tracking_enabled: snapshot.window_tracking.enabled,
        window_tracking_target_window_id: snapshot.window_tracking.target_window_id,
        window_tracking_target_owner_name: snapshot.window_tracking.target_owner_name.clone(),
        window_tracking_target_window_title: snapshot.window_tracking.target_window_title.clone(),
        window_tracking_scale_with_window_enabled: snapshot.window_tracking.scale_with_window,
        window_tracking_hide_when_unavailable_enabled: snapshot
            .window_tracking
            .hide_when_target_unavailable,
        // A Production build stays gated on its channel and release signing key
        // (`bongocat_app::update_check_available`): without them a check can only fail.
        // A Development build can never update either, but the update window is where
        // that is *explained* (`Unavailable · DevelopmentBuild`), so its entry stays
        // clickable and clicking it shows the development-build explanation.
        update_check_available: bongocat_app::update_check_available()
            || matches!(
                bongocat_app::BUILD_ENVIRONMENT,
                bongocat_config::BuildEnvironment::Development
            ),
    }
}

pub(crate) async fn refresh_system_menu_presentation(
    client: &SettingsClient,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let snapshot = client
        .read_snapshot()
        .await
        .map_err(|error| error.to_string())?;
    let presentation = system_menu_presentation(&snapshot);
    cx.update(|cx| {
        if !cx.has_global::<ProductCoordinator>() {
            return Err("system menu owner is unavailable".to_owned());
        }
        cx.global_mut::<ProductCoordinator>()
            .system_menu
            .as_mut()
            .ok_or_else(|| "system menu owner is unavailable".to_owned())?
            .set_presentation(presentation)
            .map_err(|error| error.to_string())
    })
}

pub(crate) async fn apply_system_menu_overlay_action(
    client: SettingsClient,
    action: SystemMenuAction,
) -> Result<bool, String> {
    let snapshot = client
        .read_snapshot()
        .await
        .map_err(|error| error.to_string())?;
    let revision = snapshot
        .config_revision
        .ok_or_else(|| "system menu cannot update configuration during recovery".to_owned())?;
    match action {
        SystemMenuAction::ToggleOverlayVisibility => {
            client
                .set_overlay_visible(revision, !snapshot.overlay_visible)
                .await
        }
        SystemMenuAction::ToggleClickThrough => {
            client
                .set_overlay_settings(
                    revision,
                    SettingsOverlay {
                        click_through: !snapshot.overlay.click_through,
                        ..snapshot.overlay
                    },
                )
                .await
        }
        SystemMenuAction::ToggleAlwaysOnTop => {
            client
                .set_overlay_settings(
                    revision,
                    SettingsOverlay {
                        always_on_top: !snapshot.overlay.always_on_top,
                        ..snapshot.overlay
                    },
                )
                .await
        }
        SystemMenuAction::ToggleHideOnPointerHover => {
            client
                .set_overlay_settings(
                    revision,
                    SettingsOverlay {
                        hide_on_pointer_hover: !snapshot.overlay.hide_on_pointer_hover,
                        ..snapshot.overlay
                    },
                )
                .await
        }
        SystemMenuAction::SelectTrackedWindow(window_id) => {
            let mut settings = snapshot.window_tracking;
            apply_selected_tracked_window(&mut settings, window_id, |id| {
                bongocat_platform::query_tracked_window(Some(id), None, None)
            })?;
            client.set_window_tracking(revision, settings).await
        }
        SystemMenuAction::ToggleWindowTrackingScaleWithWindow => {
            let mut settings = snapshot.window_tracking;
            settings.scale_with_window = !settings.scale_with_window;
            client.set_window_tracking(revision, settings).await
        }
        SystemMenuAction::ToggleWindowTrackingHideWhenUnavailable => {
            let mut settings = snapshot.window_tracking;
            settings.hide_when_target_unavailable = !settings.hide_when_target_unavailable;
            client.set_window_tracking(revision, settings).await
        }
        _ => return Err("invalid system menu overlay action".to_owned()),
    }
    .map(|_| true)
    .map_err(|error| error.to_string())
}

pub(crate) fn apply_selected_tracked_window(
    settings: &mut bongocat_ui_protocol::SettingsWindowTracking,
    window_id: Option<u64>,
    query: impl FnOnce(u64) -> Option<bongocat_platform::TrackedWindowInfo>,
) -> Result<(), String> {
    match window_id {
        Some(id) => {
            let Some(info) = query(id).filter(|info| info.window_id == id) else {
                return Err("selected tracked window is no longer available".to_owned());
            };
            settings.enabled = true;
            settings.target_window_id = Some(info.window_id);
            settings.target_owner_name = Some(info.owner_name);
            settings.target_window_title = (!info.title.trim().is_empty()).then_some(info.title);
            settings.offset_x = 0;
            settings.offset_y = 0;
        }
        None => {
            settings.enabled = false;
            settings.target_window_id = None;
            settings.target_owner_name = None;
            settings.target_window_title = None;
            settings.offset_x = 0;
            settings.offset_y = 0;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selecting_vanished_window_keeps_existing_settings_unchanged() {
        let original = bongocat_ui_protocol::SettingsWindowTracking {
            enabled: false,
            target_window_id: Some(10),
            target_owner_name: Some("OldApp".to_owned()),
            target_window_title: Some("OldTitle".to_owned()),
            offset_x: 12,
            offset_y: 34,
            ..bongocat_ui_protocol::SettingsWindowTracking::default()
        };
        let mut settings = original.clone();
        let result = apply_selected_tracked_window(&mut settings, Some(99), |_| None);

        assert!(result.is_err());
        assert_eq!(settings, original);
    }
}
