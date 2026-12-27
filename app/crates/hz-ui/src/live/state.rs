//! What the screens remember on the device for the person (`ui.json` in the data directory, next to the core's
//! files): the onboarding steps behind (DESIGN.md §2: «each skippable and remembered locally»), the day whose
//! carry-over the person declined, the newest announcement read, what a Telegram link brought over, the sizes
//! of the last AI runs (the «≈ 40 с» of a processing card). It belongs to one login: another person starts
//! afresh, a sign-out forgets it.

use serde::{Deserialize, Serialize};

use crate::screens::settings::account::Step;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiState {
    /// Whose it is: the Keycloak `sub` (the user id for a development server without login).
    pub owner: String,
    /// The onboarding steps behind (done or skipped), by name.
    pub onboarding_done: Vec<String>,
    /// The last step is behind: the app opens on its tabs.
    pub onboarding_finished: bool,
    /// «Не переносить» for the offer of this day ("YYYY-MM-DD").
    pub carry_skipped: String,
    /// The newest announcement the person closed (`ListAnnouncements.after_id`).
    pub announcement_read: i64,
    /// Meals the Telegram link brought over («412 приёмов перенесено»).
    pub telegram_moved: u32,
    /// Seconds of the last AI runs on this device, newest last (at most 10).
    pub ai_seconds: Vec<u32>,
}

impl hz_core::storage::StateFile for UiState {
    const NAME: &'static str = "ui";
}

pub fn step_name(s: Step) -> &'static str {
    match s {
        Step::Consent => "consent",
        Step::Telegram => "telegram",
        Step::Photos => "photos",
        Step::Health => "health",
        Step::Notifications => "notifications",
        Step::Targets => "targets",
    }
}

pub fn step_of(name: &str) -> Option<Step> {
    Step::ORDER.iter().copied().find(|s| step_name(*s) == name)
}

/// The fallback of the processing card when nothing was measured yet (DESIGN.md §14 #11).
pub const DEFAULT_AI_SECONDS: u32 = 40;

impl UiState {
    pub fn fresh(owner: &str) -> Self {
        Self {
            owner: owner.to_string(),
            ..Default::default()
        }
    }

    pub fn done(&self) -> Vec<Step> {
        self.onboarding_done
            .iter()
            .filter_map(|n| step_of(n))
            .collect()
    }

    pub fn mark(&mut self, step: Step) {
        let n = step_name(step).to_string();
        if !self.onboarding_done.contains(&n) {
            self.onboarding_done.push(n);
        }
    }

    /// The median of the last runs, or 40 s.
    pub fn eta_seconds(&self) -> u32 {
        let mut v = self.ai_seconds.clone();
        if v.is_empty() {
            return DEFAULT_AI_SECONDS;
        }
        v.sort_unstable();
        v[v.len() / 2].clamp(5, 600)
    }

    pub fn record_run(&mut self, secs: u32) {
        self.ai_seconds.push(secs.clamp(1, 3600));
        let n = self.ai_seconds.len();
        if n > 10 {
            self.ai_seconds.drain(..n - 10);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_round_trip_and_the_eta_is_a_median() {
        let mut s = UiState::fresh("sub-1");
        s.mark(Step::Consent);
        s.mark(Step::Photos);
        s.mark(Step::Consent);
        assert_eq!(s.done(), vec![Step::Consent, Step::Photos]);
        for st in Step::ORDER {
            assert_eq!(step_of(step_name(st)), Some(st));
        }
        assert_eq!(s.eta_seconds(), 40);
        for v in [30, 12, 90, 25, 18] {
            s.record_run(v);
        }
        assert_eq!(s.eta_seconds(), 25);
        for _ in 0..20 {
            s.record_run(8);
        }
        assert_eq!(s.ai_seconds.len(), 10);
        assert_eq!(s.eta_seconds(), 8);
        let json = serde_json::to_string(&s).unwrap();
        let back: UiState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
        let old: UiState = serde_json::from_str(r#"{"owner":"x","gone":1}"#).unwrap();
        assert_eq!(old.owner, "x");
    }
}
