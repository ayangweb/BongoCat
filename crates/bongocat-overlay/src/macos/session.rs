//! The overlay session the product drives.
//!
//! This is the adapter's public surface: start the panel and the frame source,
//! hand it a runtime snapshot per tick, answer its context menu and resize
//! requests, and shut it down in order. Everything it coordinates lives in the
//! modules beside it.

use super::*;
use bongocat_plugin_hud::{HudConsumer, HudViewport, HudViewportReporter};

pub(crate) const RIGHT_ARROW: PhysicalKey = PhysicalKey::from_hid_usage(0x4f);

pub(crate) struct ProductOverlaySession {
    pub(crate) application: Retained<NSApplication>,
    pub(crate) overlay: NativeOverlay,
    pub(crate) runtime_client: RuntimeClient,
    pub(crate) render_consumer: RenderConsumer,
    pub(crate) input_service: Option<MacInputService>,
    pub(crate) input_start_error: Option<PlatformInputError>,
    pub(crate) input_diagnostics: Option<PlatformInputDiagnostics>,
    pub(crate) input_stopped: bool,
    pub(crate) frames_presented: u64,
    pub(crate) dynamic_snapshots: u64,
    pub(crate) model_commit_rejections: u64,
    pub(crate) previous_snapshot: Arc<RenderSnapshot>,
    pub(crate) options: OverlaySessionOptions,
    pub(crate) last_frame: RenderFrame,
    pub(crate) pending_initial_model_commit: Option<ModelCommitToken>,
    pub(crate) pending_model_frame: Option<RenderFrame>,
    pub(crate) retry_backoff: FrameRetryBackoff,
    pub(crate) context_menu_sender: Option<SyncSender<OverlayContextMenuRequest>>,
    pub(crate) resize_sender: Option<SyncSender<OverlayResizeOutcome>>,
    pub(crate) tracking_offset_sender: Option<SyncSender<OverlayTrackingOffsetOutcome>>,
    /// The newest plugin layer, consumed once per tick and drawn as the topmost
    /// layer. `None` disables plugin UI, which is what a build or a test with no
    /// plugin host looks like.
    pub(crate) hud_consumer: Option<HudConsumer>,
    /// Where a click on a plugin's control is reported.
    pub(crate) hud_interaction_sender: Option<SyncSender<OverlayPluginInteraction>>,
    /// Where the panel's own size and backing scale are reported, so the plugin
    /// service composes a layer that matches the window it will be drawn into.
    pub(crate) hud_viewport_reporter: Option<HudViewportReporter>,
    /// The plugin layer the model window draws and the hit-test data that
    /// belongs to it. It lives on the session rather than on the native overlay
    /// because the overlay is replaced on a model switch, and a panel that
    /// vanished every time the model changed would be the same flash the user
    /// sees when the layer is cleared.
    pub(crate) hud_layer: OverlayPluginLayer,
    pub(crate) right_button_monitor: Option<RightButtonMonitor>,
    pub(crate) hover: PointerHoverHide,
    /// Inactivity hide shares the session's frame tick and the hover hide's
    /// fade window: both are temporary presentation states layered on the
    /// same alpha channel, and the pointer routing treats either one as
    /// "not ours right now".
    pub(crate) idle: IdleHide,
    pub(crate) placement: OverlayPlacementConstraint,
    pub(crate) window_tracker: WindowTracker,
    pub(crate) followed_window_level: Option<(u64, i32)>,
    pub(crate) last_window_level_sync_at: Option<Duration>,
    /// Monotonic base for every time-based rule in this session. The hover fade
    /// and the placement settle delay both measure elapsed time from it, so the
    /// session needs exactly one wall-clock reading at start.
    pub(crate) session_started: Instant,
}

