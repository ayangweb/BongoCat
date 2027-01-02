//! The overlay session the product drives.
//!
//! This is the adapter's public surface: start the window and the frame source,
//! hand it a runtime snapshot per tick, answer its context menu and resize
//! requests, and shut it down in order. Everything it coordinates lives in the
//! modules beside it.

use super::*;
use bongocat_plugin_hud::{HudConsumer, HudViewport, HudViewportReporter};

pub(crate) const RUNTIME_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) struct NativeOverlay {
    pub(crate) renderer: Renderer,
    pub(crate) window: OverlayWindow,
    pub(crate) presentation: OverlayPresentationState,
    /// Window opacity currently applied to the DirectComposition effect,
    /// including the hover fade. It lives here rather than on the session so
    /// replacing the native window resets it together with the renderer that
    /// carries it.
    pub(crate) applied_alpha: f32,
    pub(crate) applied_click_through: bool,
    /// The taskbar button this window was last given. The style is the
    /// shell-visible truth, so this only keeps a tick from writing it again.
    pub(crate) applied_taskbar_icon: bool,
}

impl NativeOverlay {
    pub(crate) fn create(
        frame: &RenderFrame,
        options: OverlaySessionOptions,
        bounds: Option<OverlayWindowBounds>,
        context_menu_sender: Option<SyncSender<OverlayContextMenuRequest>>,
        resize_sender: Option<SyncSender<OverlayResizeOutcome>>,
    ) -> Result<Self, OverlayError> {
        validate_options(options)?;
        let window = OverlayWindow::create(
            options,
            frame.snapshot.canvas,
            bounds,
            context_menu_sender,
            resize_sender,
        )?;
        let renderer = Renderer::create(&window, frame, options)?;
        Ok(Self {
            renderer,
            window,
            presentation: OverlayPresentationState::default(),
            applied_alpha: if options.window_mode {
                1.0
            } else {
                f32::from(options.opacity_percent) / 100.0
            },
            applied_click_through: options.click_through && !options.window_mode,
            applied_taskbar_icon: options.taskbar_icon_visible || options.window_mode,
        })
    }

    pub(crate) fn set_visible(&self, visible: bool) -> Result<(), OverlayError> {
        if visible {
            self.presentation.require_presented_frame()?;
            let was_hidden = !self.window.is_visible();
            self.window.show()?;
            if was_hidden && self.window._state.window_mode {
                // A hidden HWND can reject Present after its back buffer is
                // ready. Submit that frame immediately after showing/restoring.
                if let Err(error) = self.renderer.draw(false)
                    && !error.is_temporary_presentation_unavailable()
                {
                    return Err(error);
                }
            }
        } else if self.window.is_visible() {
            // SAFETY: the HWND is live and accessed only from its owner thread.
            let _ = unsafe { ShowWindow(self.window.hwnd, SW_HIDE) };
        }
        Ok(())
    }

    pub(crate) fn set_always_on_top(&mut self, always_on_top: bool) -> Result<(), OverlayError> {
        self.window.set_always_on_top(always_on_top)
    }

    pub(crate) fn set_click_through(&self, click_through: bool) -> Result<(), OverlayError> {
        self.window.set_click_through(click_through)
    }

    /// Give the model window a taskbar button, or take it away, in place.
    pub(crate) fn set_taskbar_icon_visible(&mut self, visible: bool) -> Result<(), OverlayError> {
        let visible = visible || self.window._state.window_mode;
        if self.applied_taskbar_icon == visible {
            return Ok(());
        }
        self.window.set_taskbar_icon_visible(visible)?;
        self.applied_taskbar_icon = visible;
        Ok(())
    }

    /// What the shell currently shows for this window's taskbar button.
    pub(crate) fn taskbar_icon_is_visible(&self) -> bool {
        self.window.taskbar_icon_is_visible()
    }

