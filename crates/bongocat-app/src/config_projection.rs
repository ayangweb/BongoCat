//! Projecting the persisted configuration onto the runtime, logging and settings
//! protocol types, and back.
//!
//! These conversions are the only place the two vocabularies meet, so a field
//! added on one side and forgotten on the other is a compile error here rather
//! than a setting that quietly stops doing anything.

use bongocat_config::{
    ConfigError, LoggingConfig, LoggingLevel, NativeConfig, RandomBehaviorMode,
    WindowTrackingAnchor as ConfigWindowTrackingAnchor, WindowTrackingConfig,
};
use bongocat_input::GamepadAxisSettings;
use bongocat_log::{LogLevel as RuntimeLogLevel, LogSettings as RuntimeLogSettings};
use bongocat_runtime::{
    CursorSettings, ModelSettings, OverlaySettings,
    RandomBehaviorMode as RuntimeRandomBehaviorMode, RandomBehaviorSettings,
    WindowTrackingAnchor as RuntimeWindowTrackingAnchor, WindowTrackingSettings,
};
use bongocat_ui_protocol::{
    SettingsRandomBehaviorMode, SettingsWindowTracking, SettingsWindowTrackingAnchor,
};

pub(crate) const fn runtime_log_level(level: LoggingLevel) -> RuntimeLogLevel {
    match level {
        LoggingLevel::Error => RuntimeLogLevel::Error,
        LoggingLevel::Warn => RuntimeLogLevel::Warn,
        LoggingLevel::Info => RuntimeLogLevel::Info,
        LoggingLevel::Debug => RuntimeLogLevel::Debug,
        LoggingLevel::Trace => RuntimeLogLevel::Trace,
    }
}

pub(crate) fn runtime_log_settings(config: &LoggingConfig) -> RuntimeLogSettings {
    RuntimeLogSettings {
        level: runtime_log_level(config.level),
        retention_days: u64::from(config.retention_days),
    }
}

pub(crate) const fn logging_config_from_settings(
    settings: bongocat_ui_protocol::SettingsLogging,
) -> LoggingConfig {
    LoggingConfig {
        level: match settings.level {
            bongocat_ui_protocol::SettingsLogLevel::Error => LoggingLevel::Error,
            bongocat_ui_protocol::SettingsLogLevel::Warn => LoggingLevel::Warn,
            bongocat_ui_protocol::SettingsLogLevel::Info => LoggingLevel::Info,
            bongocat_ui_protocol::SettingsLogLevel::Debug => LoggingLevel::Debug,
            bongocat_ui_protocol::SettingsLogLevel::Trace => LoggingLevel::Trace,
        },
        retention_days: settings.retention_days,
    }
}

pub(crate) const fn settings_logging_from_config(
    config: &LoggingConfig,
) -> bongocat_ui_protocol::SettingsLogging {
    bongocat_ui_protocol::SettingsLogging {
        level: match config.level {
            LoggingLevel::Error => bongocat_ui_protocol::SettingsLogLevel::Error,
            LoggingLevel::Warn => bongocat_ui_protocol::SettingsLogLevel::Warn,
            LoggingLevel::Info => bongocat_ui_protocol::SettingsLogLevel::Info,
            LoggingLevel::Debug => bongocat_ui_protocol::SettingsLogLevel::Debug,
            LoggingLevel::Trace => bongocat_ui_protocol::SettingsLogLevel::Trace,
        },
        retention_days: config.retention_days,
    }
}

pub(crate) fn overlay_settings_from_config(config: &NativeConfig) -> OverlaySettings {
    OverlaySettings {
        window_mode: config.overlay.window_mode,
        window_background_color: config.overlay.window_background_color,
        click_through: config.overlay.click_through,
        hold_modifier_to_interact: config.overlay.hold_modifier_to_interact,
        always_on_top: config.overlay.always_on_top,
        scale_percent: config.overlay.scale_percent,
        opacity_percent: config.overlay.opacity_percent,
        corner_radius_percent: config.overlay.corner_radius_percent,
        hide_on_pointer_hover: config.overlay.hide_on_pointer_hover,
        hide_on_pointer_hover_delay_seconds: config.overlay.hide_on_pointer_hover_delay_seconds,
        hide_on_idle: config.overlay.hide_on_idle,
        hide_on_idle_delay_seconds: config.overlay.hide_on_idle_delay_seconds,
        keep_inside_screen: config.overlay.keep_inside_screen,
    }
}

