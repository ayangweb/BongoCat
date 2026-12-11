#![forbid(unsafe_code)]

//! Desk Pal M0: turn platform input counts into fish food, under consent.
//!
//! This crate is deliberately independent of GPUI, platforms, Cubism, config
//! and runtime. It consumes only aggregate counters that carry neither key
//! identity, text, pointer coordinates nor window titles. The upstream
//! `InputDiagnostics` already exposes exactly that vocabulary; this crate never
//! sees an individual event and therefore cannot leak one into a save file.
//!
//! Every rule is a pure function with a fixed numeric contract so the same
//! counters always produce the same ledger, which keeps the logic testable
//! without a desktop session.

use serde::{Deserialize, Serialize};

mod consent_page;

pub use consent_page::{
    AccrualGate, ConsentAction, ConsentPageModel, SystemCapability, evaluate_gate,
};

/// Current on-disk contract. A document with any other version is rejected by
/// [`DeskPalSave::decode`] rather than silently migrated.
pub const SAVE_SCHEMA_VERSION: u32 = 1;

/// Maximum fish food credited for one observation window.
///
/// Bounds the influence of a single large delta (for example after a locked
/// session) without discarding the rest of the ledger.
pub const WINDOW_FISH_CAP: u64 = 240;

/// Calm minutes earned per active minute, capped by [`CALM_MINUTES_CAP`].
pub const CALM_PER_ACTIVE_MINUTE: u64 = 1;
pub const CALM_MINUTES_CAP: u64 = 90;

/// Aggregate input activity over one observation window.
///
/// The fields mirror the non-identifying counters upstream already exposes:
/// keyboard downs, mouse button downs and gamepad button edges. No field can
/// carry which key was pressed or what the user typed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct InputActivity {
    pub keyboard_downs: u64,
    pub mouse_downs: u64,
    pub gamepad_edges: u64,
}

impl InputActivity {
    /// Credit weights for each counter. Kept as one table so the accounting
    /// rule and its tests cannot drift apart.
    pub const WEIGHTS: InputWeights = InputWeights {
        keyboard: 1,
        mouse: 1,
        gamepad: 2,
    };

    /// Compute the activity between two monotonic snapshots.
    ///
    /// A counter that moved backwards means the producer reset (session lock,
    /// sleep, service restart). In that case there is no trustworthy delta, so
    /// the function returns `None` and the caller credits nothing for the
    /// window instead of inventing a large number.
    pub fn delta(previous: Self, current: Self) -> Option<Self> {
        let keyboard = current
            .keyboard_downs
            .checked_sub(previous.keyboard_downs)?;
        let mouse = current.mouse_downs.checked_sub(previous.mouse_downs)?;
        let gamepad = current.gamepad_edges.checked_sub(previous.gamepad_edges)?;
        Some(Self {
            keyboard_downs: keyboard,
            mouse_downs: mouse,
            gamepad_edges: gamepad,
        })
    }

    /// Fish food for this activity, saturated at [`WINDOW_FISH_CAP`].
    pub fn fish(self) -> u64 {
        let weights = Self::WEIGHTS;
        self.keyboard_downs
            .saturating_mul(weights.keyboard)
            .saturating_add(self.mouse_downs.saturating_mul(weights.mouse))
            .saturating_add(self.gamepad_edges.saturating_mul(weights.gamepad))
            .min(WINDOW_FISH_CAP)
    }

    /// Total counted actions in the window.
    pub fn total(self) -> u64 {
        self.keyboard_downs
            .saturating_add(self.mouse_downs)
            .saturating_add(self.gamepad_edges)
    }
}

/// Fixed per-source weights. Gamepad edges are worth two because the upstream
/// counter records a physical button edge rather than a filtered press.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InputWeights {
    pub keyboard: u64,
    pub mouse: u64,
    pub gamepad: u64,
}

/// Whether the user has granted this product permission to use input counts.
///
/// The platform's own accessibility or input-monitoring grant is separate and
/// remains queried by upstream. This consent is the product-level promise that
/// only aggregate counts are used; it is stored locally and can be revoked.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsentState {
    #[default]
    NotAsked,
    Granted,
    Denied,
    Revoked,
}

impl ConsentState {
    /// Whether input may be turned into fish food in this state.
    pub const fn allows_input(self) -> bool {
        matches!(self, Self::Granted)
    }

    /// Revoke a previous grant. Denying before asking is recorded as `Denied`
    /// so the UI can tell "never asked" from "asked and refused".
    pub const fn respond(self, accept: bool) -> Self {
        if accept { Self::Granted } else { Self::Denied }
    }

    /// Withdraw consent. A user who never granted stays `NotAsked`.
    pub const fn revoke(self) -> Self {
        match self {
            Self::Granted => Self::Revoked,
            other => other,
        }
    }
}

/// Persisted Desk Pal state. Only totals and consent are stored: no events,
/// no timestamps tied to a person, no key identities.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct DeskPalSave {
    pub schema_version: u32,
    pub consent: ConsentState,
    pub fish: u64,
    pub calm_minutes: u64,
}

impl Default for DeskPalSave {
    fn default() -> Self {
        Self {
            schema_version: SAVE_SCHEMA_VERSION,
            consent: ConsentState::NotAsked,
            fish: 0,
            calm_minutes: 0,
        }
    }
}