    /// Resize the existing native window and its swap-chain-backed renderer.
    pub(crate) fn resize(&mut self, bounds: OverlayWindowBounds) -> Result<(), OverlayError> {
        let visible = self.window.is_visible();
        self.window.resize(bounds)?;
        let bounds = self.window.bounds()?;
        let resized = self.renderer.resize(bounds.width, bounds.height)?;
        if visible && resized {
            // ResizeBuffers leaves a new back buffer without content until the
            // next draw. Fill it before returning to the window loop so the
            // compositor cannot show the resized HWND as a transparent frame.
            match self.draw(false) {
                Ok(()) => {}
                // The normal frame path below owns retry/backoff for a
                // temporarily occluded swap chain.
                Err(error) if error.is_temporary_presentation_unavailable() => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Apply the per-frame presentation state without replacing the window.
    ///
    /// `alpha` is the configured window opacity multiplied by the hover fade,
    /// and `click_through` is the effective pointer routing. The alpha is
    /// applied once to the completed DirectComposition visual, after all
    /// drawables have been blended. The hover hide forces pass-through on so an
    /// invisible overlay cannot swallow a click meant for whatever is
    /// underneath it.
    pub(crate) fn apply_presentation(
        &mut self,
        alpha: f32,
        click_through: bool,
    ) -> Result<(), OverlayError> {
        if alpha != self.applied_alpha {
            self.renderer.set_opacity(alpha)?;
            self.applied_alpha = alpha;
        }
        if click_through != self.applied_click_through {
            self.set_click_through(click_through)?;
            self.applied_click_through = click_through;
        }
        Ok(())
    }

    /// Adapt the window to a newly prepared model while keeping its live width.
    ///
    /// The model-switch probe updates the D3D11 model in place instead of
    /// replacing the HWND, so it applies the same canvas-aspect rule as the
    /// product session explicitly. The swap chain follows the native resize
    /// immediately, before the next frame is drawn.
    pub(crate) fn resize_for_model(&mut self, canvas: CanvasInfo) -> Result<(), OverlayError> {
        self.window._state.sizing = WindowSizing::new(canvas)
            .ok_or_else(|| OverlayError::new("model canvas has an invalid aspect ratio"))?;
        self.resize(self.window.bounds()?)
    }

    /// Match the swap chain and the mask targets to the window's current size.
    ///
    /// A right-button resize drag changes the window size directly through
    /// `SetWindowPos`, so the renderer keeps the size it was created with until
    /// this runs.
    ///
    /// Returns whether the size changed.
    pub(crate) fn sync_window_size(&mut self) -> Result<bool, OverlayError> {
        let bounds = self.window.bounds()?;
        self.renderer.resize(bounds.width, bounds.height)
    }

    pub(crate) fn draw(&mut self, verify: bool) -> Result<(), OverlayError> {
        if let Err(error) = self.renderer.draw(verify)
            && !(self.window._state.window_mode
                && !self.window.is_visible()
                && error.is_temporary_presentation_unavailable())
        {
            return Err(error);
        }
        self.presentation.record_presented_frame();
        Ok(())
    }

    /// Draw one frame and read it back as cover pixels.
    ///
    /// The window is created without `WS_VISIBLE` and a capture never calls
    /// `set_visible`, so a frame drawn here reaches the staging readback and nothing
    /// the user did not ask for reaches the screen.
    pub(crate) fn draw_capturing(&mut self, verify: bool) -> Result<CapturedFrame, OverlayError> {
        let captured = self.renderer.draw_capturing(verify)?;
        self.presentation.record_presented_frame();
        Ok(captured)
    }
}

pub(crate) struct ProductOverlaySession {
    pub(crate) overlay: NativeOverlay,
    pub(crate) runtime_client: RuntimeClient,
    pub(crate) render_consumer: RenderConsumer,
    pub(crate) _com_apartment: ComApartment,
    pub(crate) input_service: Option<WindowsInputService>,
    pub(crate) input_start_error: Option<PlatformInputError>,
    pub(crate) input_diagnostics: Option<PlatformInputDiagnostics>,
    pub(crate) input_stopped: bool,
    pub(crate) frames_presented: u64,
    pub(crate) dynamic_snapshots: u64,
    pub(crate) model_commit_rejections: u64,
    pub(crate) previous_snapshot: Arc<RenderSnapshot>,
    pub(crate) options: OverlaySessionOptions,
    pub(crate) last_frame: RenderFrame,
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
    /// Where the window reports its own size and backing scale, so the plugin
    /// service composes a layer that matches the window it will be drawn into.
    pub(crate) hud_viewport_reporter: Option<HudViewportReporter>,
    /// The plugin layer the model window draws and the hit-test data that
    /// belongs to it. It lives on the session rather than on the native overlay
    /// because the overlay is replaced on a model switch, and a panel that
    /// vanished every time the model changed would be the same flash the user
    /// sees when the layer is cleared.
    pub(crate) hud_layer: OverlayPluginLayer,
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

impl HasWindowHandle for ProductOverlaySession {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let hwnd = NonZeroIsize::new(self.overlay.window.hwnd.0 as isize)
            .ok_or(HandleError::Unavailable)?;
        let handle = Win32WindowHandle::new(hwnd);
        // SAFETY: `OverlayWindow` owns this HWND for its lifetime, and the
        // returned handle is borrowed from this session.
        Ok(unsafe { WindowHandle::borrow_raw(handle.into()) })
    }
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
        validate_options(options)?;
        let initial_frame = render_consumer
            .take_latest()
            .ok_or_else(|| OverlayError::new("runtime did not publish an initial render frame"))?;
        let token = initial_frame
            .model_commit
            .ok_or_else(|| OverlayError::new("initial render frame has no model commit token"))?;
        let com_apartment = ComApartment::initialize()?;
        let mut overlay = match NativeOverlay::create(
            &initial_frame,
            options,
            options.window_bounds,
            context_menu_sender.clone(),
            resize_sender.clone(),
        ) {
            Ok(overlay) => overlay,
            Err(error) => {
                reject_model_commit(&runtime_client, &render_consumer, token)?;
                return Err(error);
            }
        };
        // The plugin pointer route is attached after the window exists because
        // its sender has no meaning to a window that cannot yet receive a click.
        overlay.window._state.plugin_interaction_sender = hud_interaction_sender.clone();
        let mut frames_presented = 0;
        if runtime_client.snapshot().overlay_visible {
            if let Err(error) = overlay.draw(true).and_then(|()| overlay.set_visible(true)) {
                reject_model_commit(&runtime_client, &render_consumer, token)?;
                return Err(error);
            }
            frames_presented = 1;
        }
        report_model_commit(
            &runtime_client,
            &render_consumer,
            token,
            ModelCommitOutcome::Prepared,
        )?;
        let diagnostics_producer = runtime_client.platform_input_diagnostics_producer();
        let (input_service, input_start_error) =
            crate::start_platform_input(&diagnostics_producer, || {
                WindowsInputService::start_with_diagnostics(
                    input_producer,
                    cursor_producer,
                    gamepad_axis_producer,
                    diagnostics_producer.clone(),
                )
            });
        Ok(Self {
            overlay,
            runtime_client,
            render_consumer,
            _com_apartment: com_apartment,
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
            retry_backoff: FrameRetryBackoff::default(),
            context_menu_sender,
            resize_sender,
            tracking_offset_sender,
            hud_consumer,
            hud_interaction_sender,
            hud_viewport_reporter,
            hud_layer: OverlayPluginLayer::default(),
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
            pump_window_messages();
            if self.tick()? == OverlayTickOutcome::Hidden {
                break;
            }
            next_frame += frame_interval_for_maximum_fps(self.options.maximum_fps)
                .expect("product overlay stores a validated maximum FPS");
            if let Some(delay) = next_frame.checked_duration_since(Instant::now()) {
                thread::sleep(delay);
            } else {
                next_frame = Instant::now();
            }
        }
        Ok(())
    }

    pub(crate) fn tick(&mut self) -> Result<OverlayTickOutcome, OverlayError> {
        let runtime_snapshot = self.runtime_client.snapshot();
        if runtime_snapshot.state == RuntimeState::Stopped {
            return Err(OverlayError::new(
                "runtime stopped while the product overlay was active",
            ));
        }
        if self.overlay.window._state.close_requested {
            self.runtime_client
                .send(RuntimeCommand::SetOverlayVisible(false))
                .map_err(|error| OverlayError::new(error.to_string()))?;
            self.overlay.window._state.close_requested = false;
            self.overlay.set_visible(false)?;
            return Ok(OverlayTickOutcome::Hidden);
        }
        // The pointer capture mode is read fresh every frame and pushed to the
        // input service, which is the only component that sees the device's
        // relative motion. A plain store is enough: the worker re-reads it on
        // its next packet, so a missed frame costs one sample and the next one
        // restores it.
        if let Some(service) = &self.input_service {
            service.set_force_move(runtime_snapshot.cursor_settings.force_move);
        }
        let next_options = self
            .options
            .with_runtime_settings(runtime_snapshot.overlay_settings);
        if next_options != self.options {
            if self.options.requires_window_recreation(next_options) {
                let bounds = self.overlay.window.bounds()?;
                let bounds = if next_options.scale_percent != self.options.scale_percent {
                    self.overlay
                        .window
                        .bounds_for_scale(next_options.scale_percent)?
                } else {
                    bounds
                };
                let mut replacement = self.create_overlay(
                    &self.last_frame,
                    next_options,
                    Some(bounds),
                    self.context_menu_sender.clone(),
                    self.resize_sender.clone(),
                )?;
                // A replacement window has an empty GPU model, so the panel the
                // session is already drawing goes into it before the first frame
                // is presented rather than one frame later.
                // SAFETY: the renderer's device and context are used on its
                // owner thread and the layer is uploaded before the borrow ends.
                unsafe { upload_plugin_layer(&mut replacement.renderer, self.hud_layer.layer()) }
                    .map_err(windows_error("upload the plugin layer"))?;
                if runtime_snapshot.overlay_visible {
                    replacement.draw(self.frames_presented == 0)?;
                    replacement.set_visible(true)?;
                    self.frames_presented = self.frames_presented.saturating_add(1);
                }
                self.overlay = replacement;
                self.window_tracker.clear_applied_bounds();
                self.followed_window_level = None;
                self.last_window_level_sync_at = None;
            } else {
                if next_options.window_mode {
                    self.overlay.renderer.window_background_color =
                        Some(next_options.window_background_color);
                } else {
                    self.overlay.renderer.corner_radius_percent =
                        next_options.corner_radius_percent;
                    self.overlay.renderer.corner_radius = corner_radius_uniform(
                        next_options.corner_radius_percent,
                        self.overlay.renderer.width as f32,
                        self.overlay.renderer.height as f32,
                    );
                }
                if next_options.scale_percent != self.options.scale_percent
                    && !self.window_tracker.is_scaled_by_tracking()
                {
                    let bounds = self
                        .overlay
                        .window
                        .bounds_for_scale(next_options.scale_percent)?;
                    self.overlay.resize(bounds)?;
                }
                if next_options.always_on_top != self.options.always_on_top
                    && self.followed_window_level.is_none()
                {
                    self.overlay.set_always_on_top(next_options.always_on_top)?;
                }
            }
            self.options = next_options;
        }
        // A right-button resize drag changes the window size directly, so the
        // swap chain and the mask targets follow here, before anything draws
        // against them.
        let minimized = unsafe { IsIconic(self.overlay.window.hwnd) }.as_bool();
        // Recover demotion and a foreground app moving ahead within the topmost
        // band, without raising on every frame or taking keyboard focus.
        if !minimized
            && self.overlay.window.is_always_on_top()
            && self.followed_window_level.is_none()
        {
            self.overlay.window.ensure_topmost()?;
        }
        if !minimized {
            self.overlay.sync_window_size()?;
        }
        // Plugin UI rides along with the model: the newest layer is taken before
        // the frame is drawn, and the window's own size is reported at the same
        // point so the next composed layer matches it.
        self.take_plugin_layer()?;
        let now = self.session_started.elapsed();
        let tracking_update = if !minimized {
            let current = self.overlay.window.bounds()?;
            let base_size = self
                .overlay
                .window
                ._state
                .sizing
                .dimensions_for_scale(96, 100);
            let configured_bounds = self
                .overlay
                .window
                .bounds_for_scale(self.options.scale_percent)?;
            let configured_size = (configured_bounds.width, configured_bounds.height);
            let overlay_dpi = unsafe { GetDpiForWindow(self.overlay.window.hwnd) };
            let overlay_dpi_milli = if overlay_dpi == 0 {
                1000
            } else {
                (f64::from(overlay_dpi) / 96.0 * 1000.0).round() as u32
            };
            let screens = if runtime_snapshot.window_tracking_settings.enabled {
                screen_bounds_all()
            } else {
                Vec::new()
            };
            let update = self.window_tracker.observe(
                &runtime_snapshot.window_tracking_settings,
                current,
                base_size,
                configured_size,
                self.options.scale_percent,
                overlay_dpi_milli,
                self.options.keep_inside_screen,
                &screens,
                self.overlay.window.is_resize_dragging(),
                now,
                query_tracked_window,
            );
            if let Some(desired) = update.bounds {
                if desired.width == current.width && desired.height == current.height {
                    self.overlay.window.set_origin(desired)?;
                } else {
                    self.overlay.resize(desired)?;
                }
                let applied = self.overlay.window.bounds()?;
                self.window_tracker.record_applied_bounds(applied);
            } else if update.restore_configured_scale
                && (current.width != configured_size.0 || current.height != configured_size.1)
            {
                self.overlay.resize(configured_bounds)?;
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
                self.overlay
                    .window
                    .follow_window_level(target_id, target_level)?;
                self.followed_window_level = Some((target_id, target_level));
                self.last_window_level_sync_at = Some(now);
            }
        } else if self.followed_window_level.take().is_some() {
            self.last_window_level_sync_at = None;
            self.overlay.set_always_on_top(self.options.always_on_top)?;
        }
        if self.options.keep_inside_screen && !minimized && !tracking_update.actively_tracking {
            let bounds = self.overlay.window.bounds()?;
            // A box that is still outside the displays is only corrected once it
            // has been observed at rest for the settle delay, so a drag that is
            // still in progress is never interrupted.
            let correction =
                self.placement
                    .observe(bounds, self.session_started.elapsed(), screen_bounds_all);
            if let Some(correction) = correction {
                self.overlay.window.set_origin(correction)?;
            }
        }
        // Pointer routing and window opacity are applied every tick rather than
        // only when the settings change, because the hover hide and the idle
        // hide change both while the session keeps running.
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
        let next_frame = if overlay_visible {
            self.render_consumer.take_latest()
        } else {
            self.render_consumer.take_model_commit()
        };
        if let Some(frame) = next_frame {
            let model_changed = frame.model_generation != self.overlay.renderer.model_generation;
            if model_changed && !self.options.window_mode {
                let bounds = self.overlay.window.bounds()?;
                let mut replacement = match self.create_overlay(
                    &frame,
                    self.options,
                    Some(bounds),
                    self.context_menu_sender.clone(),
                    self.resize_sender.clone(),
                ) {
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
                            self.overlay.draw(self.frames_presented == 0)?;
                            self.frames_presented = self.frames_presented.saturating_add(1);
                            self.overlay.set_visible(true)?;
                            return Ok(OverlayTickOutcome::Presented);
                        }
                        return Ok(OverlayTickOutcome::Hidden);
                    }
                    Err(error) => return Err(error),
                };
                // A replacement window has an empty GPU model, so the panel the
                // session is already drawing goes into it before the first frame
                // is presented rather than one frame later.
                // SAFETY: the renderer's device and context are used on its
                // owner thread and the layer is uploaded before the borrow ends.
                unsafe { upload_plugin_layer(&mut replacement.renderer, self.hud_layer.layer()) }
                    .map_err(windows_error("upload the plugin layer"))?;
                let candidate = replacement.draw(true).and_then(|()| {
                    if overlay_visible {
                        replacement.set_visible(true)
                    } else {
                        Ok(())
                    }
                });
                if let Err(error) = candidate {
                    if let Some(token) = frame.model_commit {
                        reject_model_commit(&self.runtime_client, &self.render_consumer, token)?;
                        self.model_commit_rejections =
                            self.model_commit_rejections.saturating_add(1);
                        let _ = error;
                        if overlay_visible {
                            self.overlay.draw(self.frames_presented == 0)?;
                            self.frames_presented = self.frames_presented.saturating_add(1);
                            self.overlay.set_visible(true)?;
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
                let previous_level = self.followed_window_level.take();
                self.last_window_level_sync_at = None;
                self.overlay = replacement;
                self.window_tracker.clear_applied_bounds();
                if let Some((target_id, target_level)) = previous_level {
                    self.overlay
                        .window
                        .follow_window_level(target_id, target_level)?;
                    self.followed_window_level = Some((target_id, target_level));
                    self.last_window_level_sync_at = Some(now);
                }
                self.frames_presented = self.frames_presented.saturating_add(1);
                return Ok(if overlay_visible {
                    OverlayTickOutcome::Presented
                } else {
                    OverlayTickOutcome::Hidden
                });
            }
            match self.overlay.renderer.sync_frame(&frame) {
                Ok(switched) => {
                    if switched {
                        self.overlay.resize_for_model(frame.snapshot.canvas)?;
                        // A model switch in window mode rebuilds the GPU model,
                        // so the panel the session is drawing goes back into the
                        // new one instead of waiting for the next publication.
                        // SAFETY: the renderer's device and context are used on
                        // its owner thread and the layer is uploaded before the
                        // borrow ends.
                        unsafe {
                            upload_plugin_layer(&mut self.overlay.renderer, self.hud_layer.layer())
                        }
                        .map_err(windows_error("upload the plugin layer"))?;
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
                    debug_assert!(!switched || self.options.window_mode);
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
                Err(error) => return Err(error),
            }
        }
        if !overlay_visible {
            return Ok(OverlayTickOutcome::Hidden);
        }
        if minimized && self.overlay.window.is_visible() {
            return Ok(OverlayTickOutcome::Deferred(Duration::from_millis(100)));
        }
        match self.overlay.draw(self.frames_presented == 0) {
            Ok(()) => self.retry_backoff.record_success(),
            Err(error) if error.is_temporary_presentation_unavailable() => {
                return Ok(OverlayTickOutcome::Deferred(
                    self.retry_backoff.register_temporary_failure(),
                ));
            }
            Err(error) => return Err(error),
        }
        self.frames_presented = self.frames_presented.saturating_add(1);
        let was_visible = self.overlay.window.is_visible();
        self.overlay.set_visible(true)?;
        if !was_visible && let Some((target_id, target_level)) = tracking_update.target_level {
            self.overlay
                .window
                .follow_window_level(target_id, target_level)?;
            self.followed_window_level = Some((target_id, target_level));
            self.last_window_level_sync_at = Some(now);
        }
        Ok(OverlayTickOutcome::Presented)
    }

    pub(crate) fn window_bounds(&self) -> Result<OverlayWindowBounds, OverlayError> {
        self.overlay.window.bounds()
    }

    /// Apply `system.show_taskbar_icon` to the live model window.
    ///
    /// The applied value is recorded on the session as well as the window,
    /// because a model switch or a corner-radius change replaces the HWND and
    /// the replacement must not bring back a taskbar button the user turned
    /// off. The caller is the product's own main-thread bridge, so this is the
    /// only writer: the value is a system preference rather than runtime
    /// overlay state and never arrives through a frame.
    pub(crate) fn set_taskbar_icon_visible(&mut self, visible: bool) -> Result<(), OverlayError> {
        self.overlay.set_taskbar_icon_visible(visible)?;
        self.options.taskbar_icon_visible = visible;
        Ok(())
    }

    /// What the shell currently shows for the model window's taskbar button.
    pub(crate) fn taskbar_icon_is_visible(&self) -> bool {
        self.overlay.taskbar_icon_is_visible()
    }

    /// Take the newest plugin layer and upload it to the GPU model.
    ///
    /// A layer whose window size no longer matches the panel is dropped rather
    /// than stretched: the next composed frame matches the live size, and a
    /// stretched panel would put a plugin's buttons where its own hit testing
    /// does not expect them.
    ///
    /// The plugin service publishes a layer only when a panel's content changes,
    /// so an empty read means "keep the layer on screen" rather than "draw
    /// nothing": taking the panel down between two publications is exactly the
    /// flash the user sees as a panel that disappears.
    fn take_plugin_layer(&mut self) -> Result<(), OverlayError> {
        let width = self.overlay.renderer.width;
        let height = self.overlay.renderer.height;
        // The window reports its own numbers before the layer is drawn: the plugin
        // service composes against the newest report, so a resize is visible to it
        // on the same tick the window takes its new size. The window is
        // per-monitor DPI aware and its buffers are physical pixels, so the DPI
        // over 96 is the backing scale the panel is rasterized at.
        if let Some(reporter) = &self.hud_viewport_reporter {
            let dpi = unsafe { GetDpiForWindow(self.overlay.window.hwnd) };
            let scale = if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 } as f32;
            reporter.publish(HudViewport::new(width, height, scale));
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
            // SAFETY: the device and its immediate context belong to this
            // session's renderer and are used on its owner thread; the layer's
            // pixels are uploaded before the borrow ends.
            unsafe { upload_plugin_layer(&mut self.overlay.renderer, self.hud_layer.layer()) }
                .map_err(windows_error("upload the plugin layer"))?;
        }
        Ok(())
    }

    /// Publish the plugin hit-test data to the window procedure.
    ///
    /// The window procedure reaches its state through `GWLP_USERDATA` on this
    /// same thread, so the data is copied rather than borrowed from the session.
    fn push_plugin_targets(&mut self) {
        self.overlay.window._state.plugin_targets = self.hud_layer.targets().clone();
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
    ///
    /// `GetCursorPos` and `GetWindowRect` both report virtual-screen pixels, so
    /// unlike macOS this needs no coordinate conversion.
    pub(crate) fn update_hover_presentation(
        &mut self,
        options: OverlaySessionOptions,
        cursor: Option<CursorSample>,
        last_input_sequence: Option<u64>,
        gamepad_axis_published: u64,
        pressed_modifiers: PressedModifiers,
        input_running: bool,
    ) -> Result<(), OverlayError> {
        let bounds = self.overlay.window.bounds()?;
        // Holding the configured modifier hands the pointer back to the user: the
        // window stops passing events through and stops fading out, which is the
        // only way to reach a cat that is configured to be invisible. The hold is
        // read fresh every frame, so releasing the key restores both settings on
        // the next one without either of them being touched.
        let held = options.hold_modifier_pressed(pressed_modifiers);
        let point = cursor
            .filter(|_| input_running && (!options.click_through || held))
            .map(|sample| {
                (
                    (sample.pointer.x - f64::from(bounds.x)) as f32,
                    (sample.pointer.y - f64::from(bounds.y)) as f32,
                )
            });
        if self.hud_layer.update_pointer(point) {
            // SAFETY: the renderer and immediate context stay on their owner thread.
            unsafe { upload_plugin_layer(&mut self.overlay.renderer, self.hud_layer.layer()) }
                .map_err(windows_error("upload the hovered plugin layer"))?;
        }

        // A right-button resize drag keeps the overlay visible: the hover hide
        // fades the window out and starts passing pointer events through, which
        // would end the drag the window itself is running.
        // The pointer's own position, not the one the model follows: hover hide
        // asks whether the pointer is over the window, and `force_move`
        // accumulates the model's position from relative motion, which is only an
        // estimate of where the pointer is. Hit-testing the accumulated position
        // made the hide depend on how the mouse travelled to the window.
        let pointer_inside = !self.overlay.window.is_resize_dragging()
            && cursor.is_some_and(|sample| {
                pointer_inside_window(bounds, sample.pointer.x, sample.pointer.y)
            });
        let now = self.session_started.elapsed();
        let fade = self.hover.observe(PointerHoverObservation {
            enabled: options.hide_on_pointer_hover
                && input_running
                && !held
                && !options.window_mode,
            delay: Duration::from_millis(u64::from(options.hide_on_pointer_hover_delay_ms)),
            pointer_inside,
            now,
        });
        let idle_fade = self.idle.observe(IdleObservation {
            enabled: options.hide_on_idle && input_running && !options.window_mode,
            delay: Duration::from_millis(u64::from(options.hide_on_idle_delay_ms)),
            input_sequence: last_input_sequence,
            cursor_at: cursor.map(|sample| sample.at),
            gamepad_axis_published,
            now,
        });
        let alpha = if options.window_mode {
            1.0
        } else {
            f32::from(options.opacity_percent) / 100.0 * (fade * idle_fade) as f32
        };
        self.overlay.apply_presentation(
            alpha,
            !options.window_mode
                && ((options.click_through && !held) || self.hover.hidden() || self.idle.hidden()),
        )?;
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
        frame: &RenderFrame,
        options: OverlaySessionOptions,
        bounds: Option<OverlayWindowBounds>,
        context_menu_sender: Option<SyncSender<OverlayContextMenuRequest>>,
        resize_sender: Option<SyncSender<OverlayResizeOutcome>>,
    ) -> Result<NativeOverlay, OverlayError> {
        let mut overlay =
            NativeOverlay::create(frame, options, bounds, context_menu_sender, resize_sender)?;
        // A replacement window has no plugin pointer route of its own: the
        // interaction sender and the current hit-test data travel with it, or its
        // first click would find no control there.
        overlay.window._state.plugin_interaction_sender = self.hud_interaction_sender.clone();
        overlay.window._state.plugin_targets = self.hud_layer.targets().clone();
        let alpha = if options.window_mode {
            1.0
        } else {
            f32::from(options.opacity_percent) / 100.0
                * (self.hover.visible() * self.idle.visible()) as f32
        };
        overlay.apply_presentation(
            alpha,
            !options.window_mode
                && (options.click_through || self.hover.hidden() || self.idle.hidden()),
        )?;
        Ok(overlay)
    }

    /// Whether the model window is currently shown.
    pub(crate) fn is_visible(&self) -> bool {
        self.overlay.window.is_visible()
    }

    pub(crate) fn model_generation(&self) -> u64 {
        self.overlay.renderer.model_generation
    }

    pub(crate) fn system_termination_requested(&self) -> bool {
        self.input_service
            .as_ref()
            .is_some_and(WindowsInputService::system_termination_requested)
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
        self,
    ) -> Result<ProductOverlayReport, OverlayError> {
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
        let bounds = self.overlay.window.bounds()?;
        let placement_fully_visible =
            !self.options.keep_inside_screen || bounds_inside_screens(&screen_bounds_all(), bounds);
        Ok(ProductOverlayReport {
            frames_presented: self.frames_presented,
            placement_fully_visible,
            dynamic_snapshots: self.dynamic_snapshots,
            model_commit_rejections: self.model_commit_rejections,
            input_start_error: self.input_start_error,
            input_diagnostics: self.input_diagnostics,
            render_diagnostics: self.render_consumer.diagnostics(),
            model_generation: self.overlay.renderer.model_generation,
            drawable_count: self.overlay.renderer.model.meshes.len(),
            masked_drawable_count: self.overlay.renderer.model.masked_drawable_count,
            texture_count: self.overlay.renderer.model.textures.len(),
        })
    }
}

pub(crate) fn validate_options(options: OverlaySessionOptions) -> Result<(), OverlayError> {
    if let Some(bounds) = options.window_bounds {
        bounds.validate()?;
    }
    if !(25..=400).contains(&options.scale_percent) {
        return Err(OverlayError::new(
            "overlay scale must be between 25 and 400 percent",
        ));
    }
    if options.opacity_percent == 0 || options.opacity_percent > 100 {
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
        return Err(OverlayError::new("maximum FPS must be between 15 and 240"));
    }
    Ok(())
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