impl ProductOverlaySession {
    pub(crate) fn start(
        runtime_client: RuntimeClient,
        input_producer: InputProducer,
        cursor_producer: CursorProducer,
        gamepad_axis_producer: GamepadAxisProducer,
        render_consumer: RenderConsumer,
        options: OverlaySessionOptions,
        interaction_sinks: OverlayInteractionSinks,
    ) -> Result<Self, OverlayError> {
        let OverlayInteractionSinks {
            context_menu_sender,
            resize_sender,
            tracking_offset_sender,
            hud_consumer,
            hud_interaction_sender,
            hud_viewport_reporter,
        } = interaction_sinks;
        validate_product_options(options)?;
        let initial_frame = render_consumer
            .take_latest()
            .ok_or_else(|| OverlayError::new("runtime did not publish an initial render frame"))?;
        let token = initial_frame
            .model_commit
            .ok_or_else(|| OverlayError::new("initial render frame has no model commit token"))?;
        let Some(mtm) = MainThreadMarker::new() else {
            reject_model_commit(&runtime_client, &render_consumer, token)?;
            return Err(OverlayError::new(
                "macOS overlay must start on the main thread",
            ));
        };
        let application = NSApplication::sharedApplication(mtm);
        application.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        application.finishLaunching();
        let mut overlay =
            match NativeOverlay::create(mtm, &initial_frame, options, options.window_bounds) {
                Ok(overlay) => overlay,
                Err(error) => {
                    reject_model_commit(&runtime_client, &render_consumer, token)?;
                    return Err(error);
                }
            };
        let mut frames_presented = 0;
        let mut retry_backoff = FrameRetryBackoff::default();
        let mut pending_initial_model_commit = None;
        if runtime_client.snapshot().overlay_visible {
            match overlay.draw(true).and_then(|()| overlay.set_visible(true)) {
                Ok(()) => frames_presented = 1,
                Err(error)
                    if error.is_temporary_presentation_unavailable()
                        || error.is_retryable_frame_failure() =>
                {
                    pending_initial_model_commit = Some(token);
                    let _ = retry_backoff.register_temporary_failure();
                }
                Err(error) => {
                    reject_model_commit(&runtime_client, &render_consumer, token)?;
                    return Err(error);
                }
            }
        }
        if pending_initial_model_commit.is_none() {
            report_model_commit(
                &runtime_client,
                &render_consumer,
                token,
                ModelCommitOutcome::Prepared,
            )?;
        }
        let diagnostics_producer = runtime_client.platform_input_diagnostics_producer();
        let (input_service, input_start_error) =
            crate::start_platform_input(&diagnostics_producer, || {
                MacInputService::start_with_diagnostics(
                    input_producer,
                    cursor_producer,
                    gamepad_axis_producer,
                    diagnostics_producer.clone(),
                )
            });
        let (base_width, base_height) =
            default_overlay_window_dimensions(initial_frame.snapshot.canvas);
        let context_menu_monitor = install_context_menu_monitor(
            mtm,
            Retained::clone(&overlay.panel),
            ResizeBase::new(f64::from(base_width), f64::from(base_height)),
            context_menu_sender.clone(),
            resize_sender.clone(),
            hud_interaction_sender.clone(),
        );
        Ok(Self {
            application,
            overlay,
            runtime_client,
            render_consumer,
            input_service,
            input_start_error,
            input_diagnostics: None,
            input_stopped: false,
            frames_presented,
            dynamic_snapshots: 0,
            model_commit_rejections: 0,
            previous_snapshot: Arc::clone(&initial_frame.snapshot),
            options,
            last_frame: initial_frame,
            pending_initial_model_commit,
            pending_model_frame: None,
            retry_backoff,
            context_menu_sender,
            resize_sender,
            tracking_offset_sender,
            hud_consumer,
            hud_interaction_sender,
            hud_viewport_reporter,
            hud_layer: OverlayPluginLayer::default(),
            right_button_monitor: context_menu_monitor,
            hover: PointerHoverHide::default(),
            idle: IdleHide::default(),
            placement: OverlayPlacementConstraint::default(),
            window_tracker: WindowTracker::default(),
            followed_window_level: None,
            last_window_level_sync_at: None,
            session_started: Instant::now(),
        })
    }

    pub(crate) fn run_for(&mut self, duration: Duration) -> Result<(), OverlayError> {
        let started = Instant::now();
        let mut next_frame = started;
        while duration.is_zero() || started.elapsed() < duration {
            pump_application_events(&self.application);
            let outcome = self.tick()?;
            if outcome == OverlayTickOutcome::Hidden {
                break;
            }
            let interval = outcome.retry_after().unwrap_or_else(|| {
                frame_interval_for_maximum_fps(self.options.maximum_fps)
                    .expect("product overlay stores a validated maximum FPS")
            });
            if outcome.retry_after().is_some() {
                next_frame = Instant::now();
            }
            next_frame += interval;
            if let Some(delay) = next_frame.checked_duration_since(Instant::now()) {
                thread::sleep(delay);
            } else {
                next_frame = Instant::now();
            }
        }
        Ok(())
    }

    pub(crate) fn tick(&mut self) -> Result<OverlayTickOutcome, OverlayError> {
        match self.tick_frame() {
            Err(error) if error.is_retryable_frame_failure() => Ok(OverlayTickOutcome::Retrying {
                delay: self.retry_backoff.register_temporary_failure(),
                diagnostic: error.diagnostic(),
            }),
            outcome => outcome,
        }
    }

