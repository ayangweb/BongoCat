//! Coalescing an overlay drag into one placement write.
//!
//! A resize drag reports continuously and the configuration is not a hot path, so
//! only the latest value is sent, after the pointer has been still long enough. A
//! shutdown flushes whatever is pending rather than dropping it.

use super::*;

pub(crate) const OVERLAY_PLACEMENT_DEBOUNCE: Duration = Duration::from_millis(150);

#[derive(Default)]
pub(crate) struct OverlayPlacementDebouncer {
    last_sent_at: Option<Instant>,
    pending: Option<OverlayWindowBounds>,
}

impl OverlayPlacementDebouncer {
    pub(crate) fn observe(
        &mut self,
        bounds: OverlayWindowBounds,
        now: Instant,
    ) -> Option<OverlayWindowBounds> {
        self.pending = Some(bounds);
        if self
            .last_sent_at
            .is_none_or(|last| now.saturating_duration_since(last) >= OVERLAY_PLACEMENT_DEBOUNCE)
        {
            self.last_sent_at = Some(now);
            self.pending
        } else {
            None
        }
    }

    pub(crate) fn mark_sent(&mut self, bounds: OverlayWindowBounds) {
        if self.pending == Some(bounds) {
            self.pending = None;
        }
    }

    pub(crate) fn flush(&mut self, now: Instant) -> Option<OverlayWindowBounds> {
        let pending = self.pending;
        if pending.is_some() {
            self.last_sent_at = Some(now);
        }
        pending
    }
}

pub(crate) const WINDOW_TRACKING_OFFSET_DEBOUNCE: Duration = Duration::from_millis(250);

/// Coalesces continuous drag offsets into a single config write once dragging
/// settles or a debounce interval elapses.
#[derive(Default)]
pub(crate) struct WindowTrackingOffsetDebouncer {
    last_change_at: Option<Instant>,
    pending: Option<OverlayTrackingOffsetOutcome>,
}

impl WindowTrackingOffsetDebouncer {
    pub(crate) fn observe(&mut self, outcome: OverlayTrackingOffsetOutcome, now: Instant) {
        if self.pending.as_ref() != Some(&outcome) {
            self.pending = Some(outcome);
            self.last_change_at = Some(now);
        }
    }

    pub(crate) fn take_due(&mut self, now: Instant) -> Option<OverlayTrackingOffsetOutcome> {
        let last_change = self.last_change_at?;
        if now.saturating_duration_since(last_change) >= WINDOW_TRACKING_OFFSET_DEBOUNCE {
            self.last_change_at = None;
            self.pending.take()
        } else {
            None
        }
    }

    pub(crate) fn flush(&mut self) -> Option<OverlayTrackingOffsetOutcome> {
        self.last_change_at = None;
        self.pending.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offset_outcome(
        offset_x: i32,
        offset_y: i32,
        target_window_id: Option<u64>,
    ) -> OverlayTrackingOffsetOutcome {
        OverlayTrackingOffsetOutcome {
            offset_x,
            offset_y,
            target_window_id,
            target_owner_name: Some("Editor".to_owned()),
            target_window_title: Some("Doc".to_owned()),
        }
    }

    #[test]
    fn tracking_offset_debouncer_coalesces_until_settle_and_flushes() {
        let mut debouncer = WindowTrackingOffsetDebouncer::default();
        let start = Instant::now();

        debouncer.observe(offset_outcome(10, 20, Some(1)), start);
        assert_eq!(debouncer.take_due(start + Duration::from_millis(100)), None);

        let settled = offset_outcome(25, 35, Some(1));
        debouncer.observe(settled.clone(), start + Duration::from_millis(120));
        assert_eq!(debouncer.take_due(start + Duration::from_millis(300)), None);
        assert_eq!(
            debouncer.take_due(start + Duration::from_millis(370)),
            Some(settled)
        );
        assert_eq!(debouncer.take_due(start + Duration::from_secs(1)), None);

        let flushed = offset_outcome(40, 50, Some(2));
        debouncer.observe(flushed.clone(), start + Duration::from_secs(2));
        assert_eq!(debouncer.flush(), Some(flushed));
        assert_eq!(debouncer.flush(), None);
    }
}
