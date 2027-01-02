//! Pure state machine for attaching the overlay window to a tracked desktop
//! window so it moves, resizes, and hides alongside it.
//!
//! All geometry in this module uses a top-left-origin desktop coordinate space
//! (X increases right, Y increases down). Platform sessions convert to and from
//! their native window coordinates at the boundary.

use std::{collections::VecDeque, time::Duration};

use bongocat_platform::{TrackedWindowBounds, TrackedWindowInfo};
use bongocat_runtime::{
    MAXIMUM_WINDOW_TRACKING_OFFSET, WindowTrackingAnchor, WindowTrackingSettings,
};

use crate::{
    OverlayScreenBounds, OverlayWindowBounds,
    placement::{bounds_inside_screens, bounds_intersects_any_screen, correction_for_screens},
};

/// How often to scan the full OS window list when the tracked window is
/// missing (for example, while its owning application is closed).
pub(crate) const MISSING_TARGET_RESCAN_INTERVAL: Duration = Duration::from_millis(500);

/// Maximum number of emitted drag offsets remembered for matching lagged
/// configuration echoes while still allowing external offset resets.
const MAX_PENDING_OFFSET_ECHOES: usize = 256;

/// Maximum time to hold a manual right-button resize override while waiting
/// for the matching `scale_percent` configuration echo. If publishing fails,
/// expiring the override prevents future slider edits from being shadowed.
const MANUAL_RESIZE_ECHO_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PendingManualResize {
    target_scale_percent: u16,
    previous_configured_scale: Option<u16>,
    recorded_at: Option<Duration>,
}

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
    /// True when tracking stopped, the target became unavailable, or
    /// `scale_with_window` was turned off after the tracker had applied a
    /// target-relative size, so the session restores the configured
    /// `scale_percent` dimensions.
    pub restore_configured_scale: bool,
    /// True while locked onto a visible tracked window.
    pub actively_tracking: bool,
    /// Target window ID and native window level while actively tracking, so the
    /// overlay matches the target window's level and sits directly above it in
    /// z-order (behind any window covering the target).
    pub target_level: Option<(u64, i32)>,
    /// Updated `(offset_x, offset_y)` in logical pixels to persist when the
    /// user drags the overlay relative to the tracked window.
    pub persisted_offset: Option<(i32, i32)>,
}

#[derive(Debug, Default)]
pub(crate) struct WindowTracker {
    active_settings: Option<WindowTrackingSettings>,
    bound_window_id: Option<u64>,
    last_missing_scan_at: Option<Duration>,
    /// Target window baseline dimensions normalized by `target.dpi_scale()`.
    reference_target_size: Option<(f64, f64)>,
    /// In-flight logical pixel drag delta relative to `active_settings.offset`.
    drag_offset: (i32, i32),
    /// Recent emitted total logical offsets so lagged echoes rebase
    /// `drag_offset` without resetting drag state or bouncing back, while
    /// external resets (such as re-selecting the same window) still apply.
    pending_offsets: VecDeque<(i32, i32)>,
    /// True while the overlay currently carries a `scale_with_window` size.
    scaled_by_tracking: bool,
    /// Last observed configured `scale_percent`.
    last_configured_scale_percent: Option<u16>,
    /// Manual right-button resize outcome awaiting config echo; rebases
    /// `reference_target_size` without a one-frame jump or hidden multiplier.
    pending_manual_resize: Option<PendingManualResize>,
    pending_rebase_reference: bool,
    last_applied_overlay: Option<OverlayWindowBounds>,
    last_target_bounds: Option<TrackedWindowBounds>,
    last_screens: Option<Vec<OverlayScreenBounds>>,
    last_overlay_dpi_milli: Option<u32>,
    last_target_dpi_milli: Option<u32>,
}

impl WindowTracker {
    pub(crate) fn reset(&mut self) {
        self.active_settings = None;
        self.bound_window_id = None;
        self.last_missing_scan_at = None;
        self.reference_target_size = None;
        self.drag_offset = (0, 0);
        self.pending_offsets.clear();
        self.scaled_by_tracking = false;
        self.last_configured_scale_percent = None;
        self.pending_manual_resize = None;
        self.pending_rebase_reference = false;
        self.last_applied_overlay = None;
        self.last_target_bounds = None;
        self.last_screens = None;
        self.last_overlay_dpi_milli = None;
        self.last_target_dpi_milli = None;
    }

    /// True while the overlay currently carries a `scale_with_window` size,
    /// so platform sessions defer `scale_percent` resizes to `observe` and
    /// avoid a double resize on the same tick.
    pub(crate) fn is_scaled_by_tracking(&self) -> bool {
        self.scaled_by_tracking
    }

    /// Record a completed manual right-button resize drag so the tracker
    /// rebases `reference_target_size` to the current target window and uses
    /// `new_scale_percent` immediately without carrying a stale ratio.
    pub(crate) fn notify_manual_resize(&mut self, new_scale_percent: u16) {
        if self
            .active_settings
            .as_ref()
            .is_some_and(|settings| settings.scale_with_window)
        {
            self.pending_manual_resize = Some(PendingManualResize {
                target_scale_percent: new_scale_percent,
                previous_configured_scale: self.last_configured_scale_percent,
                recorded_at: None,
            });
            self.pending_rebase_reference = true;
        }
    }