    fn tick_frame(&mut self) -> Result<OverlayTickOutcome, OverlayError> {
        let runtime_snapshot = self.runtime_client.snapshot();
        if runtime_snapshot.state == RuntimeState::Stopped {
            return Err(
                OverlayError::new("runtime stopped while the product overlay was active")
                    .with_diagnostic("runtime_snapshot", "runtime_stopped"),
            );
        }
        // A pending command can still read the model's shared buffers.
        if let Err(error) = self.overlay.poll_pending_command() {
            if !error.is_retryable_frame_failure()
                && let Some(token) = self.pending_initial_model_commit.take()
            {
                reject_model_commit(&self.runtime_client, &self.render_consumer, token)?;
            }
            return Err(error);
        }
        // The pointer capture mode is read fresh every frame and pushed to the
        // input service, which is the only component that sees the device's
        // relative motion. A plain store is enough: the worker re-reads it on
        // its next run-loop slice, so a missed frame costs one sample and the
        // next one restores it.
        if let Some(service) = &self.input_service {
            service.set_force_move(runtime_snapshot.cursor_settings.force_move);
        }
        let next_options = self
            .options
            .with_runtime_settings(runtime_snapshot.overlay_settings);
        if next_options != self.options {
            if self.options.requires_window_recreation(next_options) {
                let bounds = self.window_bounds()?;
                let bounds = if next_options.scale_percent != self.options.scale_percent
                    && !self.bounds_match_scale(bounds, next_options.scale_percent)
                {
                    bounds.rescale(self.options.scale_percent, next_options.scale_percent)
                } else {
                    bounds
                };
                let mut replacement = self.create_overlay(
                    MainThreadMarker::new().ok_or_else(|| {
                        OverlayError::new("macOS overlay settings update lost the main thread")
                    })?,
                    &self.last_frame,
                    next_options,
                    Some(bounds),
                )?;
                // A replacement window starts with an empty GPU model, so the
                // panel the session is already drawing goes into it before the
                // first frame is presented, not after.
                upload_plugin_layer(&mut replacement, self.hud_layer.layer());
                if runtime_snapshot.overlay_visible {
                    match replacement
                        .draw(self.frames_presented == 0)
                        .and_then(|()| replacement.set_visible(true))
                    {
                        Ok(()) => self.retry_backoff.record_success(),
                        Err(error) if error.is_temporary_presentation_unavailable() => {
                            return Ok(self.defer_drawable_unavailable());
                        }
                        Err(error) => {
                            self.overlay.keep_candidate_fence(&mut replacement);
                            return Err(error);
                        }
                    }
                    self.frames_presented = self.frames_presented.saturating_add(1);
                }
                self.overlay = replacement;
                self.window_tracker.clear_applied_bounds();
                self.followed_window_level = None;
                self.last_window_level_sync_at = None;
                let mtm = MainThreadMarker::new().ok_or_else(|| {
                    OverlayError::new("macOS overlay settings update lost the main thread")
                })?;
                self.refresh_right_button_monitor(mtm);
            } else {
                if next_options.scale_percent != self.options.scale_percent
                    && !self.window_tracker.is_scaled_by_tracking()
                {
                    let bounds = self.window_bounds()?;
                    let bounds = if self.bounds_match_scale(bounds, next_options.scale_percent) {
                        bounds
                    } else {
                        bounds.rescale(self.options.scale_percent, next_options.scale_percent)
                    };
                    self.overlay.resize(bounds)?;
                }
                if next_options.always_on_top != self.options.always_on_top
                    && self.followed_window_level.is_none()
                {
                    self.overlay.set_always_on_top(next_options.always_on_top);
                }
            }
            self.options = next_options;
        }
        // A right-button resize drag changes the panel frame directly, so the
        // drawable and the mask targets follow here, before anything draws
        // against them.
        self.overlay.sync_window_size()?;
        // Plugin UI rides along with the model: the newest layer is taken before
        // the frame is drawn, and the window's own size is reported at the same
        // point so the next composed layer matches it.
        self.take_plugin_layer()?;
        let mtm = MainThreadMarker::new()
            .ok_or_else(|| OverlayError::new("macOS overlay tick lost the main thread"))?;
        let now = self.session_started.elapsed();
        let tracking_update = if let Some(primary_height) = primary_screen_height(mtm) {
            let current_appkit = self.window_bounds()?;
            let current_top_left = flip_vertical_bounds(current_appkit, primary_height)?;
            let base_size = default_overlay_window_dimensions(self.last_frame.snapshot.canvas);
            let configured_size = model_window_dimensions(
                self.last_frame.snapshot.canvas,
                self.options.scale_percent,
            );
            let overlay_dpi_milli =
                (self.overlay.panel.backingScaleFactor() * 1000.0).round() as u32;
            let screens_top_left = if runtime_snapshot.window_tracking_settings.enabled {
                screen_bounds_all_top_left(mtm, primary_height)?
            } else {
                Vec::new()
            };
            let is_resize_dragging = self
                .right_button_monitor
                .as_ref()
                .is_some_and(RightButtonMonitor::is_resize_dragging);
            let update = self.window_tracker.observe(
                &runtime_snapshot.window_tracking_settings,
                current_top_left,
                base_size,
                configured_size,
                self.options.scale_percent,
                overlay_dpi_milli,
                self.options.keep_inside_screen,
                &screens_top_left,
                is_resize_dragging,
                now,
                query_tracked_window,
            );
            if let Some(desired_top_left) = update.bounds {
                let desired_appkit = flip_vertical_bounds(desired_top_left, primary_height)?;
                if desired_appkit.width == current_appkit.width
                    && desired_appkit.height == current_appkit.height
                {
                    self.overlay.set_origin(desired_appkit);
                } else {
                    self.overlay.resize(desired_appkit)?;
                }
                let applied_appkit = self.window_bounds()?;
                let applied_top_left = flip_vertical_bounds(applied_appkit, primary_height)?;
                self.window_tracker.record_applied_bounds(applied_top_left);
            } else if update.restore_configured_scale
                && (current_appkit.width != configured_size.0
                    || current_appkit.height != configured_size.1)
            {
                let top = i64::from(current_appkit.y) + i64::from(current_appkit.height);
                let restored_y =
                    top.saturating_sub(i64::from(configured_size.1))
                        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
                self.overlay.resize(OverlayWindowBounds::new(
                    current_appkit.x,
                    restored_y,
                    configured_size.0,
                    configured_size.1,
                ))?;
            }
            if let Some((offset_x, offset_y)) = update.persisted_offset
                && let Some(sender) = &self.tracking_offset_sender
            {
                let tracking = &runtime_snapshot.window_tracking_settings;
                let _ = sender.try_send(OverlayTrackingOffsetOutcome {
                    offset_x,
                    offset_y,
                    target_window_id: tracking.target_window_id,
                    target_owner_name: tracking.target_owner_name.clone(),
                    target_window_title: tracking.target_window_title.clone(),
                });
            }
            update
        } else {
            WindowTrackingUpdate::default()
        };
        if let Some((target_id, target_level)) = tracking_update.target_level {
            let needs_sync = self.followed_window_level != Some((target_id, target_level))
                || tracking_update.bounds.is_some()
                || self
                    .last_window_level_sync_at
                    .is_none_or(|last| now.saturating_sub(last) >= Duration::from_millis(100));
            if needs_sync {
                self.overlay.follow_window_level(target_id, target_level);
                self.followed_window_level = Some((target_id, target_level));
                self.last_window_level_sync_at = Some(now);
            }
        } else if self.followed_window_level.take().is_some() {
            self.last_window_level_sync_at = None;
            self.overlay.set_always_on_top(self.options.always_on_top);
        }
        if self.options.keep_inside_screen && !tracking_update.actively_tracking {
            let bounds = self.window_bounds()?;
            // A box that is still outside the displays is only corrected once it
            // has been observed at rest for the settle delay, so a drag that is
            // still in progress is never interrupted.
            let correction = self
                .placement
                .observe(bounds, self.session_started.elapsed(), || {
                    screen_bounds_all(mtm).unwrap_or_default()
                });
            if let Some(correction) = correction {
                self.overlay.set_origin(correction);
            }
        }
        // Pointer routing and window alpha are applied every tick rather than
        // only when the settings change, because the hover hide changes both
        // while the session keeps running.
        self.update_hover_presentation(
            self.options,
            runtime_snapshot.cursor.sample,
            runtime_snapshot.input.last_input_sequence,
            runtime_snapshot.gamepad_axis_transport.published,
            runtime_snapshot.input.pressed_modifiers,
            runtime_snapshot.platform_input.service_status == PlatformInputServiceStatus::Running,
        )?;
        self.options.maximum_fps = runtime_snapshot.maximum_fps;
        let overlay_visible = runtime_snapshot.overlay_visible && !tracking_update.hidden_by_target;
        if !overlay_visible {
            self.overlay.set_visible(false)?;
        }

        if let Some(token) = self.pending_initial_model_commit {
            match self.present_current_frame(true, overlay_visible) {
                Ok(()) => {
                    report_model_commit(
                        &self.runtime_client,
                        &self.render_consumer,
                        token,
                        ModelCommitOutcome::Prepared,
                    )?;
                    self.pending_initial_model_commit = None;
                    self.frames_presented = self.frames_presented.saturating_add(1);
                    return Ok(if overlay_visible {
                        OverlayTickOutcome::Presented
                    } else {
                        OverlayTickOutcome::Hidden
                    });
                }
                Err(error) if error.is_temporary_presentation_unavailable() => {
                    return Ok(self.defer_drawable_unavailable());
                }
                Err(error) if error.is_retryable_frame_failure() => return Err(error),
                Err(error) => {
                    reject_model_commit(&self.runtime_client, &self.render_consumer, token)?;
                    return Err(error);
                }
            }
        }

        let next_frame = self.pending_model_frame.take().or_else(|| {
            if overlay_visible {
                self.render_consumer.take_latest()
            } else {
                self.render_consumer.take_model_commit()
            }
        });
        if let Some(frame) = next_frame {
            let model_changed = frame.model_generation != self.overlay.model_generation;
            if model_changed {
                let bounds =
                    model_switch_window_bounds(self.window_bounds()?, frame.snapshot.canvas);
                let replacement = self.create_overlay(
                    MainThreadMarker::new().ok_or_else(|| {
                        OverlayError::new("macOS overlay model update lost the main thread")
                    })?,
                    &frame,
                    self.options,
                    Some(bounds),
                );
                let mut replacement = match replacement {
                    Ok(replacement) => replacement,
                    Err(error) if frame.model_commit.is_some() => {
                        reject_model_commit(
                            &self.runtime_client,
                            &self.render_consumer,
                            frame.model_commit.expect("checked model commit token"),
                        )?;
                        self.model_commit_rejections =
                            self.model_commit_rejections.saturating_add(1);
                        let _ = error;
                        if overlay_visible {
                            match self.present_current_frame(self.frames_presented == 0, true) {
                                Ok(()) => {}
                                Err(error) if error.is_temporary_presentation_unavailable() => {
                                    return Ok(self.defer_drawable_unavailable());
                                }
                                Err(error) => return Err(error),
                            }
                            self.frames_presented = self.frames_presented.saturating_add(1);
                            return Ok(OverlayTickOutcome::Presented);
                        }
                        return Ok(OverlayTickOutcome::Hidden);
                    }
                    Err(error) => return Err(error),
                };
                // The replacement window starts with an empty GPU model, so the
                // panel the session is already drawing goes into it before the
                // first frame is presented rather than one frame later.
                upload_plugin_layer(&mut replacement, self.hud_layer.layer());
                let candidate = match replacement.draw(true) {
                    Ok(()) => {
                        if overlay_visible {
                            replacement.set_visible(true)
                        } else {
                            Ok(())
                        }
                    }
                    Err(error) if error.is_temporary_presentation_unavailable() => {
                        self.pending_model_frame = Some(frame);
                        return Ok(self.defer_drawable_unavailable());
                    }
                    Err(error) => Err(error),
                };
                if let Err(error) = candidate {
                    if error.is_retryable_frame_failure() {
                        self.overlay.keep_candidate_fence(&mut replacement);
                        self.pending_model_frame = Some(frame);
                        return Err(error);
                    }
                    if let Some(token) = frame.model_commit {
                        reject_model_commit(&self.runtime_client, &self.render_consumer, token)?;
                        self.model_commit_rejections =
                            self.model_commit_rejections.saturating_add(1);
                        let _ = error;
                        if overlay_visible {
                            match self.present_current_frame(self.frames_presented == 0, true) {
                                Ok(()) => {}
                                Err(error) if error.is_temporary_presentation_unavailable() => {
                                    return Ok(self.defer_drawable_unavailable());
                                }
                                Err(error) => return Err(error),
                            }
                            self.frames_presented = self.frames_presented.saturating_add(1);
                            return Ok(OverlayTickOutcome::Presented);
                        }
                        return Ok(OverlayTickOutcome::Hidden);
                    }
                    return Err(error);
                }
                if let Some(token) = frame.model_commit {
                    report_model_commit(
                        &self.runtime_client,
                        &self.render_consumer,
                        token,
                        ModelCommitOutcome::Prepared,
                    )?;
                }
                if frame.snapshot.as_ref() != self.previous_snapshot.as_ref() {
                    self.dynamic_snapshots = self.dynamic_snapshots.saturating_add(1);
                }
                self.last_frame = frame.clone();
                self.previous_snapshot = frame.snapshot;
                self.retry_backoff.record_success();
                let previous_level = self.followed_window_level.take();
                self.last_window_level_sync_at = None;
                self.overlay = replacement;
                self.window_tracker.clear_applied_bounds();
                if let Some((target_id, target_level)) = previous_level {
                    self.overlay.follow_window_level(target_id, target_level);
                    self.followed_window_level = Some((target_id, target_level));
                    self.last_window_level_sync_at = Some(now);
                }
                let mtm = MainThreadMarker::new().ok_or_else(|| {
                    OverlayError::new("macOS overlay model update lost the main thread")
                })?;
                self.refresh_right_button_monitor(mtm);
                self.frames_presented = self.frames_presented.saturating_add(1);
                return Ok(if overlay_visible {
                    OverlayTickOutcome::Presented
                } else {
                    OverlayTickOutcome::Hidden
                });
            }
            match self.overlay.sync_frame(&frame) {
                Ok(switched) => {
                    if let Some(token) = frame.model_commit {
                        report_model_commit(
                            &self.runtime_client,
                            &self.render_consumer,
                            token,
                            ModelCommitOutcome::Prepared,
                        )?;
                    }
                    if frame.snapshot.as_ref() != self.previous_snapshot.as_ref() {
                        self.dynamic_snapshots = self.dynamic_snapshots.saturating_add(1);
                    }
                    debug_assert!(!switched);
                    self.last_frame = frame.clone();
                    self.previous_snapshot = frame.snapshot;
                }
                Err(error) if frame.model_commit.is_some() => {
                    reject_model_commit(
                        &self.runtime_client,
                        &self.render_consumer,
                        frame.model_commit.expect("checked model commit token"),
                    )?;
                    self.model_commit_rejections = self.model_commit_rejections.saturating_add(1);
                    let _ = error;
                }
                Err(error) => {
                    return Err(error.with_diagnostic("model_sync", "snapshot_rejected"));
                }
            }
        }
        if !overlay_visible {
            return Ok(OverlayTickOutcome::Hidden);
        }
        let was_visible = self.overlay.panel.isVisible();
        match self.present_current_frame(self.frames_presented == 0, true) {
            Ok(()) => {}
            Err(error) if error.is_temporary_presentation_unavailable() => {
                return Ok(self.defer_drawable_unavailable());
            }
            Err(error) => return Err(error),
        }
        self.frames_presented = self.frames_presented.saturating_add(1);
        if !was_visible && let Some((target_id, target_level)) = tracking_update.target_level {
            self.overlay.follow_window_level(target_id, target_level);
            self.followed_window_level = Some((target_id, target_level));
            self.last_window_level_sync_at = Some(now);
        }
        Ok(OverlayTickOutcome::Presented)
    }

