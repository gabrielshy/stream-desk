//! What the timestamp log for Attempt needs from the meet (`sd_core::timings`): per platform the
//! current attempt with LiftingCast's own ids, and every attempt that has a result.
//!
//! The `Update` stream carries no attempt or platform ids (`MeetState` has the lifter id only), so
//! these go on a channel of their own: after each full load and each batch of changes the session
//! sends a [`TimingRead`] when it differs from the last one sent, and the app drains them with
//! `Follower::drain_timings` / `Player::drain_timings` right after `drain`. Nothing here is
//! timestamped: the app stamps each read when it drains it, with the wall clock.
//!
//! Every platform of the meet is covered, not only the one followed, so a multi-platform meet logs
//! all of them. A current attempt whose document is not loaded keeps its ids with the rest `None`.
//! Weights are as stored, in the meet's units (`MeetInfo::units`), not converted.

use sd_model::{Lift, Verdict};

use crate::docs::AttemptDoc;
use crate::store::{Doc, Store};

/// One platform's current attempt (`platform.currentAttemptId`).
#[derive(Clone, Debug, PartialEq)]
pub struct Current {
    pub platform_id: String,
    pub attempt_id: String,
    /// From the attempt document; `None` while it is unknown.
    pub lifter_id: Option<String>,
    /// From the lifter document; `None` while it is unknown.
    pub lifter_name: Option<String>,
    pub lift: Option<Lift>,
    /// 1 to 4.
    pub attempt: Option<u8>,
    /// Entered weight (> 0) in the meet's units.
    pub weight: Option<f64>,
}

/// An attempt that has a result (`attempt.result`). A corrected result shows as a changed one.
#[derive(Clone, Debug, PartialEq)]
pub struct Decision {
    pub attempt_id: String,
    /// The lifter's platform; `None` when the lifter document or its platform is unknown.
    pub platform_id: Option<String>,
    pub result: Verdict,
}

/// The whole meet's current attempts and results as of one read. Both lists sorted by id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimingRead {
    pub current: Vec<Current>,
    pub decisions: Vec<Decision>,
}

/// `attemptNumber` 1 to 4. (`AttemptDoc::number` stops at 3 for the lifter slots; a fourth
/// attempt is still an attempt that can be called.)
fn number(a: &AttemptDoc) -> Option<u8> {
    let n = a.attempt_number?;
    if n.fract() == 0.0 && (1.0..=4.0).contains(&n) { Some(n as u8) } else { None }
}

impl Store {
    /// The current attempt of every platform and every attempt with a result (see the module docs).
    pub fn timing_read(&self) -> TimingRead {
        let attempt = |id: &str| match self.get(id) {
            Some(Doc::Attempt(a)) => Some(a),
            _ => None,
        };
        let lifter = |id: &str| match self.get(id) {
            Some(Doc::Lifter(l)) => Some(l),
            _ => None,
        };
        let mut read = TimingRead::default();
        for (id, doc) in self.docs() {
            match doc {
                Doc::Platform(p) => {
                    let Some(attempt_id) = p.current_attempt_id.as_deref().filter(|a| !a.is_empty()) else { continue };
                    let a = attempt(attempt_id);
                    let lifter_id = a.and_then(|a| a.lifter_id.clone());
                    read.current.push(Current {
                        platform_id: id.clone(),
                        attempt_id: attempt_id.to_owned(),
                        lifter_name: lifter_id.as_deref().and_then(lifter).and_then(|l| l.name.clone()),
                        lifter_id,
                        lift: a.and_then(|a| a.lift_name),
                        attempt: a.and_then(number),
                        weight: a.and_then(AttemptDoc::entered_weight),
                    });
                }
                Doc::Attempt(a) => {
                    if let Some(result) = a.result {
                        read.decisions.push(Decision {
                            attempt_id: id.clone(),
                            platform_id: a.lifter_id.as_deref().and_then(lifter).and_then(|l| l.platform_id.clone()),
                            result,
                        });
                    }
                }
                _ => {}
            }
        }
        read.current.sort_by(|x, y| x.platform_id.cmp(&y.platform_id));
        read.decisions.sort_by(|x, y| x.attempt_id.cmp(&y.attempt_id));
        read
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store(docs: &[serde_json::Value]) -> Store {
        let mut s = Store::new();
        for d in docs {
            s.apply(d);
        }
        s
    }

    #[test]
    fn current_attempts_and_results_with_their_ids() {
        let s = store(&[
            json!({"_id": "pone", "name": "A", "currentAttemptId": "a2s-ljane"}),
            json!({"_id": "ptwo", "name": "B", "currentAttemptId": "a1b-lmissing"}),
            json!({"_id": "pthree", "name": "C", "currentAttemptId": null}),
            json!({"_id": "ljane", "name": "Jane Doe", "platformId": "pone"}),
            json!({"_id": "a1s-ljane", "lifterId": "ljane", "liftName": "squat", "attemptNumber": "1", "weight": 135, "result": "good"}),
            json!({"_id": "a2s-ljane", "lifterId": "ljane", "liftName": "squat", "attemptNumber": 2, "weight": 142.5}),
            json!({"_id": "a1b-lorphan", "lifterId": "lorphan", "liftName": "bench", "attemptNumber": 1, "weight": 60, "result": "bad"}),
        ]);
        let r = s.timing_read();
        assert_eq!(
            r.current,
            [
                Current {
                    platform_id: "pone".into(),
                    attempt_id: "a2s-ljane".into(),
                    lifter_id: Some("ljane".into()),
                    lifter_name: Some("Jane Doe".into()),
                    lift: Some(Lift::Squat),
                    attempt: Some(2),
                    weight: Some(142.5),
                },
                Current { platform_id: "ptwo".into(), attempt_id: "a1b-lmissing".into(), lifter_id: None, lifter_name: None, lift: None, attempt: None, weight: None },
            ]
        );
        assert_eq!(
            r.decisions,
            [
                Decision { attempt_id: "a1b-lorphan".into(), platform_id: None, result: Verdict::Bad },
                Decision { attempt_id: "a1s-ljane".into(), platform_id: Some("pone".into()), result: Verdict::Good },
            ]
        );
    }

    #[test]
    fn fourth_attempts_count_and_odd_numbers_do_not() {
        let s = store(&[
            json!({"_id": "pone", "currentAttemptId": "a4d-ljane"}),
            json!({"_id": "a4d-ljane", "liftName": "dead", "attemptNumber": 4}),
            json!({"_id": "pfive", "currentAttemptId": "a5d-ljane"}),
            json!({"_id": "a5d-ljane", "liftName": "dead", "attemptNumber": 5}),
        ]);
        let r = s.timing_read();
        // Sorted by platform id: "pfive" before "pone".
        assert_eq!(r.current[1].attempt, Some(4));
        assert_eq!(r.current[0].attempt, None);
        assert_eq!(Store::new().timing_read(), TimingRead::default());
    }
}