    /// Record the actual post-apply overlay bounds reported by the windowing
    /// system so any OS clamping or rounding is not mistaken for a user drag
    /// on the next frame.
    pub(crate) fn record_applied_bounds(&mut self, applied: OverlayWindowBounds) {
        self.last_applied_overlay = Some(applied);
    }

    /// Forget the last applied overlay bounds (for example, after recreating
    /// the native window) so the next observation does not infer a bogus drag.
    pub(crate) fn clear_applied_bounds(&mut self) {
        self.last_applied_overlay = None;
    }

    /// Observe one frame tick and compute any movement, resize, or visibility
    /// change needed to keep the overlay attached to the target window.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn observe(
        &mut self,
        settings: &WindowTrackingSettings,
        current_overlay: OverlayWindowBounds,
        base_overlay_size: (u32, u32),
        configured_overlay_size: (u32, u32),
        configured_scale_percent: u16,
        overlay_dpi_milli: u32,
        keep_inside_screen: bool,
        screens: &[OverlayScreenBounds],
        is_resize_dragging: bool,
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
            let restore_configured_scale = self.scaled_by_tracking;
            self.reset();
            return WindowTrackingUpdate {
                restore_configured_scale,
                ..WindowTrackingUpdate::default()
            };
        }

        let mut pending_restore_scale = false;
        if self.active_settings.as_ref() != Some(settings) {
            let same_target_identity = self.active_settings.as_ref().is_some_and(|prev| {
                prev.enabled == settings.enabled
                    && prev.target_window_id == settings.target_window_id
                    && prev.target_owner_name == settings.target_owner_name
                    && prev.target_window_title == settings.target_window_title
            });
            let non_offset_match = same_target_identity
                && self.active_settings.as_ref().is_some_and(|prev| {
                    prev.anchor == settings.anchor
                        && prev.scale_with_window == settings.scale_with_window
                        && prev.hide_when_target_unavailable
                            == settings.hide_when_target_unavailable
                });
            if non_offset_match {
                let prev = self.active_settings.as_ref().expect("checked above");
                let echo_pos = self
                    .pending_offsets
                    .iter()
                    .position(|&pending| pending == (settings.offset_x, settings.offset_y));
                if let Some(pos) = echo_pos {
                    self.pending_offsets.drain(..=pos);
                    let prev_total_x = prev.offset_x.saturating_add(self.drag_offset.0);
                    let prev_total_y = prev.offset_y.saturating_add(self.drag_offset.1);
                    self.drag_offset = (
                        prev_total_x.saturating_sub(settings.offset_x),
                        prev_total_y.saturating_sub(settings.offset_y),
                    );
                } else if prev.offset_x.saturating_add(self.drag_offset.0) == settings.offset_x
                    && prev.offset_y.saturating_add(self.drag_offset.1) == settings.offset_y
                {
                    self.drag_offset = (0, 0);
                    self.pending_offsets.clear();
                } else {
                    // External offset update (e.g. re-selecting the same window
                    // with offset reset to 0).
                    self.drag_offset = (0, 0);
                    self.pending_offsets.clear();
                    self.last_applied_overlay = None;
                }
                self.active_settings = Some(settings.clone());
            } else if same_target_identity {
                let prev = self.active_settings.as_ref().expect("checked above");
                let scale_mode_changed = prev.scale_with_window != settings.scale_with_window;
                let offset_changed =
                    prev.offset_x != settings.offset_x || prev.offset_y != settings.offset_y;
                pending_restore_scale = self.scaled_by_tracking && !settings.scale_with_window;
                self.active_settings = Some(settings.clone());
                if offset_changed {
                    self.drag_offset = (0, 0);
                    self.pending_offsets.clear();
                }
                if scale_mode_changed {
                    self.reference_target_size = None;
                    self.pending_manual_resize = None;
                    self.pending_rebase_reference = false;
                }
                self.last_applied_overlay = None;
                self.last_target_bounds = None;
                if pending_restore_scale {
                    self.scaled_by_tracking = false;
                }
            } else {
                pending_restore_scale = self.scaled_by_tracking && !settings.scale_with_window;
                self.active_settings = Some(settings.clone());
                self.drag_offset = (0, 0);
                self.pending_offsets.clear();
                self.bound_window_id = settings.target_window_id;
                self.last_missing_scan_at = None;
                self.reference_target_size = None;
                self.last_configured_scale_percent = None;
                self.pending_manual_resize = None;
                self.pending_rebase_reference = false;
                self.last_applied_overlay = None;
                self.last_target_bounds = None;
                self.last_screens = None;
                self.last_overlay_dpi_milli = None;
                self.last_target_dpi_milli = None;
                if pending_restore_scale {
                    self.scaled_by_tracking = false;
                }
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
                if self.bound_window_id != Some(info.window_id) {
                    // Re-binding to a different window ID (for example after
                    // closing and reopening an app by owner/title) starts from
                    // the new window's size as its 100% baseline.
                    self.reference_target_size = None;
                    self.last_applied_overlay = None;
                    self.last_target_bounds = None;
                }
                self.bound_window_id = Some(info.window_id);
                self.last_missing_scan_at = None;
            } else {
                self.bound_window_id = None;
                self.last_missing_scan_at = Some(now);
            }
            found
        };

        let Some(target) = target else {
            let restore_configured_scale = self.scaled_by_tracking || pending_restore_scale;
            self.scaled_by_tracking = false;
            self.last_applied_overlay = None;
            self.last_target_bounds = None;
            return WindowTrackingUpdate {
                hidden_by_target: settings.hide_when_target_unavailable,
                bounds: None,
                restore_configured_scale,
                actively_tracking: false,
                target_level: None,
                persisted_offset: None,
            };
        };

        if !target.is_visible || target.is_minimized {
            let restore_configured_scale = self.scaled_by_tracking || pending_restore_scale;
            self.scaled_by_tracking = false;
            self.last_applied_overlay = None;
            self.last_target_bounds = None;
            return WindowTrackingUpdate {
                hidden_by_target: settings.hide_when_target_unavailable,
                bounds: None,
                restore_configured_scale,
                actively_tracking: false,
                target_level: None,
                persisted_offset: None,
            };
        }

        let target_dpi_scale = target.dpi_scale();
        let target_dpi_milli = (target_dpi_scale * 1000.0).round() as u32;
        let norm_target_w = (f64::from(target.bounds.width.max(1)) / target_dpi_scale).max(1.0);
        let norm_target_h = (f64::from(target.bounds.height.max(1)) / target_dpi_scale).max(1.0);

        let effective_configured_scale = if let Some(mut pending) = self.pending_manual_resize {
            let recorded_at = *pending.recorded_at.get_or_insert(now);
            if configured_scale_percent == pending.target_scale_percent {
                self.pending_manual_resize = None;
                configured_scale_percent
            } else if pending
                .previous_configured_scale
                .is_some_and(|prev| configured_scale_percent != prev)
                || now.saturating_sub(recorded_at) >= MANUAL_RESIZE_ECHO_TIMEOUT
            {
                // Either the user changed the scale slider to a different value
                // before the manual resize echoed, or the resize publish timed
                // out; discard the pending override and adopt the latest config.
                self.pending_manual_resize = None;
                configured_scale_percent
            } else {
                self.pending_manual_resize = Some(pending);
                pending.target_scale_percent
            }
        } else {
            configured_scale_percent
        };
        if self.pending_rebase_reference {
            // Only an explicit right-button resize drag rebases the target
            // reference size to 1:1. Settings slider adjustments preserve the
            // current target ratio so scaling changes smoothly.
            self.reference_target_size = Some((norm_target_w, norm_target_h));
            self.pending_rebase_reference = false;
        }
        self.last_configured_scale_percent = Some(configured_scale_percent);

        // Record the target window's initial DPI-normalized size when first
        // attaching so proportional scaling measures real resizes rather than
        // monitor DPR changes.
        let (ref_w, ref_h) = *self
            .reference_target_size
            .get_or_insert((norm_target_w, norm_target_h));

        // Do not fight an active right-button resize drag or misclassify the
        // changing frame geometry as a manual position drag.
        if is_resize_dragging {
            self.last_applied_overlay = None;
            self.last_target_bounds = Some(target.bounds);
            self.last_screens = Some(screens.to_vec());
            self.last_overlay_dpi_milli = Some(overlay_dpi_milli);
            self.last_target_dpi_milli = Some(target_dpi_milli);
            return WindowTrackingUpdate {
                hidden_by_target: false,
                bounds: None,
                restore_configured_scale: false,
                actively_tracking: true,
                target_level: Some((target.window_id, target.window_level)),
                persisted_offset: None,
            };
        }

        // Detect if the user manually dragged the overlay window since our last
        // placement, and preserve that relative logical offset so the user can
        // freely position the cat anywhere on the tracked window.
        //
        // Skip drag detection whenever:
        // - the overlay's own size changed (scale slider, right-click resize,
        //   or model switch — on macOS, AppKit keeps bottom-left Y fixed so
        //   top-left Y shifts with height),
        // - the display layout changed (monitor switch/unplug/rearrangement can
        //   relocate windows or change the primary display height),
        // - either the overlay or target monitor DPR changed (WM_DPICHANGED or
        //   backingScaleFactor transitions can relocate/snap windows), or
        // - the target window itself moved/resized on this tick.
        let screens_unchanged = self.last_screens.as_deref() == Some(screens);
        let target_unchanged = self.last_target_bounds == Some(target.bounds);
        let overlay_dpr_unchanged = self.last_overlay_dpi_milli == Some(overlay_dpi_milli);
        let target_dpi_unchanged = self.last_target_dpi_milli == Some(target_dpi_milli);
        let mut persisted_offset = None;
        if screens_unchanged
            && target_unchanged
            && overlay_dpr_unchanged
            && target_dpi_unchanged
            && let Some(last) = self.last_applied_overlay
            && current_overlay.width == last.width
            && current_overlay.height == last.height
            && (current_overlay.x != last.x || current_overlay.y != last.y)
        {
            let dx_logical = (f64::from(current_overlay.x.saturating_sub(last.x))
                / target_dpi_scale)
                .round() as i32;
            let dy_logical = (f64::from(current_overlay.y.saturating_sub(last.y))
                / target_dpi_scale)
                .round() as i32;
            if dx_logical != 0 || dy_logical != 0 {
                self.drag_offset.0 = self.drag_offset.0.saturating_add(dx_logical);
                self.drag_offset.1 = self.drag_offset.1.saturating_add(dy_logical);
                let total_x = settings.offset_x.saturating_add(self.drag_offset.0).clamp(
                    -MAXIMUM_WINDOW_TRACKING_OFFSET,
                    MAXIMUM_WINDOW_TRACKING_OFFSET,
                );
                let total_y = settings.offset_y.saturating_add(self.drag_offset.1).clamp(
                    -MAXIMUM_WINDOW_TRACKING_OFFSET,
                    MAXIMUM_WINDOW_TRACKING_OFFSET,
                );
                if self.pending_offsets.back() != Some(&(total_x, total_y)) {
                    if self.pending_offsets.len() >= MAX_PENDING_OFFSET_ECHOES {
                        self.pending_offsets.pop_front();
                    }
                    self.pending_offsets.push_back((total_x, total_y));
                }
                persisted_offset = Some((total_x, total_y));
            }
        }

        let (desired_width, desired_height) =
            if settings.scale_with_window && base_overlay_size.0 > 0 && base_overlay_size.1 > 0 {
                self.scaled_by_tracking = true;
                compute_scaled_size(
                    base_overlay_size,
                    effective_configured_scale,
                    target_dpi_scale,
                    (ref_w, ref_h),
                    (norm_target_w, norm_target_h),
                )
            } else if pending_restore_scale
                && configured_overlay_size.0 > 0
                && configured_overlay_size.1 > 0
            {
                self.scaled_by_tracking = false;
                configured_overlay_size
            } else {
                (current_overlay.width, current_overlay.height)
            };

        let total_offset_x = settings.offset_x.saturating_add(self.drag_offset.0);
        let total_offset_y = settings.offset_y.saturating_add(self.drag_offset.1);
        let native_offset_x = (f64::from(total_offset_x) * target_dpi_scale).round() as i32;
        let native_offset_y = (f64::from(total_offset_y) * target_dpi_scale).round() as i32;
        let desired = anchored_bounds(
            target.bounds,
            desired_width,
            desired_height,
            settings.anchor,
            native_offset_x,
            native_offset_y,
        );
        let desired = clamp_tracked_bounds_to_screens(desired, screens, keep_inside_screen);

        self.last_target_bounds = Some(target.bounds);
        self.last_screens = Some(screens.to_vec());
        self.last_overlay_dpi_milli = Some(overlay_dpi_milli);
        self.last_target_dpi_milli = Some(target_dpi_milli);
        self.last_applied_overlay = Some(desired);
        let bounds = (desired != current_overlay).then_some(desired);
        WindowTrackingUpdate {
            hidden_by_target: false,
            bounds,
            restore_configured_scale: pending_restore_scale,
            actively_tracking: true,
            target_level: Some((target.window_id, target.window_level)),
            persisted_offset,
        }
    }
}

