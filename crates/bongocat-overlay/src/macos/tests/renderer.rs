//! Fitting a model into the window without distorting it.

use super::*;

#[test]
fn model_transform_preserves_aspect_ratio() {
    let canvas = CanvasInfo {
        width: 2048.0,
        height: 2048.0,
        origin_x: 1024.0,
        origin_y: 1024.0,
        pixels_per_unit: 1024.0,
    };
    assert_eq!(
        model_transform(ModelBounds::from_canvas(canvas), 800.0, 800.0, false),
        [1.0, 1.0, -0.0, -0.0]
    );
    assert_eq!(
        model_transform(ModelBounds::from_canvas(canvas), 1600.0, 800.0, false),
        [0.5, 1.0, -0.0, -0.0]
    );
    assert_eq!(
        model_transform(ModelBounds::from_canvas(canvas), 800.0, 800.0, true),
        [-1.0, 1.0, 0.0, -0.0]
    );
}

#[test]
fn metal_power_transition_errors_can_retry_but_invalid_resources_cannot() {
    for code in [
        MTLCommandBufferError::NotPermitted,
        MTLCommandBufferError::Timeout,
    ] {
        let error = metal_command_failure(MTLCommandBufferStatus::Error, Some(code as i64));
        assert!(error.is_retryable_frame_failure());
        assert_eq!(error.diagnostic().system_code, Some(code as i64));
    }
    let error = metal_command_failure(
        MTLCommandBufferStatus::Error,
        Some(MTLCommandBufferError::InvalidResource as i64),
    );
    assert!(!error.is_retryable_frame_failure());
    assert_eq!(error.diagnostic().phase, "metal_command_buffer");
    assert_eq!(error.diagnostic().state, Some("error"));
    assert!(
        !metal_command_failure(MTLCommandBufferStatus::Error, None).is_retryable_frame_failure()
    );
}

#[test]
fn unretired_metal_command_is_distinct_from_a_terminal_failure() {
    let error = metal_command_failure(MTLCommandBufferStatus::Scheduled, None);
    assert!(error.is_retryable_frame_failure());
    assert_eq!(error.diagnostic().code, "completion_pending");
    assert_eq!(error.diagnostic().state, Some("scheduled"));
}