    fn present_current_frame(&mut self, verify: bool, visible: bool) -> Result<(), OverlayError> {
        self.overlay.draw(verify)?;
        if visible {
            self.overlay.set_visible(true)?;
        }
        self.retry_backoff.record_success();
        Ok(())
    }

    pub(crate) fn defer_drawable_unavailable(&mut self) -> OverlayTickOutcome {
        OverlayTickOutcome::Deferred(self.retry_backoff.register_temporary_failure())
    }

    /// Advance the hover hide and push the resulting window presentation.
    ///
    /// Hover hide needs a trustworthy pointer position. A missing sample (no
    /// pointer event has arrived yet) and a platform input service that is not
    /// running both count as "not inside", so a degraded pointer pipeline can
    /// never leave the overlay stuck invisible.
    ///
    /// The hit test uses the sample's pointer position rather than the position
    /// the model follows. The two differ while `input.mouse.force_move`
    /// accumulates the model's position from relative device motion, and that
    /// accumulation is an estimate of where the pointer is — good enough to aim
    /// a model with, not exact enough to decide whether the pointer has entered
    /// the window box.
    pub(crate) fn update_hover_presentation(
        &mut self,
        options: OverlaySessionOptions,
        cursor: Option<CursorSample>,
        last_input_sequence: Option<u64>,
        gamepad_axis_published: u64,
        pressed_modifiers: PressedModifiers,
        input_running: bool,
    ) -> Result<(), OverlayError> {
        let mtm = MainThreadMarker::new()
            .ok_or_else(|| OverlayError::new("macOS overlay hover update lost the main thread"))?;
        let bounds = self.window_bounds()?;
        // Holding the configured modifier hands the pointer back to the user: the
        // window stops passing events through and stops fading out, which is the
        // only way to reach a cat that is configured to be invisible. The hold is
        // read fresh every frame, so releasing the key restores both settings on
        // the next one without either of them being touched.
        let held = options.hold_modifier_pressed(pressed_modifiers);
        let point = cursor
            .filter(|_| input_running && (!options.click_through || held))
            .and_then(|sample| appkit_pointer_position(sample.pointer, mtm))
            .map(|position| {
                let scale = self.overlay.panel.backingScaleFactor();
                (
                    ((position.x - f64::from(bounds.x)) * scale) as f32,
                    (((f64::from(bounds.y) + f64::from(bounds.height)) - position.y) * scale)
                        as f32,
                )
            });
        if self.hud_layer.update_pointer(point) {
            upload_plugin_layer(&mut self.overlay, self.hud_layer.layer());
        }

        // A right-button resize drag keeps the overlay visible: the hover hide
        // fades the window out and starts passing pointer events through, which
        // would end the drag.
        let resizing = self
            .right_button_monitor
            .as_ref()
            .is_some_and(RightButtonMonitor::is_resize_dragging);
        // The pointer's own position, not the one the model follows: hover hide
        // asks whether the pointer is over the window, and `force_move`
        // accumulates the model's position from relative motion, which is only an
        // estimate of where the pointer is.
        let pointer_inside = !resizing
            && cursor
                .and_then(|sample| appkit_pointer_position(sample.pointer, mtm))
                .is_some_and(|position| pointer_inside_window(bounds, position.x, position.y));
        let now = self.session_started.elapsed();
        let fade = self.hover.observe(PointerHoverObservation {
            enabled: options.hide_on_pointer_hover && input_running && !held,
            delay: Duration::from_millis(u64::from(options.hide_on_pointer_hover_delay_ms)),
            pointer_inside,
            now,
        });
        let idle_fade = self.idle.observe(IdleObservation {
            enabled: options.hide_on_idle && input_running,
            delay: Duration::from_millis(u64::from(options.hide_on_idle_delay_ms)),
            input_sequence: last_input_sequence,
            cursor_at: cursor.map(|sample| sample.at),
            gamepad_axis_published,
            now,
        });
        let alpha = f64::from(options.opacity_percent) / 100.0 * fade * idle_fade;
        self.overlay.apply_presentation(
            alpha,
            (options.click_through && !held) || self.hover.hidden() || self.idle.hidden(),
        );
        Ok(())
    }

