//! Pure state machine for attaching the overlay window to a tracked desktop
//! window so it moves, resizes, and hides alongside it.
//!
//! All geometry in this module uses a top-left-origin desktop coordinate space
//! (X increases right, Y increases down). Platform sessions convert to and from
//! their native window coordinates at the boundary.

use std::time::Duration;

use bongocat_platform::TrackedWindowInfo;
use bongocat_runtime::{
    MAXIMUM_WINDOW_TRACKING_OFFSET, WindowTrackingAnchor, WindowTrackingSettings,
};

use crate::OverlayWindowBounds;

/// How often to scan the full OS window list when the tracked window is
/// missing (for example, while its owning application is closed).
pub(crate) const MISSING_TARGET_RESCAN_INTERVAL: Duration = Duration::from_millis(500);

/// Minimum and maximum effective scale percentage when scaling with a tracked
/// window, matching the overlay configuration contract.
const MIN_EFFECTIVE_SCALE_PERCENT: f64 = 25.0;
const MAX_EFFECTIVE_SCALE_PERCENT: f64 = 400.0;
const MIN_OVERLAY_DIMENSION: u32 = 64;

/// What the overlay session should apply on this tick in response to window
/// tracking.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct WindowTrackingUpdate {
    /// Hide the overlay while the tracked window is minimized, hidden, or
    /// closed (when `hide_when_target_unavailable` is enabled).
    pub hidden_by_target: bool,
    /// Move and/or resize the overlay window to these top-left-origin bounds.
    pub bounds: Option<OverlayWindowBounds>,
    /// True while locked onto a visible tracked window.
    pub actively_tracking: bool,
    /// Target window ID and native window level while actively tracking, so the
    /// overlay matches the target window's level and sits directly above it in
    /// z-order (behind any window covering the target).
    pub target_level: Option<(u64, i32)>,
    /// Updated `(offset_x, offset_y)` to persist when the user drags the
    /// overlay relative to the tracked window.
    pub persisted_offset: Option<(i32, i32)>,
}

#[derive(Debug, Default)]
pub(crate) struct WindowTracker {
    active_settings: Option<WindowTrackingSettings>,
    bound_window_id: Option<u64>,
    last_missing_scan_at: Option<Duration>,
    reference_target_size: Option<(u32, u32)>,
    drag_offset: (i32, i32),
    last_applied_overlay: Option<OverlayWindowBounds>,
}

impl WindowTracker {
    pub(crate) fn reset(&mut self) {
        self.active_settings = None;
        self.bound_window_id = None;
        self.last_missing_scan_at = None;
        self.reference_target_size = None;
        self.drag_offset = (0, 0);
        self.last_applied_overlay = None;
    }

