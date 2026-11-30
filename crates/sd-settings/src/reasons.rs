//! "No-lift reasons" (Automation tab): whether the overlay is told why a lift was turned down, the
//! federation whose wording is the starting point, and the nine label and detail pairs (squat,
//! bench, deadlift by red, blue, yellow card).
//!
//! The defaults are `design/referee-cards.md`'s, checked against the USA Powerlifting Rulebook
//! 2026.2 and the 2026 IPF Technical Rulebook. A label is what a theme pack prints (at most
//! [`LABEL_MAX`] characters); a detail is a sentence for commentators. Missing in older files,
//! which load with the USA Powerlifting wording and the rule on.

use sd_model::{Card, Lift};
use serde::{Deserialize, Serialize};

/// The most characters a label may have.
pub const LABEL_MAX: usize = 28;

/// The federation whose rulebook the wording follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    #[default]
    Usapl,
    Ipf,
}

impl Preset {
    pub const ALL: [Preset; 2] = [Preset::Usapl, Preset::Ipf];

    /// "USA Powerlifting", "IPF".
    pub fn name(self) -> &'static str {
        match self {
            Preset::Usapl => "USA Powerlifting",
            Preset::Ipf => "IPF",
        }
    }
}

/// One card's wording.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reason {
    pub label: String,
    pub detail: String,
}

/// One lift's three cards.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiftReasons {
    pub red: Reason,
    pub blue: Reason,
    pub yellow: Reason,
}

impl LiftReasons {
    pub fn of(&self, card: Card) -> &Reason {
        match card {
            Card::Red => &self.red,
            Card::Blue => &self.blue,
            Card::Yellow => &self.yellow,
        }
    }

    pub fn of_mut(&mut self, card: Card) -> &mut Reason {
        match card {
            Card::Red => &mut self.red,
            Card::Blue => &mut self.blue,
            Card::Yellow => &mut self.yellow,
        }
    }
}

/// The whole setting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NoLiftReasons {
    /// "Show why a lift was turned down": off sends no card and no reason to the overlay.
    pub show: bool,
    pub preset: Preset,
    pub squat: LiftReasons,
    pub bench: LiftReasons,
    pub dead: LiftReasons,
}

impl Default for NoLiftReasons {
    fn default() -> Self {
        NoLiftReasons::preset(Preset::Usapl)
    }
}

fn r(label: &str, detail: &str) -> Reason {
    Reason { label: label.to_string(), detail: detail.to_string() }
}

impl NoLiftReasons {
    /// The rule on, with `preset`'s wording.
    pub fn preset(preset: Preset) -> NoLiftReasons {
        let mut n = NoLiftReasons {
            show: true,
            preset,
            squat: LiftReasons {
                red: r("Depth", "The hip crease did not go below the top of the knees."),
                blue: r(
                    "Lockout, bounce or bar dip",
                    "Knees not locked at the start or finish, a double bounce or second recovery attempt, or the bar dipping on the way up.",
                ),
                yellow: r(
                    "Failed or technical fault",
                    "Yellow covers a lift that was not completed, foot movement, a missed signal, spotter contact, or a dropped bar.",
                ),
            },
            bench: LiftReasons {
                red: r("Bar not to chest", "The bar was not lowered to the chest or abdomen, or it touched the belt."),
                blue: r("Bar dip or lockout", "The bar dipped during the press, or the elbows were not locked at the start or finish."),
                yellow: r(
                    "Failed or technical fault",
                    "Yellow covers a press that was not completed, heaving, a change of position, a missed signal, foot or spotter contact, or a dropped bar.",
                ),
            },
            dead: LiftReasons {
                red: r("Lockout", "The knees were not locked or the shoulders were not back at the finish."),
                blue: r("Bar dip or hitching", "The bar dipped before the finish, or was supported on the thighs."),
                yellow: r(
                    "Failed or technical fault",
                    "Yellow covers a pull that was not completed, lowering before the signal, losing control on the way down, or foot movement.",
                ),
            },
        };
        if preset == Preset::Ipf {
            // `design/referee-cards.md`, "IPF differences".
            n.bench.red = r("Bar or elbow depth", "The bar was not lowered to the chest or abdomen, it touched the belt, or the elbows did not come level with or below the shoulders.");
            n.bench.blue = r("Bar dip or lockout", "The bar dipped during the press, or the arms were not locked before the start command or at the finish.");
            n.bench.yellow = r(
                "Failed or technical fault",
                "Yellow covers a press that was not completed, heaving or an upper-body thrust, raising the head, a change of position, a missed signal, or foot contact.",
            );
            n.dead.yellow = r(
                "Failed or technical fault",
                "Yellow covers a pull that was not completed, lowering before the signal, returning the bar without control, or foot movement.",
            );
        }
        n
    }