    /// Create a native window that already carries the current hover fade.
    ///
    /// A replacement window is created with the configured opacity, so a
    /// resource or model change while the overlay is hover-hidden would
    /// otherwise show the new window at full opacity before the next tick could
    /// correct it.
    pub(crate) fn create_overlay(
        &self,
        mtm: MainThreadMarker,
        frame: &RenderFrame,
        options: OverlaySessionOptions,
        bounds: Option<OverlayWindowBounds>,
    ) -> Result<NativeOverlay, OverlayError> {
        let mut overlay = NativeOverlay::create(mtm, frame, options, bounds)?;
        let alpha =
            f64::from(options.opacity_percent) / 100.0 * self.hover.visible() * self.idle.visible();
        overlay.apply_presentation(
            alpha,
            options.click_through || self.hover.hidden() || self.idle.hidden(),
        );
        Ok(overlay)
    }

    pub(crate) fn window_bounds(&self) -> Result<OverlayWindowBounds, OverlayError> {
        let frame = self.overlay.panel.frame();
        OverlayWindowBounds::new(
            rounded_i32(frame.origin.x)?,
            rounded_i32(frame.origin.y)?,
            rounded_u32(frame.size.width)?,
            rounded_u32(frame.size.height)?,
        )
        .validate()
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.overlay.panel.isVisible()
    }