/// Keep a tracked overlay on the connected displays after window resizes or
/// monitor switches. When `keep_inside_screen` is enabled the entire overlay
/// stays inside the union of displays; when it is disabled the overlay may
/// overhang an edge, but is still pulled back if it would land completely off
/// every display.
fn clamp_tracked_bounds_to_screens(
    desired: OverlayWindowBounds,
    screens: &[OverlayScreenBounds],
    keep_inside_screen: bool,
) -> OverlayWindowBounds {
    if screens.is_empty() {
        return desired;
    }
    let needs_clamp = if keep_inside_screen {
        !bounds_inside_screens(screens, desired)
    } else {
        !bounds_intersects_any_screen(screens, desired)
    };
    if needs_clamp {
        correction_for_screens(screens, desired).unwrap_or(desired)
    } else {
        desired
    }
}

fn compute_scaled_size(
    base_overlay_size: (u32, u32),
    configured_scale_percent: u16,
    target_dpi_scale: f64,
    reference_target: (f64, f64),
    current_target: (f64, f64),
) -> (u32, u32) {
    let ratio_w = current_target.0.max(1.0) / reference_target.0.max(1.0);
    let ratio_h = current_target.1.max(1.0) / reference_target.1.max(1.0);
    let ratio = (ratio_w * ratio_h).sqrt();
    let effective_scale = (f64::from(configured_scale_percent) * ratio)
        .clamp(MIN_EFFECTIVE_SCALE_PERCENT, MAX_EFFECTIVE_SCALE_PERCENT);
    let width = (f64::from(base_overlay_size.0) * effective_scale / 100.0 * target_dpi_scale)
        .round()
        .max(f64::from(MIN_OVERLAY_DIMENSION)) as u32;
    let height = (f64::from(base_overlay_size.1) * effective_scale / 100.0 * target_dpi_scale)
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
        target_with_id_and_dpi(42, x, y, width, height, 96, visible)
    }

    fn target_with_id_and_dpi(
        window_id: u64,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        dpi: u32,
        visible: bool,
    ) -> TrackedWindowInfo {
        TrackedWindowInfo {
            window_id,
            owner_name: "Code".to_owned(),
            title: "BongoCat".to_owned(),
            bounds: TrackedWindowBounds {
                x,
                y,
                width,
                height,
            },
            window_level: 0,
            dpi,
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

    fn screen(x: i32, y: i32, width: u32, height: u32) -> OverlayScreenBounds {
        OverlayScreenBounds {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn anchors_to_bottom_right_and_follows_target_movement() {
        let mut tracker = WindowTracker::default();
        let cfg = settings(WindowTrackingAnchor::BottomRight);
        let initial_overlay = OverlayWindowBounds::new(0, 0, 200, 150);
        let screens = [screen(0, 0, 1920, 1080)];

        let first = tracker.observe(
            &cfg,
            initial_overlay,
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::ZERO,
            |_, _, _| Some(target(100, 50, 800, 600, true)),
        );
        assert_eq!(
            first,
            WindowTrackingUpdate {
                hidden_by_target: false,
                bounds: Some(OverlayWindowBounds::new(700, 500, 200, 150)),
                restore_configured_scale: false,
                actively_tracking: true,
                target_level: Some((42, 0)),
                persisted_offset: None,
            }
        );

        let moved = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 500, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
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
        let screens = [screen(0, 0, 2560, 1440)];

        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::ZERO,
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );

        // Double both target dimensions -> cat doubles from 200x150 to 400x300.
        let resized = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 550, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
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
        let screens = [screen(0, 0, 1920, 1080)];

        let first = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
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
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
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
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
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
        let screens = [screen(0, 0, 1920, 1080)];

        let hidden = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 550, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::ZERO,
            |_, _, _| Some(target(100, 100, 800, 600, false)),
        );
        assert!(hidden.hidden_by_target);
        assert!(!hidden.actively_tracking);

        let restored = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 550, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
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
        let screens = [screen(0, 0, 1920, 1080)];

        let mut queries = 0_u32;
        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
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
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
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
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(500),
            |_, _, _| {
                queries += 1;
                None
            },
        );
        assert_eq!(queries, 2);
    }

    #[test]
    fn clamps_overlay_inside_screen_when_target_resize_would_push_it_offscreen() {
        let mut tracker = WindowTracker::default();
        let mut cfg = settings(WindowTrackingAnchor::BottomRight);
        cfg.offset_x = -900;
        cfg.offset_y = -500;
        let screens = [screen(0, 0, 1920, 1080)];

        // Initial large window: cat sits inside screen at (100 + 1200 - 200 - 900, 100 + 800 - 150 - 500) = (200, 250).
        let first = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::ZERO,
            |_, _, _| Some(target(100, 100, 1200, 800, true)),
        );
        assert_eq!(
            first.bounds,
            Some(OverlayWindowBounds::new(200, 250, 200, 150))
        );

        // Target shrinks to 400x300 -> unclamped anchor + offset would be negative (off-screen).
        // Clamping keeps the overlay inside the display at (0, 0).
        let shrunk = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(200, 250, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(16),
            |_, _, _| Some(target(100, 100, 400, 300, true)),
        );
        let bounds = shrunk.bounds.expect("clamped bounds returned");
        assert!(bounds_inside_screens(&screens, bounds));
        assert_eq!(bounds.x, 0);
        assert_eq!(bounds.y, 0);
        assert_eq!(shrunk.persisted_offset, None);
    }

    #[test]
    fn monitor_switch_does_not_corrupt_drag_offset_or_leave_overlay_offscreen() {
        let mut tracker = WindowTracker::default();
        let cfg = settings(WindowTrackingAnchor::BottomRight);
        let dual_screens = [screen(0, 0, 1920, 1080), screen(1920, 0, 1440, 900)];

        // Attached to a window on the secondary monitor.
        let first = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &dual_screens,
            false,
            Duration::ZERO,
            |_, _, _| Some(target(2000, 100, 1000, 700, true)),
        );
        assert_eq!(
            first.bounds,
            Some(OverlayWindowBounds::new(2800, 650, 200, 150))
        );

        // External monitor is unplugged: only the 1920x1080 display remains.
        // OS relocates the overlay to (100, 100) and moves the target window to (1200, 500, 900, 700)
        // (partially extending past the right/bottom edges of the 1920x1080 display).
        let single_screen = [screen(0, 0, 1920, 1080)];
        let after_switch = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(100, 100, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &single_screen,
            false,
            Duration::from_millis(16),
            |_, _, _| Some(target(1200, 500, 900, 700, true)),
        );
        // Must NOT infer a bogus drag offset from the OS relocation.
        assert_eq!(after_switch.persisted_offset, None);
        // Must clamp inside the remaining 1920x1080 screen.
        let clamped = after_switch.bounds.expect("clamped bounds on new monitor");
        assert!(bounds_inside_screens(&single_screen, clamped));
        assert_eq!(clamped.x + clamped.width as i32, 1920);
        assert_eq!(clamped.y + clamped.height as i32, 1080);
    }

    #[test]
    fn overlay_self_resize_does_not_infer_drag_offset() {
        let mut tracker = WindowTracker::default();
        let mut cfg = settings(WindowTrackingAnchor::BottomRight);
        cfg.scale_with_window = false;
        let screens = [screen(0, 0, 1920, 1080)];

        let first = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::ZERO,
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        assert_eq!(
            first.bounds,
            Some(OverlayWindowBounds::new(700, 550, 200, 150))
        );

        // Simulate macOS scale_percent change: height doubles from 150 -> 300 while
        // AppKit bottom-left Y stays fixed, shifting top-left Y by -150 to 400.
        let after_scale = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 400, 400, 300),
            (200, 150),
            (400, 300),
            200,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(16),
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        assert_eq!(after_scale.persisted_offset, None);
        assert_eq!(
            after_scale.bounds,
            Some(OverlayWindowBounds::new(500, 400, 400, 300))
        );
    }

    #[test]
    fn completely_offscreen_tracked_overlay_is_recovered_even_when_keep_inside_screen_is_off() {
        let mut tracker = WindowTracker::default();
        let cfg = settings(WindowTrackingAnchor::BottomRight);
        let screens = [screen(0, 0, 1920, 1080)];

        // Slight overhang is allowed when keep_inside_screen is false.
        let overhang = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            false,
            &screens,
            false,
            Duration::ZERO,
            |_, _, _| Some(target(1200, 100, 800, 600, true)),
        );
        assert_eq!(
            overhang.bounds,
            Some(OverlayWindowBounds::new(1800, 550, 200, 150))
        );

        // Completely off-screen target (e.g. stale coords after monitor switch) is still pulled back.
        let offscreen = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(1800, 550, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            false,
            &screens,
            false,
            Duration::from_millis(16),
            |_, _, _| Some(target(2400, 100, 800, 600, true)),
        );
        let recovered = offscreen.bounds.expect("recovered onto screen");
        assert!(bounds_inside_screens(&screens, recovered));
    }

    #[test]
    fn lagged_offset_echo_during_continuous_drag_does_not_bounce_back() {
        let mut tracker = WindowTracker::default();
        let cfg = settings(WindowTrackingAnchor::TopLeft);
        let screens = [screen(0, 0, 1920, 1080)];

        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::ZERO,
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );

        // First drag step -> emits (50, 30).
        let drag1 = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(150, 130, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(16),
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        assert_eq!(drag1.persisted_offset, Some((50, 30)));

        // Second drag step before echo arrives -> emits (65, 40).
        let drag2 = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(165, 140, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(32),
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        assert_eq!(drag2.persisted_offset, Some((65, 40)));

        // Lagged echo of (50, 30) arrives; overlay must stay at (165, 140).
        let mut lagged = cfg.clone();
        lagged.offset_x = 50;
        lagged.offset_y = 30;
        let after_echo = tracker.observe(
            &lagged,
            OverlayWindowBounds::new(165, 140, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(48),
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        assert_eq!(after_echo.bounds, None);

        // Final echo (65, 40) settles with zero jump.
        let mut final_cfg = cfg.clone();
        final_cfg.offset_x = 65;
        final_cfg.offset_y = 40;
        let settled = tracker.observe(
            &final_cfg,
            OverlayWindowBounds::new(165, 140, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(64),
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        assert_eq!(settled.bounds, None);

        // External reset back to (0, 0) (not in pending echoes) snaps back.
        let reset = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(165, 140, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(80),
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        assert_eq!(
            reset.bounds,
            Some(OverlayWindowBounds::new(100, 100, 200, 150))
        );
    }

    #[test]
    fn disabling_tracking_or_scale_with_window_restores_configured_size() {
        let mut tracker = WindowTracker::default();
        let cfg = settings(WindowTrackingAnchor::BottomRight);
        let screens = [screen(0, 0, 2560, 1440)];

        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::ZERO,
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        let scaled = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 550, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(16),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        assert_eq!(scaled.bounds.map(|b| (b.width, b.height)), Some((400, 300)));

        // Turning off scale_with_window restores configured (200, 150) in one step.
        let mut no_scale = cfg.clone();
        no_scale.scale_with_window = false;
        let unscaled = tracker.observe(
            &no_scale,
            OverlayWindowBounds::new(1300, 1000, 400, 300),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(32),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        assert!(unscaled.restore_configured_scale);
        assert_eq!(
            unscaled.bounds.map(|b| (b.width, b.height)),
            Some((200, 150))
        );

        // Re-enable scaling, grow again, then disable tracking completely.
        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(1500, 1150, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(48),
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 550, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(64),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        let mut disabled = cfg;
        disabled.enabled = false;
        let stopped = tracker.observe(
            &disabled,
            OverlayWindowBounds::new(1300, 1000, 400, 300),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(80),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        assert!(stopped.restore_configured_scale);
        assert!(!stopped.actively_tracking);
    }

    #[test]
    fn rebinding_to_reopened_window_resets_reference_target_size() {
        let mut tracker = WindowTracker::default();
        let cfg = settings(WindowTrackingAnchor::BottomRight);
        let screens = [screen(0, 0, 2560, 1440)];

        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::ZERO,
            |_, _, _| Some(target_with_id_and_dpi(42, 100, 100, 800, 600, 96, true)),
        );

        // Original window closes.
        let missing = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 550, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(16),
            |_, _, _| None,
        );
        assert!(!missing.actively_tracking);

        // App reopens as window_id=99 at double size (1600x1200); reference resets
        // so the cat stays at configured 100% (200x150) instead of jumping to 400x300.
        let reopened = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 550, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(600),
            |_, _, _| Some(target_with_id_and_dpi(99, 100, 100, 1600, 1200, 96, true)),
        );
        assert_eq!(
            reopened.bounds.map(|b| (b.width, b.height)),
            Some((200, 150))
        );
    }

    #[test]
    fn dpr_change_does_not_double_scale_drift_offset_or_infer_drag() {
        let mut tracker = WindowTracker::default();
        let mut cfg = settings(WindowTrackingAnchor::TopLeft);
        cfg.offset_x = 50;
        cfg.offset_y = 30;
        let screens = [screen(0, 0, 3840, 2160)];

        // Monitor A at 96 DPI (1.0x): target is 800x600 physical, cat is 200x150, offset (50, 30).
        let first = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::ZERO,
            |_, _, _| Some(target_with_id_and_dpi(42, 100, 100, 800, 600, 96, true)),
        );
        assert_eq!(
            first.bounds,
            Some(OverlayWindowBounds::new(150, 130, 200, 150))
        );

        // Move to Monitor B at 192 DPI (2.0x): physical target doubles to 1600x1200,
        // same logical size! Cat must become 400x300 (2x physical = 1x visual),
        // NOT 800x600 (4x), and offset must scale to (100, 60) physical px.
        let hidpi = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(150, 130, 200, 150),
            (200, 150),
            (200, 150),
            100,
            2000,
            true,
            &screens,
            false,
            Duration::from_millis(16),
            |_, _, _| Some(target_with_id_and_dpi(42, 200, 200, 1600, 1200, 192, true)),
        );
        assert_eq!(
            hidpi.bounds,
            Some(OverlayWindowBounds::new(300, 260, 400, 300))
        );
        assert_eq!(hidpi.persisted_offset, None);

        // Overlay DPR change alone (WM_DPICHANGED / backingScaleFactor transition)
        // must NOT be misclassified as a user drag even when screens & target are unchanged.
        let overlay_dpr_shift = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(380, 310, 400, 300),
            (200, 150),
            (200, 150),
            100,
            1500,
            true,
            &screens,
            false,
            Duration::from_millis(32),
            |_, _, _| Some(target_with_id_and_dpi(42, 200, 200, 1600, 1200, 192, true)),
        );
        assert_eq!(overlay_dpr_shift.persisted_offset, None);
        assert_eq!(
            overlay_dpr_shift.bounds,
            Some(OverlayWindowBounds::new(300, 260, 400, 300))
        );
    }

    #[test]
    fn manual_resize_rebases_reference_target_size_without_double_scaling() {
        let mut tracker = WindowTracker::default();
        let cfg = settings(WindowTrackingAnchor::BottomRight);
        let screens = [screen(0, 0, 2560, 1440)];

        // Attach at 800x600 (100% -> 200x150).
        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::ZERO,
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        // Target doubles to 1600x1200 -> cat becomes 200% (400x300).
        let doubled = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 550, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(16),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        assert_eq!(
            doubled.bounds.map(|b| (b.width, b.height)),
            Some((400, 300))
        );

        // User right-click drags to 210% (420x315). Even before config echoes
        // 210, the tracker rebases to 1600x1200 and keeps 420x315 with no jump.
        tracker.notify_manual_resize(210);
        let after_drag = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(1280, 985, 420, 315),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(32),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        assert_eq!(after_drag.bounds, None);

        // Config echo arrives (210%): still exactly 420x315 (no 2x multiplier).
        let echoed = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(1280, 985, 420, 315),
            (200, 150),
            (420, 315),
            210,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(48),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        assert_eq!(echoed.bounds, None);

        // Repro of the 25% floor bug: user scales down to 25% while already at
        // configured 25% -> rebasing lets the cat actually reach 25% (64px min).
        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(1280, 985, 420, 315),
            (200, 150),
            (64, 64),
            25,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(64),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        let target_grows = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(1636, 1236, 64, 64),
            (200, 150),
            (64, 64),
            25,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(80),
            |_, _, _| Some(target(100, 100, 3200, 2400, true)),
        );
        assert_eq!(
            target_grows.bounds.map(|b| (b.width, b.height)),
            Some((100, 75))
        );
        tracker.notify_manual_resize(25);
        let floor_rebased = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(3200, 2425, 64, 64),
            (200, 150),
            (64, 64),
            25,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(96),
            |_, _, _| Some(target(100, 100, 3200, 2400, true)),
        );
        assert_eq!(
            floor_rebased.bounds.map(|b| (b.width, b.height)),
            Some((64, 64))
        );
    }

    #[test]
    fn toggling_non_target_settings_preserves_reference_target_size() {
        let mut tracker = WindowTracker::default();
        let mut cfg = settings(WindowTrackingAnchor::BottomRight);
        let screens = [screen(0, 0, 2560, 1440)];

        // Attach at 800x600 (100% -> 200x150).
        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::ZERO,
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        // Target doubles to 1600x1200 -> cat becomes 200% (400x300).
        let doubled = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 550, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(16),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        assert_eq!(
            doubled.bounds.map(|b| (b.width, b.height)),
            Some((400, 300))
        );
        let applied = doubled.bounds.unwrap();
        tracker.record_applied_bounds(applied);

        // Toggle hide_when_target_unavailable: size must remain 400x300.
        cfg.hide_when_target_unavailable = false;
        let after_hide_toggle = tracker.observe(
            &cfg,
            applied,
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(32),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        if let Some(bounds) = after_hide_toggle.bounds {
            assert_eq!((bounds.width, bounds.height), (400, 300));
            tracker.record_applied_bounds(bounds);
        }

        // Change anchor to TopLeft: position moves, size must remain 400x300.
        cfg.anchor = WindowTrackingAnchor::TopLeft;
        let after_anchor_change = tracker.observe(
            &cfg,
            applied,
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(48),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        assert_eq!(
            after_anchor_change.bounds,
            Some(OverlayWindowBounds::new(100, 100, 400, 300))
        );
    }

    #[test]
    fn settings_scale_slider_preserves_reference_target_size() {
        let mut tracker = WindowTracker::default();
        let cfg = settings(WindowTrackingAnchor::BottomRight);
        let screens = [screen(0, 0, 2560, 1440)];

        // Attach at 800x600 (100% -> 200x150).
        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::ZERO,
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        // Target doubles to 1600x1200 -> cat becomes 200% (400x300).
        let doubled = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 550, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(16),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        let applied = doubled.bounds.unwrap();
        assert_eq!((applied.width, applied.height), (400, 300));
        tracker.record_applied_bounds(applied);

        // User moves settings slider from 100% to 110% (NOT a right-button drag).
        // Target ratio (2.0) must be preserved: base 200x150 * 110% * 2.0 = 440x330.
        let after_slider = tracker.observe(
            &cfg,
            applied,
            (200, 150),
            (220, 165),
            110,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(32),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        assert_eq!(
            after_slider.bounds.map(|b| (b.width, b.height)),
            Some((440, 330))
        );
    }

    #[test]
    fn pending_manual_resize_is_dropped_when_config_changes_or_echo_times_out() {
        let mut tracker = WindowTracker::default();
        let cfg = settings(WindowTrackingAnchor::BottomRight);
        let screens = [screen(0, 0, 2560, 1440)];

        // Attach at 800x600, then double target to 1600x1200 (400x300).
        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(0, 0, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::ZERO,
            |_, _, _| Some(target(100, 100, 800, 600, true)),
        );
        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(700, 550, 200, 150),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(16),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );

        // User right-click drags to 210% (420x315), rebasing reference to 1600x1200.
        tracker.notify_manual_resize(210);
        let _ = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(1280, 985, 420, 315),
            (200, 150),
            (200, 150),
            100,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(32),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );

        // Before 210 echoes, user changes settings slider to 150%:
        // pending 210 must be discarded immediately and 150% (300x225) applied.
        let after_slider = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(1280, 985, 420, 315),
            (200, 150),
            (300, 225),
            150,
            1000,
            true,
            &screens,
            false,
            Duration::from_millis(48),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        assert_eq!(
            after_slider.bounds.map(|b| (b.width, b.height)),
            Some((300, 225))
        );

        // Simulate publish failure: right-click drag to 240%, config stays at 150%
        // past the echo timeout -> pending must expire and fall back to 150% (300x225).
        tracker.notify_manual_resize(240);
        let during_echo = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(1220, 940, 480, 360),
            (200, 150),
            (300, 225),
            150,
            1000,
            true,
            &screens,
            false,
            Duration::from_secs(1),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        assert_eq!(during_echo.bounds, None);

        let after_timeout = tracker.observe(
            &cfg,
            OverlayWindowBounds::new(1220, 940, 480, 360),
            (200, 150),
            (300, 225),
            150,
            1000,
            true,
            &screens,
            false,
            Duration::from_secs(4),
            |_, _, _| Some(target(100, 100, 1600, 1200, true)),
        );
        assert_eq!(
            after_timeout.bounds.map(|b| (b.width, b.height)),
            Some((300, 225))
        );
    }
}
