//! The error the whole crate reports through.
//!
//! One error type rather than a platform error and a renderer error, because a
//! caller asking "did the overlay work" does not care which half failed, and two
//! error types would make it ask.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OverlayErrorKind {
    Fatal,
    TemporaryPresentationUnavailable,
    #[cfg(target_os = "macos")]
    RetryableFrameFailure,
}

/// Stable, privacy-safe context for persistent logs; never includes raw error text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverlayErrorDiagnostic {
    pub phase: &'static str,
    pub code: &'static str,
    pub state: Option<&'static str>,
    pub system_code: Option<i64>,
}

#[derive(Debug, thiserror::Error)]
#[error("{detail}")]
pub struct OverlayError {
    pub(crate) kind: OverlayErrorKind,
    pub(crate) detail: String,
    diagnostic: OverlayErrorDiagnostic,
}

impl OverlayError {
    pub(crate) fn new(detail: impl Into<String>) -> Self {
        Self {
            kind: OverlayErrorKind::Fatal,
            detail: detail.into(),
            diagnostic: OverlayErrorDiagnostic {
                phase: "overlay_tick",
                code: "unexpected_error",
                state: None,
                system_code: None,
            },
        }
    }

    pub(crate) fn temporary_presentation_unavailable(detail: impl Into<String>) -> Self {
        Self {
            kind: OverlayErrorKind::TemporaryPresentationUnavailable,
            ..Self::new(detail)
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn with_diagnostic(mut self, phase: &'static str, code: &'static str) -> Self {
        self.diagnostic.phase = phase;
        self.diagnostic.code = code;
        self
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn with_system_status(mut self, state: &'static str, code: Option<i64>) -> Self {
        self.diagnostic.state = Some(state);
        self.diagnostic.system_code = code;
        self
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn retryable(mut self) -> Self {
        self.kind = OverlayErrorKind::RetryableFrameFailure;
        self
    }

    #[cfg(target_os = "macos")]
    pub(crate) const fn is_retryable_frame_failure(&self) -> bool {
        matches!(self.kind, OverlayErrorKind::RetryableFrameFailure)
    }

    pub const fn diagnostic(&self) -> OverlayErrorDiagnostic {
        self.diagnostic
    }

    pub(crate) const fn is_temporary_presentation_unavailable(&self) -> bool {
        matches!(
            self.kind,
            OverlayErrorKind::TemporaryPresentationUnavailable
        )
    }
}