    pub(crate) fn model_generation(&self) -> u64 {
        self.overlay.model_generation
    }

    /// Take the newest plugin layer and upload it to the GPU model.
    ///
    /// A layer whose window size no longer matches the drawable is dropped rather
    /// than stretched: the next composed frame matches the live size, and a
    /// stretched panel would put a plugin's buttons where its own hit testing
    /// does not expect them.
    ///
    /// The plugin service publishes a layer only when a panel's content changes,
    /// so an empty read means "keep the layer on screen" rather than "draw
    /// nothing": taking the panel down between two publications is exactly the
    /// flash the user sees as a panel that disappears.
    fn take_plugin_layer(&mut self) -> Result<(), OverlayError> {
        let drawable = self.overlay.layer.drawable_size();
        let width = drawable.width.round().max(0.0) as u32;
        let height = drawable.height.round().max(0.0) as u32;
        // The window reports its own numbers before the layer is drawn: the plugin
        // service composes against the newest report, so a resize is visible to it
        // on the same tick the window takes its new size.
        if let Some(reporter) = &self.hud_viewport_reporter {
            reporter.publish(HudViewport::new(
                width,
                height,
                self.overlay.panel.backingScaleFactor() as f32,
            ));
        }
        let Some(consumer) = &self.hud_consumer else {
            return Ok(());
        };
        let change = self
            .hud_layer
            .refresh(consumer.take_latest(), width, height);
        if change.targets_replaced {
            self.push_plugin_targets();
        }
        if change.layer_replaced {
            upload_plugin_layer(&mut self.overlay, self.hud_layer.layer());
        }
        Ok(())
    }

