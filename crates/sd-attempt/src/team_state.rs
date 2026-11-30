//! A team's home state, for the STATE check ([`crate::confidence::state_check_team`]). Pure.
//!
//! A college team that travels to a meet in another state has records from its own state, not the
//! meet's. A team's home state is the most common state on record among that team's
//! single-profile matches ([`crate::Match::Confident`]) that have a state on record, when at least
//! [`MIN_AGREE`] (3) of them agree AND they are at least [`MIN_SHARE`] (60 %) of those matches. A
//! tie for the most common state gives no home state. States compare trimmed and ignoring case.
//! The caller decides the team of each lifter (the roster's team name, compared trimmed and
//! ignoring case) and leaves out teams with no name.

use std::collections::BTreeMap;

/// At least this many of a team's matches must agree on the state.
pub const MIN_AGREE: usize = 3;
/// And they must be at least this share of the team's matches with a state on record.
pub const MIN_SHARE: f64 = 0.6;

/// One team's home state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamHome {
    /// As first written on record, trimmed (e.g. "LA").
    pub state: String,
    /// The lifter ids whose record is from it.
    pub agreeing: Vec<String>,
    /// The team's single-profile matches with a state on record.
    pub on_record: usize,
}

impl TeamHome {
    /// The teammates (others than `id`) whose record is from the home state.
    pub fn teammates_of(&self, id: &str) -> usize {
        self.agreeing.iter().filter(|a| a.as_str() != id).count()
    }
}

/// The home state of one team from its single-profile matches with a state on record:
/// (lifter id, state on record). `None` when no state qualifies (see the module docs).
pub fn team_home<'a>(members: impl IntoIterator<Item = (&'a str, &'a str)>) -> Option<TeamHome> {
    let mut by: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    let mut on_record = 0usize;
    for (id, state) in members {
        let s = state.trim();
        if s.is_empty() {
            continue;
        }
        on_record += 1;
        let e = by.entry(s.to_ascii_uppercase()).or_insert_with(|| (s.to_string(), Vec::new()));
        e.1.push(id.to_string());
    }
    let top = by.values().map(|(_, ids)| ids.len()).max()?;
    let mut tops = by.into_values().filter(|(_, ids)| ids.len() == top);
    let (state, agreeing) = tops.next()?;
    if tops.next().is_some() || top < MIN_AGREE || (top as f64) < MIN_SHARE * on_record as f64 {
        return None;
    }
    Some(TeamHome { state, agreeing, on_record })
}

/// Every team's home state from (team, lifter id, state on record) rows of single-profile
/// matches, by team name as given (trimmed, ignoring case: the key is lowercased).
pub fn home_states<'a>(rows: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>) -> BTreeMap<String, TeamHome> {
    let mut teams: BTreeMap<String, Vec<(&'a str, &'a str)>> = BTreeMap::new();
    for (team, id, state) in rows {
        let t = team.trim();
        if !t.is_empty() {
            teams.entry(t.to_lowercase()).or_default().push((id, state));
        }
    }
    teams.into_iter().filter_map(|(t, m)| Some((t, team_home(m)?))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn team(states: &[&str]) -> Vec<(String, String)> {
        states.iter().enumerate().map(|(i, s)| (format!("l{i}"), s.to_string())).collect()
    }

    fn home(states: &[&str]) -> Option<TeamHome> {
        let t = team(states);
        team_home(t.iter().map(|(i, s)| (i.as_str(), s.as_str())))
    }

    #[test]
    fn two_agreeing_is_not_enough() {
        assert_eq!(home(&["LA", "LA"]), None);
        assert_eq!(home(&["LA", "la "]), None, "case and spaces ignored, still two");
    }

    #[test]
    fn three_agreeing_at_sixty_percent_is_a_home_state() {
        let h = home(&["LA", "LA", "LA", "TX", "OK"]).unwrap();
        assert_eq!((h.state.as_str(), h.agreeing.len(), h.on_record), ("LA", 3, 5));
        assert_eq!(h.teammates_of("l0"), 2);
        assert_eq!(h.teammates_of("l3"), 3, "a lifter from elsewhere has all three as teammates");
        // Three of six is 50 %: no.
        assert_eq!(home(&["LA", "LA", "LA", "TX", "OK", "AR"]), None);
        // Records with no state do not count against the share.
        assert!(home(&["LA", "LA", "LA", "TX", "", " "]).is_some(), "3 of 4 with a state");
    }

    #[test]
    fn a_split_team_has_no_home_state() {
        assert_eq!(home(&["LA", "LA", "LA", "TX", "TX", "TX"]), None, "a tie");
        assert_eq!(home(&["LA", "LA", "LA", "LA", "TX", "TX", "TX"]), None, "4 of 7 is under 60 %");
        assert_eq!(home(&[]), None);
    }

    #[test]
    fn home_states_by_team_name() {
        let rows = [
            ("Bayou Barbell", "a1", "LA"),
            ("bayou barbell ", "a2", "LA"),
            ("Bayou Barbell", "a3", "LA"),
            ("Bayou Barbell", "a4", "TX"),
            ("Lone Star Lifting", "b1", "TX"),
            ("Lone Star Lifting", "b2", "OK"),
            ("", "c1", "LA"),
            ("", "c2", "LA"),
            ("", "c3", "LA"),
        ];
        let h = home_states(rows);
        assert_eq!(h.len(), 1, "{h:?}");
        assert_eq!(h["bayou barbell"].state, "LA");
        assert_eq!(h["bayou barbell"].teammates_of("a4"), 3);
    }
}