impl DeskPalSave {
    /// Strict decode: an unknown schema version is refused rather than guessed.
    pub fn decode(json: &str) -> Result<Self, &'static str> {
        let save: Self = serde_json::from_str(json).map_err(|_| "invalid deskpal save")?;
        if save.schema_version != SAVE_SCHEMA_VERSION {
            return Err("unsupported deskpal save version");
        }
        Ok(save)
    }

    /// Encode with the current schema version.
    pub fn encode(&self) -> Result<String, &'static str> {
        serde_json::to_string(self).map_err(|_| "cannot encode deskpal save")
    }

    /// Apply one observation window. This is a pure function: the caller owns
    /// the previous snapshot and stores the returned value.
    ///
    /// `active_seconds` counts seconds the desktop session was active in the
    /// window. Calm minutes are credited only when consent is granted.
    pub fn apply(self, activity: InputActivity, active_seconds: u64) -> Self {
        if !self.consent.allows_input() {
            return Self {
                consent: self.consent,
                ..self
            };
        }
        let calm = (active_seconds / 60)
            .saturating_mul(CALM_PER_ACTIVE_MINUTE)
            .min(CALM_MINUTES_CAP);
        Self {
            fish: self.fish.saturating_add(activity.fish()),
            calm_minutes: self.calm_minutes.saturating_add(calm),
            ..self
        }
    }

    /// Clear all earned resources while keeping the consent decision.
    pub fn clear_resources(self) -> Self {
        Self {
            fish: 0,
            calm_minutes: 0,
            ..self
        }
    }

    /// Record the product-level consent answer.
    pub fn respond(self, accept: bool) -> Self {
        Self {
            consent: self.consent.respond(accept),
            ..self
        }
    }

    /// Withdraw consent and stop all accrual.
    pub fn revoke(self) -> Self {
        Self {
            consent: self.consent.revoke(),
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_refuses_a_reset_instead_of_crediting_a_huge_window() {
        let previous = InputActivity {
            keyboard_downs: 900,
            mouse_downs: 20,
            gamepad_edges: 3,
        };
        let current = InputActivity {
            keyboard_downs: 5,
            mouse_downs: 21,
            gamepad_edges: 4,
        };
        assert_eq!(InputActivity::delta(previous, current), None);
    }

    #[test]
    fn delta_uses_monotonic_differences() {
        let previous = InputActivity {
            keyboard_downs: 10,
            mouse_downs: 7,
            gamepad_edges: 2,
        };
        let current = InputActivity {
            keyboard_downs: 15,
            mouse_downs: 9,
            gamepad_edges: 5,
        };
        assert_eq!(
            InputActivity::delta(previous, current),
            Some(InputActivity {
                keyboard_downs: 5,
                mouse_downs: 2,
                gamepad_edges: 3,
            })
        );
    }

    #[test]
    fn fish_weights_and_cap_are_explicit() {
        let activity = InputActivity {
            keyboard_downs: 10,
            mouse_downs: 4,
            gamepad_edges: 3,
        };
        assert_eq!(activity.fish(), 10 + 4 + 6);
        let huge = InputActivity {
            keyboard_downs: u64::MAX,
            mouse_downs: u64::MAX,
            gamepad_edges: u64::MAX,
        };
        assert_eq!(huge.fish(), WINDOW_FISH_CAP);
    }

    #[test]
    fn consent_gates_all_accrual() {
        let activity = InputActivity {
            keyboard_downs: 12,
            mouse_downs: 3,
            gamepad_edges: 1,
        };
        for state in [
            ConsentState::NotAsked,
            ConsentState::Denied,
            ConsentState::Revoked,
        ] {
            let save = DeskPalSave {
                consent: state,
                ..DeskPalSave::default()
            };
            let next = save.apply(activity, 600);
            assert_eq!(next.fish, 0);
            assert_eq!(next.calm_minutes, 0);
        }
        let granted = DeskPalSave::default().respond(true);
        let next = granted.apply(activity, 120);
        assert_eq!(next.fish, 17);
        assert_eq!(next.calm_minutes, 2);
    }

    #[test]
    fn consent_transitions_are_stable() {
        assert_eq!(ConsentState::NotAsked.respond(true), ConsentState::Granted);
        assert_eq!(ConsentState::NotAsked.respond(false), ConsentState::Denied);
        assert_eq!(ConsentState::Granted.revoke(), ConsentState::Revoked);
        assert_eq!(ConsentState::Denied.revoke(), ConsentState::Denied);
        assert_eq!(ConsentState::NotAsked.revoke(), ConsentState::NotAsked);
    }

    #[test]
    fn save_round_trips_and_rejects_unknown_versions() {
        let save = DeskPalSave::default().respond(true).apply(
            InputActivity {
                keyboard_downs: 5,
                mouse_downs: 2,
                gamepad_edges: 0,
            },
            60,
        );
        let json = save.encode().expect("encode");
        assert_eq!(DeskPalSave::decode(&json), Ok(save.clone()));
        let future = json.replace(
            &format!("\"schema_version\":{SAVE_SCHEMA_VERSION}"),
            "\"schema_version\":99",
        );
        assert_eq!(
            DeskPalSave::decode(&future),
            Err("unsupported deskpal save version")
        );
    }

    #[test]
    fn clearing_keeps_consent_but_drops_resources() {
        let save = DeskPalSave::default().respond(true).apply(
            InputActivity {
                keyboard_downs: 9,
                ..InputActivity::default()
            },
            60,
        );
        let cleared = save.clear_resources();
        assert_eq!(cleared.consent, ConsentState::Granted);
        assert_eq!(cleared.fish, 0);
        assert_eq!(cleared.calm_minutes, 0);
    }

    #[test]
    fn calm_is_capped() {
        let save = DeskPalSave::default()
            .respond(true)
            .apply(InputActivity::default(), 60 * 1000);
        assert_eq!(save.calm_minutes, CALM_MINUTES_CAP);
    }
}