pub(crate) const fn window_tracking_anchor_to_runtime(
    anchor: ConfigWindowTrackingAnchor,
) -> RuntimeWindowTrackingAnchor {
    match anchor {
        ConfigWindowTrackingAnchor::TopLeft => RuntimeWindowTrackingAnchor::TopLeft,
        ConfigWindowTrackingAnchor::TopCenter => RuntimeWindowTrackingAnchor::TopCenter,
        ConfigWindowTrackingAnchor::TopRight => RuntimeWindowTrackingAnchor::TopRight,
        ConfigWindowTrackingAnchor::BottomLeft => RuntimeWindowTrackingAnchor::BottomLeft,
        ConfigWindowTrackingAnchor::BottomCenter => RuntimeWindowTrackingAnchor::BottomCenter,
        ConfigWindowTrackingAnchor::BottomRight => RuntimeWindowTrackingAnchor::BottomRight,
    }
}

pub(crate) const fn window_tracking_anchor_to_config(
    anchor: RuntimeWindowTrackingAnchor,
) -> ConfigWindowTrackingAnchor {
    match anchor {
        RuntimeWindowTrackingAnchor::TopLeft => ConfigWindowTrackingAnchor::TopLeft,
        RuntimeWindowTrackingAnchor::TopCenter => ConfigWindowTrackingAnchor::TopCenter,
        RuntimeWindowTrackingAnchor::TopRight => ConfigWindowTrackingAnchor::TopRight,
        RuntimeWindowTrackingAnchor::BottomLeft => ConfigWindowTrackingAnchor::BottomLeft,
        RuntimeWindowTrackingAnchor::BottomCenter => ConfigWindowTrackingAnchor::BottomCenter,
        RuntimeWindowTrackingAnchor::BottomRight => ConfigWindowTrackingAnchor::BottomRight,
    }
}

pub(crate) const fn window_tracking_anchor_from_runtime(
    anchor: RuntimeWindowTrackingAnchor,
) -> SettingsWindowTrackingAnchor {
    match anchor {
        RuntimeWindowTrackingAnchor::TopLeft => SettingsWindowTrackingAnchor::TopLeft,
        RuntimeWindowTrackingAnchor::TopCenter => SettingsWindowTrackingAnchor::TopCenter,
        RuntimeWindowTrackingAnchor::TopRight => SettingsWindowTrackingAnchor::TopRight,
        RuntimeWindowTrackingAnchor::BottomLeft => SettingsWindowTrackingAnchor::BottomLeft,
        RuntimeWindowTrackingAnchor::BottomCenter => SettingsWindowTrackingAnchor::BottomCenter,
        RuntimeWindowTrackingAnchor::BottomRight => SettingsWindowTrackingAnchor::BottomRight,
    }
}

pub(crate) const fn window_tracking_anchor_to_runtime_settings(
    anchor: SettingsWindowTrackingAnchor,
) -> RuntimeWindowTrackingAnchor {
    match anchor {
        SettingsWindowTrackingAnchor::TopLeft => RuntimeWindowTrackingAnchor::TopLeft,
        SettingsWindowTrackingAnchor::TopCenter => RuntimeWindowTrackingAnchor::TopCenter,
        SettingsWindowTrackingAnchor::TopRight => RuntimeWindowTrackingAnchor::TopRight,
        SettingsWindowTrackingAnchor::BottomLeft => RuntimeWindowTrackingAnchor::BottomLeft,
        SettingsWindowTrackingAnchor::BottomCenter => RuntimeWindowTrackingAnchor::BottomCenter,
        SettingsWindowTrackingAnchor::BottomRight => RuntimeWindowTrackingAnchor::BottomRight,
    }
}