    /// Observe one frame tick and compute any movement, resize, or visibility
    /// change needed to keep the overlay attached to the target window.
    pub(crate) fn observe(
        &mut self,
        settings: &WindowTrackingSettings,
        current_overlay: OverlayWindowBounds,
        base_overlay_size: (u32, u32),
        configured_scale_percent: u16,
        now: Duration,
        mut query: impl FnMut(Option<u64>, Option<&str>, Option<&str>) -> Option<TrackedWindowInfo>,
    ) -> WindowTrackingUpdate {
        if !settings.enabled
            || (settings.target_window_id.is_none()
                && settings
                    .target_owner_name
                    .as_deref()
                    .is_none_or(|name| name.trim().is_empty()))
        {
            self.reset();
            return WindowTrackingUpdate::default();
        }

        if self.active_settings.as_ref() != Some(settings) {
            let offset_only_echo = self.active_settings.as_ref().is_some_and(|prev| {
                prev.enabled == settings.enabled
                    && prev.target_window_id == settings.target_window_id
                    && prev.target_owner_name == settings.target_owner_name
                    && prev.target_window_title == settings.target_window_title
                    && prev.anchor == settings.anchor
                    && prev.scale_with_window == settings.scale_with_window
                    && prev.hide_when_target_unavailable == settings.hide_when_target_unavailable
                    && prev.offset_x.saturating_add(self.drag_offset.0) == settings.offset_x
                    && prev.offset_y.saturating_add(self.drag_offset.1) == settings.offset_y
            });
            self.active_settings = Some(settings.clone());
            self.drag_offset = (0, 0);
            if !offset_only_echo {
                self.bound_window_id = settings.target_window_id;
                self.last_missing_scan_at = None;
                self.reference_target_size = None;
                self.last_applied_overlay = None;
            }
        }

        // If we currently have no bound window ID, throttle full-list scans so
        // waiting for a closed application to reopen does not burn CPU.
        let target = if self.bound_window_id.is_none()
            && self
                .last_missing_scan_at
                .is_some_and(|last| now.saturating_sub(last) < MISSING_TARGET_RESCAN_INTERVAL)
        {
            None
        } else {
            let found = query(
                self.bound_window_id,
                settings.target_owner_name.as_deref(),
                settings.target_window_title.as_deref(),
            );
            if let Some(info) = &found {
                self.bound_window_id = Some(info.window_id);
                self.last_missing_scan_at = None;
            } else {
                self.bound_window_id = None;
                self.last_missing_scan_at = Some(now);
            }
            found
        };

        let Some(target) = target else {
            self.last_applied_overlay = None;
            return WindowTrackingUpdate {
                hidden_by_target: settings.hide_when_target_unavailable,
                bounds: None,
                actively_tracking: false,
                target_level: None,
                persisted_offset: None,
            };
        };

        if !target.is_visible || target.is_minimized {
            self.last_applied_overlay = None;
            return WindowTrackingUpdate {
                hidden_by_target: settings.hide_when_target_unavailable,
                bounds: None,
                actively_tracking: false,
                target_level: None,
                persisted_offset: None,
            };
        }

        // Record the target window's initial size when first attaching so
        // proportional scaling measures changes relative to that baseline.
        let (ref_w, ref_h) = *self
            .reference_target_size
            .get_or_insert((target.bounds.width.max(1), target.bounds.height.max(1)));

        // Detect if the user manually dragged the overlay window since our last
        // placement, and preserve that relative offset so the user can freely
        // position the cat anywhere on the tracked window.
        let mut persisted_offset = None;
        if let Some(last) = self.last_applied_overlay
            && (current_overlay.x != last.x || current_overlay.y != last.y)
        {
            let dx = current_overlay.x.saturating_sub(last.x);
            let dy = current_overlay.y.saturating_sub(last.y);
            self.drag_offset.0 = self.drag_offset.0.saturating_add(dx);
            self.drag_offset.1 = self.drag_offset.1.saturating_add(dy);
            let total_x = settings.offset_x.saturating_add(self.drag_offset.0).clamp(
                -MAXIMUM_WINDOW_TRACKING_OFFSET,
                MAXIMUM_WINDOW_TRACKING_OFFSET,
            );
            let total_y = settings.offset_y.saturating_add(self.drag_offset.1).clamp(
                -MAXIMUM_WINDOW_TRACKING_OFFSET,
                MAXIMUM_WINDOW_TRACKING_OFFSET,
            );
            persisted_offset = Some((total_x, total_y));
        }

        let (desired_width, desired_height) =
            if settings.scale_with_window && base_overlay_size.0 > 0 && base_overlay_size.1 > 0 {
                compute_scaled_size(
                    base_overlay_size,
                    configured_scale_percent,
                    (ref_w, ref_h),
                    (target.bounds.width, target.bounds.height),
                )
            } else {
                (current_overlay.width, current_overlay.height)
            };

        let total_offset_x = settings.offset_x.saturating_add(self.drag_offset.0);
        let total_offset_y = settings.offset_y.saturating_add(self.drag_offset.1);
        let desired = anchored_bounds(
            target.bounds,
            desired_width,
            desired_height,
            settings.anchor,
            total_offset_x,
            total_offset_y,
        );

        self.last_applied_overlay = Some(desired);
        let bounds = (desired != current_overlay).then_some(desired);
        WindowTrackingUpdate {
            hidden_by_target: false,
            bounds,
            actively_tracking: true,
            target_level: Some((target.window_id, target.window_level)),
            persisted_offset,
        }
    }
}