    pub fn of(&self, lift: Lift) -> &LiftReasons {
        match lift {
            Lift::Squat => &self.squat,
            Lift::Bench => &self.bench,
            Lift::Dead => &self.dead,
        }
    }

    pub fn of_mut(&mut self, lift: Lift) -> &mut LiftReasons {
        match lift {
            Lift::Squat => &mut self.squat,
            Lift::Bench => &mut self.bench,
            Lift::Dead => &mut self.dead,
        }
    }

    /// (label, detail) for a card on a lift: the label trimmed and cut to [`LABEL_MAX`]
    /// characters; an empty label falls back to the preset's.
    pub fn text(&self, lift: Lift, card: Card) -> (String, String) {
        let own = self.of(lift).of(card);
        let fallback = || NoLiftReasons::preset(self.preset).of(lift).of(card).clone();
        let label = if own.label.trim().is_empty() { fallback().label } else { own.label.clone() };
        let detail = if own.detail.trim().is_empty() { fallback().detail } else { own.detail.clone() };
        (cut(&label), detail.trim().to_string())
    }

    /// The nine labels and details as the preset words them (the rule's switch is kept).
    pub fn reset(&mut self) {
        let show = self.show;
        *self = NoLiftReasons { show, ..NoLiftReasons::preset(self.preset) };
    }
}

/// `label` trimmed and cut to [`LABEL_MAX`] characters.
pub fn cut(label: &str) -> String {
    let cut: String = label.trim().chars().take(LABEL_MAX).collect();
    cut.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_design_documents_wording() {
        let n = NoLiftReasons::default();
        assert!(n.show);
        assert_eq!(n.preset, Preset::Usapl);
        let labels: Vec<&str> = [Lift::Squat, Lift::Bench, Lift::Dead].iter().flat_map(|l| Card::ALL.map(|c| n.of(*l).of(c).label.as_str())).collect();
        assert_eq!(
            labels,
            [
                "Depth",
                "Lockout, bounce or bar dip",
                "Failed or technical fault",
                "Bar not to chest",
                "Bar dip or lockout",
                "Failed or technical fault",
                "Lockout",
                "Bar dip or hitching",
                "Failed or technical fault"
            ]
        );
        assert_eq!(n.squat.red.detail, "The hip crease did not go below the top of the knees.");
        for p in Preset::ALL {
            let n = NoLiftReasons::preset(p);
            for l in Lift::ALL {
                for c in Card::ALL {
                    let r = n.of(l).of(c);
                    assert!(r.label.chars().count() <= LABEL_MAX && !r.label.is_empty() && r.detail.ends_with('.'), "{p:?} {l:?} {c:?}");
                    assert!(!r.label.contains("Incomplete"), "yellow is never labelled Incomplete lift");
                }
            }
        }
        let ipf = NoLiftReasons::preset(Preset::Ipf);
        assert_eq!(ipf.bench.red.label, "Bar or elbow depth");
        assert_eq!(ipf.bench.blue.label, "Bar dip or lockout");
        assert_eq!(ipf.squat, n.squat);
    }

    #[test]
    fn text_cuts_labels_and_falls_back_when_empty() {
        let mut n = NoLiftReasons::default();
        n.squat.red.label = "  A label that is much longer than allowed  ".into();
        assert_eq!(n.text(Lift::Squat, Card::Red).0, "A label that is much longer");
        assert_eq!(n.text(Lift::Squat, Card::Red).0.chars().count(), 27);
        n.squat.red.label = "Ünïcödé label with accents é".into();
        assert_eq!(n.text(Lift::Squat, Card::Red).0.chars().count(), 28);
        n.bench.blue = Reason { label: " ".into(), detail: String::new() };
        assert_eq!(n.text(Lift::Bench, Card::Blue), ("Bar dip or lockout".into(), NoLiftReasons::default().bench.blue.detail));
        n.show = false;
        n.preset = Preset::Ipf;
        n.reset();
        assert!(!n.show, "reset keeps the switch");
        assert_eq!(n, NoLiftReasons { show: false, ..NoLiftReasons::preset(Preset::Ipf) });
    }

    #[test]
    fn older_and_partial_files_load() {
        let n: NoLiftReasons = serde_json::from_str(r#"{"show": false, "squat": {"red": {"label": "Too high"}}}"#).unwrap();
        assert!(!n.show);
        assert_eq!(n.squat.red.label, "Too high");
        assert_eq!(n.squat.red.detail, "", "a missing detail is empty and falls back in text()");
        assert_eq!(n.text(Lift::Squat, Card::Red).1, NoLiftReasons::default().squat.red.detail);
        assert_eq!(n.bench, NoLiftReasons::default().bench);
        let p: NoLiftReasons = serde_json::from_str(r#"{"preset": "ipf"}"#).unwrap();
        assert_eq!(p.preset, Preset::Ipf);
    }
}