pub(crate) fn window_tracking_settings_from_config(
    config: &NativeConfig,
) -> WindowTrackingSettings {
    let tracking = &config.overlay.window_tracking;
    WindowTrackingSettings {
        enabled: tracking.enabled,
        target_window_id: None,
        target_owner_name: tracking.target_owner_name.clone(),
        target_window_title: tracking.target_window_title.clone(),
        anchor: window_tracking_anchor_to_runtime(tracking.anchor),
        offset_x: tracking.offset_x,
        offset_y: tracking.offset_y,
        scale_with_window: tracking.scale_with_window,
        hide_when_target_unavailable: tracking.hide_when_target_unavailable,
    }
}

pub(crate) fn window_tracking_config_from_runtime(
    settings: &WindowTrackingSettings,
) -> WindowTrackingConfig {
    WindowTrackingConfig {
        enabled: settings.enabled,
        target_owner_name: settings
            .target_owner_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(ToOwned::to_owned),
        target_window_title: settings
            .target_window_title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(ToOwned::to_owned),
        anchor: window_tracking_anchor_to_config(settings.anchor),
        offset_x: settings.offset_x,
        offset_y: settings.offset_y,
        scale_with_window: settings.scale_with_window,
        hide_when_target_unavailable: settings.hide_when_target_unavailable,
    }
}

pub(crate) fn settings_window_tracking_from_runtime(
    settings: &WindowTrackingSettings,
) -> SettingsWindowTracking {
    SettingsWindowTracking {
        enabled: settings.enabled,
        target_window_id: settings.target_window_id,
        target_owner_name: settings.target_owner_name.clone(),
        target_window_title: settings.target_window_title.clone(),
        anchor: window_tracking_anchor_from_runtime(settings.anchor),
        offset_x: settings.offset_x,
        offset_y: settings.offset_y,
        scale_with_window: settings.scale_with_window,
        hide_when_target_unavailable: settings.hide_when_target_unavailable,
    }
}

pub(crate) fn runtime_window_tracking_from_settings(
    settings: SettingsWindowTracking,
) -> WindowTrackingSettings {
    WindowTrackingSettings {
        enabled: settings.enabled,
        target_window_id: settings.target_window_id,
        target_owner_name: settings.target_owner_name,
        target_window_title: settings.target_window_title,
        anchor: window_tracking_anchor_to_runtime_settings(settings.anchor),
        offset_x: settings.offset_x,
        offset_y: settings.offset_y,
        scale_with_window: settings.scale_with_window,
        hide_when_target_unavailable: settings.hide_when_target_unavailable,
    }
}

pub(crate) const fn cursor_settings_from_config(config: &NativeConfig) -> CursorSettings {
    CursorSettings {
        force_move: config.input.mouse.force_move,
    }
}

pub(crate) const fn model_settings_from_config(config: &NativeConfig) -> ModelSettings {
    ModelSettings {
        mirror: config.model.mirror,
        mirror_pointer_tracking_horizontal: config.model.mirror_pointer_tracking_horizontal,
        mirror_pointer_tracking_vertical: config.model.mirror_pointer_tracking_vertical,
        ignore_keyboard: config.model.ignore_keyboard,
        ignore_gamepad: config.model.ignore_gamepad,
        show_all_pressed_keys: config.model.show_all_pressed_keys,
        toggle_repeated_expression: config.model.toggle_repeated_expression,
        allow_motion_overlap: config.model.allow_motion_overlap,
        ignore_pointer: config.model.ignore_pointer,
    }
}

// The random-behavior mode exists in three vocabularies, the same way the log
// level does. Each is owned by the layer that has a reason for it: the document
// persists it, the runtime filters candidates with it, and the window needs a
// catalogue it can render as a dropdown without importing either. The four
// conversions below are the only places the three meet, so a variant added on one
// side and forgotten on another is a compile error here rather than a mode the
// user can pick and the product ignores.