    /// Copy the plugin hit-test data to the window monitor's own thread.
    ///
    /// The resize monitor's callback runs on the same main thread but reads a
    /// `Cell` rather than borrowing the session, so the data travels by value.
    fn push_plugin_targets(&self) {
        if let Some(monitor) = &self.right_button_monitor {
            monitor
                .state
                .plugin_targets
                .set(self.hud_layer.targets().clone());
            monitor
                .state
                .plugin_interaction_sender
                .set(self.hud_interaction_sender.clone());
        }
    }

    pub(crate) fn stop_input(&mut self) -> Result<(), OverlayError> {
        if self.input_stopped {
            return Ok(());
        }
        self.input_stopped = true;
        if let Some(service) = self.input_service.take() {
            self.input_diagnostics = Some(
                service
                    .stop()
                    .map_err(|error| OverlayError::new(error.to_string()))?,
            );
        }
        Ok(())
    }

    pub(crate) fn finish_after_runtime_shutdown(
        mut self,
    ) -> Result<ProductOverlayReport, OverlayError> {
        self.remove_right_button_monitor();
        if !self.input_stopped {
            return Err(OverlayError::new(
                "platform input must stop before the runtime",
            ));
        }
        if self.runtime_client.snapshot().state != RuntimeState::Stopped {
            return Err(OverlayError::new(
                "runtime must stop before releasing the product overlay",
            ));
        }
        while self.render_consumer.take_latest().is_some() {}
        let mtm = MainThreadMarker::new()
            .ok_or_else(|| OverlayError::new("macOS overlay shutdown lost the main thread"))?;
        let bounds = self.window_bounds()?;
        let placement_fully_visible = !self.options.keep_inside_screen
            || bounds_inside_screens(&screen_bounds_all(mtm)?, bounds);
        Ok(ProductOverlayReport {
            frames_presented: self.frames_presented,
            placement_fully_visible,
            dynamic_snapshots: self.dynamic_snapshots,
            model_commit_rejections: self.model_commit_rejections,
            input_start_error: self.input_start_error,
            input_diagnostics: self.input_diagnostics,
            render_diagnostics: self.render_consumer.diagnostics(),
            model_generation: self.overlay.model_generation,
            drawable_count: self.overlay.model.meshes.len(),
            masked_drawable_count: self.overlay.model.masked_drawable_count,
            texture_count: self.overlay.model.textures.len(),
        })
    }
}

impl HasWindowHandle for ProductOverlaySession {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let view = self
            .overlay
            .panel
            .contentView()
            .ok_or(HandleError::Unavailable)?;
        let handle = AppKitWindowHandle::new(NonNull::from(&*view).cast());
        // SAFETY: the panel retains its content view while this session and the
        // returned borrow of it remain alive.
        Ok(unsafe { WindowHandle::borrow_raw(handle.into()) })
    }
}

impl ProductOverlaySession {
    /// The window size a resize drag treats as `100%`.
    ///
    /// It is the same size the window would be created with for the current
    /// model, so a drag maps onto the scale the settings page shows, and a
    /// model switch with a different canvas aspect ratio keeps the mapping
    /// correct because the base is recomputed from the current frame.
    pub(crate) fn resize_base(&self) -> Option<ResizeBase> {
        let (width, height) = default_overlay_window_dimensions(self.last_frame.snapshot.canvas);
        ResizeBase::new(f64::from(width), f64::from(height))
    }