fn compute_scaled_size(
    base_overlay_size: (u32, u32),
    configured_scale_percent: u16,
    reference_target: (u32, u32),
    current_target: (u32, u32),
) -> (u32, u32) {
    let ratio_w = f64::from(current_target.0.max(1)) / f64::from(reference_target.0.max(1));
    let ratio_h = f64::from(current_target.1.max(1)) / f64::from(reference_target.1.max(1));
    let ratio = (ratio_w * ratio_h).sqrt();
    let effective_scale = (f64::from(configured_scale_percent) * ratio)
        .clamp(MIN_EFFECTIVE_SCALE_PERCENT, MAX_EFFECTIVE_SCALE_PERCENT);
    let width = (f64::from(base_overlay_size.0) * effective_scale / 100.0)
        .round()
        .max(f64::from(MIN_OVERLAY_DIMENSION)) as u32;
    let height = (f64::from(base_overlay_size.1) * effective_scale / 100.0)
        .round()
        .max(f64::from(MIN_OVERLAY_DIMENSION)) as u32;
    (width, height)
}

pub(crate) fn anchored_bounds(
    target: bongocat_platform::TrackedWindowBounds,
    width: u32,
    height: u32,
    anchor: WindowTrackingAnchor,
    offset_x: i32,
    offset_y: i32,
) -> OverlayWindowBounds {
    let target_w = i64::from(target.width);
    let target_h = i64::from(target.height);
    let overlay_w = i64::from(width);
    let overlay_h = i64::from(height);
    let base_x = i64::from(target.x);
    let base_y = i64::from(target.y);

    let (anchor_x, anchor_y) = match anchor {
        WindowTrackingAnchor::TopLeft => (base_x, base_y),
        WindowTrackingAnchor::TopCenter => (base_x + (target_w - overlay_w) / 2, base_y),
        WindowTrackingAnchor::TopRight => (base_x + target_w - overlay_w, base_y),
        WindowTrackingAnchor::BottomLeft => (base_x, base_y + target_h - overlay_h),
        WindowTrackingAnchor::BottomCenter => (
            base_x + (target_w - overlay_w) / 2,
            base_y + target_h - overlay_h,
        ),
        WindowTrackingAnchor::BottomRight => {
            (base_x + target_w - overlay_w, base_y + target_h - overlay_h)
        }
    };

    let x = anchor_x
        .saturating_add(i64::from(offset_x))
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let y = anchor_y
        .saturating_add(i64::from(offset_y))
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;

    OverlayWindowBounds::new(x, y, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bongocat_platform::TrackedWindowBounds;

    fn target(x: i32, y: i32, width: u32, height: u32, visible: bool) -> TrackedWindowInfo {
        TrackedWindowInfo {
            window_id: 42,
            owner_name: "Code".to_owned(),
            title: "BongoCat".to_owned(),
            bounds: TrackedWindowBounds {
                x,
                y,
                width,
                height,
            },
            window_level: 0,
            is_minimized: !visible,
            is_visible: visible,
        }
    }

    fn settings(anchor: WindowTrackingAnchor) -> WindowTrackingSettings {
        WindowTrackingSettings {
            enabled: true,
            target_window_id: Some(42),
            target_owner_name: Some("Code".to_owned()),
            target_window_title: Some("BongoCat".to_owned()),
            anchor,
            offset_x: 0,
            offset_y: 0,
            scale_with_window: true,
            hide_when_target_unavailable: true,
        }
    }

    #[test]
    fn anchors_to_bottom_right_and_follows_target_movement() {
        let mut tracker = WindowTracker::default();
        let cfg = settings(WindowTrackingAnchor::BottomRight);
        let initial_overlay = OverlayWindowBounds::new(0, 0, 200, 150);

        let first = tracker.observe(
            &cfg,
            initial_overlay,
            (200, 150),
            100,
            Duration::ZERO,
            |_, _, _| Some(target(100, 50, 800, 600, true)),
        );
        assert_eq!(
            first,
            WindowTrackingUpdate {
                hidden_by_target: false,
                bounds: Some(OverlayWindowBounds::new(700, 500, 200, 150)),
                actively_tracking: true,
                target_level: Some((42, 0)),
                persisted_offset: None,
            }
        );

        let moved = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 500, 200, 150),
            (200, 150),
            100,
            Duration::from_millis(16),
            |_, _, _| Some(target(250, 120, 800, 600, true)),
        );
        assert_eq!(
            moved.bounds,
            Some(OverlayWindowBounds::new(850, 570, 200, 150))
        );
    }

    #[test]
    fn scales_proportionally_when_target_window_resizes() {
        let mut tracker = WindowTracker::default();
        let cfg = settings(WindowTrackingAnchor::BottomRight);

        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            100,
            Duration::ZERO,
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );

        // Double both target dimensions -> cat doubles from 200x150 to 400x300.
        let resized = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 550, 200, 150),
            (200, 150),
            100,
            Duration::from_millis(16),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        assert_eq!(
            resized.bounds,
            Some(OverlayWindowBounds::new(1300, 1000, 400, 300))
        );
    }

    #[test]
    fn preserves_user_drag_offset_relative_to_tracked_window() {
        let mut tracker = WindowTracker::default();
        let cfg = settings(WindowTrackingAnchor::TopLeft);

        let first = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            100,
            Duration::ZERO,
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        assert_eq!(
            first.bounds,
            Some(OverlayWindowBounds::new(100, 100, 200, 150))
        );

        // User drags cat 50px right and 30px down while target stays still.
        let after_drag = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(150, 130, 200, 150),
            (200, 150),
            100,
            Duration::from_millis(16),
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        assert_eq!(after_drag.bounds, None);
        assert_eq!(after_drag.persisted_offset, Some((50, 30)));

        // Now target moves +200x, +50y; cat keeps its +50/+30 user offset.
        let after_move = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(150, 130, 200, 150),
            (200, 150),
            100,
            Duration::from_millis(32),
            |_, _, _| Some(target(300, 150, 800, 600, true)),
        );
        assert_eq!(
            after_move.bounds,
            Some(OverlayWindowBounds::new(350, 180, 200, 150))
        );
    }

    #[test]
    fn hides_when_target_minimized_and_restores_when_visible_again() {
        let mut tracker = WindowTracker::default();
        let cfg = settings(WindowTrackingAnchor::BottomRight);

        let hidden = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 550, 200, 150),
            (200, 150),
            100,
            Duration::ZERO,
            |_, _, _| Some(target(100, 100, 800, 600, false)),
        );
        assert!(hidden.hidden_by_target);
        assert!(!hidden.actively_tracking);

        let restored = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 550, 200, 150),
            (200, 150),
            100,
            Duration::from_millis(16),
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        assert!(!restored.hidden_by_target);
        assert!(restored.actively_tracking);
    }

    #[test]
    fn throttles_full_rescan_when_target_missing() {
        let mut tracker = WindowTracker::default();
        let mut cfg = settings(WindowTrackingAnchor::BottomRight);
        cfg.target_window_id = None;

        let mut queries = 0_u32;
        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            100,
            Duration::from_millis(0),
            |_, _, _| {
                queries += 1;
                None
            },
        );
        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            100,
            Duration::from_millis(100),
            |_, _, _| {
                queries += 1;
                None
            },
        );
        assert_eq!(queries, 1);

        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            100,
            Duration::from_millis(500),
            |_, _, _| {
                queries += 1;
                None
            },
        );
        assert_eq!(queries, 2);
    }
}
