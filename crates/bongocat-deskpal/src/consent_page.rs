//! Consent page contract, independent of any UI framework.
//!
//! The settings page has to explain two orthogonal grants: the platform's own
//! input-monitoring capability (macOS TCC / Windows administrator) and this
//! product's promise to use only aggregate counts. Collapsing them into one
//! boolean loses the distinction the user needs in order to act — a user who
//! has refused the product prompt must not be told to change an OS setting,
//! and a user with no OS grant must not be offered a product switch that would
//! do nothing.
//!
//! This module is the pure decision layer behind that page. It intentionally
//! contains no GPUI type: every visible string is a localization key and every
//! control is a stable action enum. The GPUI view maps those to gpui-kit
//! components without duplicating any decision.

use crate::{ConsentState, DeskPalSave, InputActivity};

/// The platform's input-monitoring capability as the consent page needs it.
///
/// The semantics mirror `bongocat-ui-protocol::SettingsInputCapability`:
/// `name` is the platform's stable capability name (`input_monitoring` on
/// macOS, `administrator` on Windows) and is never machine- or user-specific;
/// `available` is whether this process currently holds it. This crate does not
/// depend on the protocol crate, so only the two fields the decision actually
/// reads are represented here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SystemCapability {
    pub name: &'static str,
    pub available: bool,
}

impl SystemCapability {
    /// A capability no platform has answered for yet.
    pub const UNOBSERVED: Self = Self {
        name: "unknown",
        available: false,
    };
}

impl Default for SystemCapability {
    fn default() -> Self {
        Self::UNOBSERVED
    }
}

/// The final accrual decision after combining both grants.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccrualGate {
    /// Both grants are present; input may be turned into resources.
    Allowed,
    /// The platform capability is missing, so no counts can reach this crate.
    SystemCapabilityMissing,
    /// The product prompt has not been answered yet.
    AwaitingConsent,
    /// The user declined the product prompt.
    Declined,
    /// The user withdrew a previous grant.
    Revoked,
}

impl AccrualGate {
    pub const fn allows_input(self) -> bool {
        matches!(self, Self::Allowed)
    }

    /// Localization key for the one-line status shown on the page.
    pub const fn status_key(self) -> &'static str {
        match self {
            Self::Allowed => "deskpal.consent.status.allowed",
            Self::SystemCapabilityMissing => "deskpal.consent.status.system_missing",
            Self::AwaitingConsent => "deskpal.consent.status.awaiting",
            Self::Declined => "deskpal.consent.status.declined",
            Self::Revoked => "deskpal.consent.status.revoked",
        }
    }
}

/// Combine the two grants into one decision.
///
/// The system capability is checked first because without it no input counts
/// are produced at all — offering a product switch in that state would be a
/// control that cannot possibly take effect.
pub const fn evaluate_gate(system: SystemCapability, consent: ConsentState) -> AccrualGate {
    if !system.available {
        return AccrualGate::SystemCapabilityMissing;
    }
    match consent {
        ConsentState::Granted => AccrualGate::Allowed,
        ConsentState::NotAsked => AccrualGate::AwaitingConsent,
        ConsentState::Denied => AccrualGate::Declined,
        ConsentState::Revoked => AccrualGate::Revoked,
    }
}

/// A control the consent page can expose. Each variant is a stable protocol
/// between this contract and the GPUI view; the view resolves `label_key`
/// through the translation catalog and maps the variant to a gpui-kit Button.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConsentAction {
    /// Accept the product consent prompt.
    Accept,
    /// Decline the product consent prompt.
    Decline,
    /// Withdraw a previous product grant.
    Revoke,
    /// Open the platform's own permission settings.
    OpenSystemSettings,
}

impl ConsentAction {
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Accept => "deskpal.consent.action.accept",
            Self::Decline => "deskpal.consent.action.decline",
            Self::Revoke => "deskpal.consent.action.revoke",
            Self::OpenSystemSettings => "deskpal.consent.action.open_system_settings",
        }
    }

    /// The effect of pressing this control on the product-level consent.
    /// Opening the OS settings does not answer the product prompt.
    pub const fn apply(self, state: ConsentState) -> ConsentState {
        match self {
            Self::Accept => state.respond(true),
            Self::Decline => state.respond(false),
            Self::Revoke => state.revoke(),
            Self::OpenSystemSettings => state,
        }
    }
}