    /// Whether the live window box already matches a scale.
    ///
    /// A resize drag resizes the window before the scale reaches the
    /// configuration, so the in-place resize that follows the write-back must
    /// not scale the box a second time. See [`crate::bounds_match_scale`].
    pub(crate) fn bounds_match_scale(
        &self,
        bounds: OverlayWindowBounds,
        scale_percent: u16,
    ) -> bool {
        self.resize_base()
            .is_some_and(|base| crate::bounds_match_scale(bounds, base, scale_percent))
    }

    /// Re-install the right-button monitor for the current panel.
    ///
    /// A replacement window is a different panel with a different window
    /// number, so the monitor that belonged to the old one is dropped first.
    pub(crate) fn refresh_right_button_monitor(&mut self, mtm: MainThreadMarker) {
        self.remove_right_button_monitor();
        self.right_button_monitor = install_context_menu_monitor(
            mtm,
            Retained::clone(&self.overlay.panel),
            self.resize_base(),
            self.context_menu_sender.clone(),
            self.resize_sender.clone(),
            self.hud_interaction_sender.clone(),
        );
        // A replacement panel needs the current hit-test data straight away, or
        // its first click would find no control there.
        self.push_plugin_targets();
    }

    pub(crate) fn remove_right_button_monitor(&mut self) {
        if let Some(monitor) = self.right_button_monitor.take() {
            // SAFETY: this monitor was created by NSEvent for this session and is
            // removed on the AppKit main thread before its callback state drops.
            unsafe { NSEvent::removeMonitor(&monitor.token) };
        }
    }
}

impl Drop for ProductOverlaySession {
    fn drop(&mut self) {
        self.remove_right_button_monitor();
    }
}

pub(crate) fn reject_model_commit(
    runtime_client: &RuntimeClient,
    render_consumer: &RenderConsumer,
    token: ModelCommitToken,
) -> Result<(), OverlayError> {
    report_model_commit(
        runtime_client,
        render_consumer,
        token,
        ModelCommitOutcome::Rejected(ModelCommitErrorCode::ResourcePreparationFailed),
    )
}

pub(crate) fn report_model_commit(
    runtime_client: &RuntimeClient,
    render_consumer: &RenderConsumer,
    token: ModelCommitToken,
    outcome: ModelCommitOutcome,
) -> Result<(), OverlayError> {
    render_consumer
        .report_model_commit(ModelCommitFeedback { token, outcome })
        .map_err(|error| OverlayError::new(error.to_string()))?;
    let completed = runtime_client
        .wait_for_command(token.command_sequence, RUNTIME_TIMEOUT)
        .ok_or_else(|| OverlayError::new("runtime did not finish the model commit"))?;
    let failure = completed
        .last_command_failure
        .filter(|failure| failure.sequence == token.command_sequence);
    match (outcome, failure) {
        (ModelCommitOutcome::Prepared, None)
        | (
            ModelCommitOutcome::Rejected(ModelCommitErrorCode::ResourcePreparationFailed),
            Some(bongocat_runtime::RuntimeCommandFailure {
                code: RuntimeRenderErrorCode::GpuPreparationFailed,
                ..
            }),
        ) => Ok(()),
        (ModelCommitOutcome::Prepared, Some(failure)) => Err(OverlayError::new(format!(
            "runtime rejected prepared model generation: {:?}",
            failure.code
        ))),
        (ModelCommitOutcome::Rejected(_), None) => Err(OverlayError::new(
            "runtime committed a renderer-rejected model generation",
        )),
        (ModelCommitOutcome::Rejected(_), Some(failure)) => Err(OverlayError::new(format!(
            "runtime reported the wrong model rejection: {:?}",
            failure.code
        ))),
    }
}

pub(crate) fn validate_product_options(options: OverlaySessionOptions) -> Result<(), OverlayError> {
    if let Some(bounds) = options.window_bounds {
        bounds.validate()?;
    }
    if !(25..=400).contains(&options.scale_percent) {
        return Err(OverlayError::new(
            "overlay scale must be between 25 and 400 percent",
        ));
    }
    if !(1..=100).contains(&options.opacity_percent) {
        return Err(OverlayError::new(
            "overlay opacity must be between 1 and 100 percent",
        ));
    }
    if options.corner_radius_percent > MAXIMUM_CORNER_RADIUS_PERCENT {
        return Err(OverlayError::new(
            "overlay corner radius must be between 0 and 50 percent",
        ));
    }
    if options.hide_on_pointer_hover_delay_ms > MAXIMUM_HIDE_ON_POINTER_HOVER_DELAY_MS {
        return Err(OverlayError::new(
            "overlay hover hide delay must be between 0 and 60000 milliseconds",
        ));
    }
    if options.hide_on_idle_delay_ms > MAXIMUM_HIDE_ON_IDLE_DELAY_MS {
        return Err(OverlayError::new(
            "overlay idle hide delay must be between 0 and 600000 milliseconds",
        ));
    }
    if !maximum_fps_is_valid(options.maximum_fps) {
        return Err(OverlayError::new("overlay FPS must be between 15 and 240"));
    }
    Ok(())
}