pub(crate) const fn random_behavior_mode_to_runtime(
    mode: RandomBehaviorMode,
) -> RuntimeRandomBehaviorMode {
    match mode {
        RandomBehaviorMode::Off => RuntimeRandomBehaviorMode::Off,
        RandomBehaviorMode::Expressions => RuntimeRandomBehaviorMode::Expressions,
        RandomBehaviorMode::Motions => RuntimeRandomBehaviorMode::Motions,
        RandomBehaviorMode::MotionsAndExpressions => {
            RuntimeRandomBehaviorMode::MotionsAndExpressions
        }
    }
}

pub(crate) const fn random_behavior_mode_to_config(
    mode: RuntimeRandomBehaviorMode,
) -> RandomBehaviorMode {
    match mode {
        RuntimeRandomBehaviorMode::Off => RandomBehaviorMode::Off,
        RuntimeRandomBehaviorMode::Expressions => RandomBehaviorMode::Expressions,
        RuntimeRandomBehaviorMode::Motions => RandomBehaviorMode::Motions,
        RuntimeRandomBehaviorMode::MotionsAndExpressions => {
            RandomBehaviorMode::MotionsAndExpressions
        }
    }
}

pub(crate) const fn random_behavior_mode_to_runtime_settings(
    mode: SettingsRandomBehaviorMode,
) -> RuntimeRandomBehaviorMode {
    match mode {
        SettingsRandomBehaviorMode::Off => RuntimeRandomBehaviorMode::Off,
        SettingsRandomBehaviorMode::Expressions => RuntimeRandomBehaviorMode::Expressions,
        SettingsRandomBehaviorMode::Motions => RuntimeRandomBehaviorMode::Motions,
        SettingsRandomBehaviorMode::MotionsAndExpressions => {
            RuntimeRandomBehaviorMode::MotionsAndExpressions
        }
    }
}

pub(crate) const fn random_behavior_mode_from_runtime(
    mode: RuntimeRandomBehaviorMode,
) -> SettingsRandomBehaviorMode {
    match mode {
        RuntimeRandomBehaviorMode::Off => SettingsRandomBehaviorMode::Off,
        RuntimeRandomBehaviorMode::Expressions => SettingsRandomBehaviorMode::Expressions,
        RuntimeRandomBehaviorMode::Motions => SettingsRandomBehaviorMode::Motions,
        RuntimeRandomBehaviorMode::MotionsAndExpressions => {
            SettingsRandomBehaviorMode::MotionsAndExpressions
        }
    }
}

pub(crate) const fn random_behavior_settings_from_config(
    config: &NativeConfig,
) -> RandomBehaviorSettings {
    RandomBehaviorSettings {
        mode: random_behavior_mode_to_runtime(config.model.random_behavior.mode),
        interval_seconds: config.model.random_behavior.interval_seconds,
    }
}

pub(crate) fn gamepad_axis_settings_from_config(
    config: &NativeConfig,
) -> Result<GamepadAxisSettings, ConfigError> {
    let stick_dead_zone = runtime_dead_zone(
        config.input.gamepad.stick_dead_zone,
        "input.gamepad.stick_dead_zone",
    )?;
    let trigger_dead_zone = runtime_dead_zone(
        config.input.gamepad.trigger_dead_zone,
        "input.gamepad.trigger_dead_zone",
    )?;
    GamepadAxisSettings::new(stick_dead_zone, trigger_dead_zone)
        .ok_or(ConfigError::InvalidValue("input.gamepad"))
}

pub(crate) fn runtime_dead_zone(value: f64, field: &'static str) -> Result<f32, ConfigError> {
    let value = value as f32;
    if value.is_finite() && (0.0..1.0).contains(&value) {
        Ok(value)
    } else {
        Err(ConfigError::InvalidValue(field))
    }
}

pub(crate) fn persistent_dead_zone(value: f32) -> f64 {
    value.to_string().parse().unwrap_or(f64::NAN)
}