/// Everything the page needs to render, as pure data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConsentPageModel {
    pub system: SystemCapability,
    pub consent: ConsentState,
    pub gate: AccrualGate,
}

impl ConsentPageModel {
    pub const fn new(system: SystemCapability, consent: ConsentState) -> Self {
        Self {
            system,
            consent,
            gate: evaluate_gate(system, consent),
        }
    }

    pub const fn title_key(&self) -> &'static str {
        "deskpal.consent.title"
    }

    /// The body text key that explains the current decision.
    pub const fn body_key(&self) -> &'static str {
        match self.gate {
            AccrualGate::Allowed => "deskpal.consent.body.allowed",
            AccrualGate::SystemCapabilityMissing => "deskpal.consent.body.system_missing",
            AccrualGate::AwaitingConsent => "deskpal.consent.body.awaiting",
            AccrualGate::Declined => "deskpal.consent.body.declined",
            AccrualGate::Revoked => "deskpal.consent.body.revoked",
        }
    }

    /// Controls shown for the current decision, in a fixed order so the view
    /// and smoke checks cannot disagree about layout.
    pub const fn actions(&self) -> &'static [ConsentAction] {
        match self.gate {
            AccrualGate::SystemCapabilityMissing => &[ConsentAction::OpenSystemSettings],
            AccrualGate::AwaitingConsent => &[ConsentAction::Accept, ConsentAction::Decline],
            AccrualGate::Declined => &[ConsentAction::Accept],
            AccrualGate::Allowed => &[ConsentAction::Revoke],
            AccrualGate::Revoked => &[ConsentAction::Accept],
        }
    }

    pub const fn allows_input(&self) -> bool {
        self.gate.allows_input()
    }
}

impl Default for ConsentPageModel {
    fn default() -> Self {
        Self::new(SystemCapability::UNOBSERVED, ConsentState::NotAsked)
    }
}

impl DeskPalSave {
    /// Apply one observation window only when the combined access gate allows
    /// it. This is layered on top of [`DeskPalSave::apply`], which still checks
    /// the product consent on its own — the two checks are ANDed, so a stale or
    /// hand-constructed gate can never credit resources on its own.
    pub fn apply_gated(
        self,
        activity: InputActivity,
        active_seconds: u64,
        gate: AccrualGate,
    ) -> Self {
        if !gate.allows_input() {
            return Self {
                consent: self.consent,
                ..self
            };
        }
        self.apply(activity, active_seconds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYSTEM_OK: SystemCapability = SystemCapability {
        name: "input_monitoring",
        available: true,
    };
    const SYSTEM_OFF: SystemCapability = SystemCapability {
        name: "input_monitoring",
        available: false,
    };

    #[test]
    fn system_capability_is_checked_before_product_consent() {
        for consent in [
            ConsentState::NotAsked,
            ConsentState::Granted,
            ConsentState::Denied,
            ConsentState::Revoked,
        ] {
            assert_eq!(
                evaluate_gate(SYSTEM_OFF, consent),
                AccrualGate::SystemCapabilityMissing
            );
        }
    }

    #[test]
    fn granted_consent_alone_is_not_enough() {
        let model = ConsentPageModel::new(SYSTEM_OFF, ConsentState::Granted);
        assert!(!model.allows_input());
        assert_eq!(model.actions(), &[ConsentAction::OpenSystemSettings]);
    }

    #[test]
    fn every_consent_state_maps_to_one_gate_when_system_is_available() {
        assert_eq!(
            evaluate_gate(SYSTEM_OK, ConsentState::Granted),
            AccrualGate::Allowed
        );
        assert_eq!(
            evaluate_gate(SYSTEM_OK, ConsentState::NotAsked),
            AccrualGate::AwaitingConsent
        );
        assert_eq!(
            evaluate_gate(SYSTEM_OK, ConsentState::Denied),
            AccrualGate::Declined
        );
        assert_eq!(
            evaluate_gate(SYSTEM_OK, ConsentState::Revoked),
            AccrualGate::Revoked
        );
    }

    #[test]
    fn only_allowed_gate_credits_resources() {
        for gate in [
            AccrualGate::SystemCapabilityMissing,
            AccrualGate::AwaitingConsent,
            AccrualGate::Declined,
            AccrualGate::Revoked,
        ] {
            assert!(!gate.allows_input());
            let save = DeskPalSave::default().apply_gated(
                InputActivity {
                    keyboard_downs: 50,
                    ..InputActivity::default()
                },
                600,
                gate,
            );
            assert_eq!(save.fish, 0);
            assert_eq!(save.calm_minutes, 0);
        }
    }

    #[test]
    fn allowed_gate_credits_through_the_existing_apply_path() {
        let save = DeskPalSave::default().respond(true).apply_gated(
            InputActivity {
                keyboard_downs: 9,
                ..InputActivity::default()
            },
            120,
            AccrualGate::Allowed,
        );
        assert_eq!(save.fish, 9);
        assert_eq!(save.calm_minutes, 2);
    }

    #[test]
    fn a_forged_allowed_gate_cannot_override_a_missing_product_grant() {
        let save = DeskPalSave::default().apply_gated(
            InputActivity {
                keyboard_downs: 100,
                ..InputActivity::default()
            },
            600,
            AccrualGate::Allowed,
        );
        assert_eq!(save.fish, 0);
        assert_eq!(save.calm_minutes, 0);
    }

    #[test]
    fn actions_match_the_state_the_user_is_in() {
        let cases = [
            (
                ConsentState::NotAsked,
                [ConsentAction::Accept, ConsentAction::Decline].as_slice(),
            ),
            (ConsentState::Denied, [ConsentAction::Accept].as_slice()),
            (ConsentState::Granted, [ConsentAction::Revoke].as_slice()),
            (ConsentState::Revoked, [ConsentAction::Accept].as_slice()),
        ];
        for (consent, expected) in cases {
            let model = ConsentPageModel::new(SYSTEM_OK, consent);
            assert_eq!(model.actions(), expected);
        }
    }

    #[test]
    fn action_transitions_keep_the_consent_machine_contract() {
        assert_eq!(
            ConsentAction::Accept.apply(ConsentState::NotAsked),
            ConsentState::Granted
        );
        assert_eq!(
            ConsentAction::Decline.apply(ConsentState::NotAsked),
            ConsentState::Denied
        );
        assert_eq!(
            ConsentAction::Revoke.apply(ConsentState::Granted),
            ConsentState::Revoked
        );
        assert_eq!(
            ConsentAction::OpenSystemSettings.apply(ConsentState::NotAsked),
            ConsentState::NotAsked
        );
    }

    #[test]
    fn every_localization_key_is_unique_within_its_family() {
        let statuses = [
            AccrualGate::Allowed.status_key(),
            AccrualGate::SystemCapabilityMissing.status_key(),
            AccrualGate::AwaitingConsent.status_key(),
            AccrualGate::Declined.status_key(),
            AccrualGate::Revoked.status_key(),
        ];
        for (i, left) in statuses.iter().enumerate() {
            assert!(!left.is_empty());
            assert!(statuses[i + 1..].iter().all(|right| left != right));
        }

        let labels = [
            ConsentAction::Accept.label_key(),
            ConsentAction::Decline.label_key(),
            ConsentAction::Revoke.label_key(),
            ConsentAction::OpenSystemSettings.label_key(),
        ];
        for (i, left) in labels.iter().enumerate() {
            assert!(!left.is_empty());
            assert!(labels[i + 1..].iter().all(|right| left != right));
        }
    }

    #[test]
    fn default_page_is_safe_until_both_grants_arrive() {
        let page = ConsentPageModel::default();
        assert_eq!(page.gate, AccrualGate::SystemCapabilityMissing);
        assert!(!page.allows_input());
        assert_eq!(page.actions(), &[ConsentAction::OpenSystemSettings]);
    }
}
