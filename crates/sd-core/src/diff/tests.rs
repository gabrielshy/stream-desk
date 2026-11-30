use super::*;
use sd_model::{Lift, Verdict};

const G: Verdict = Verdict::Good;
const B: Verdict = Verdict::Bad;

/// The sample flight with no clock running (a running clock under a change of attempt is a
/// clock start, see `current_attempt_changing_under_a_running_clock_is_a_clock_start`).
fn base() -> MeetState {
    MeetState { clock: None, ..MeetState::sample() }
}

fn ev(prev: &MeetState, next: &MeetState) -> Vec<MeetEvent> {
    diff(Some(prev), next)
}

#[test]
fn no_prev_means_no_events() {
    assert!(diff(None, &base()).is_empty());
}

#[test]
fn identical_snapshots_are_quiet() {
    assert!(ev(&base(), &base()).is_empty());
}

#[test]
fn lifter_called_on_current_id_change() {
    let a = base();
    let mut b = base();
    b.current_id = Some("l2".into());
    assert_eq!(ev(&a, &b), vec![MeetEvent::LifterCalled]);
    b.current_id = None;
    assert!(ev(&a, &b).is_empty());
}

#[test]
fn clock_start_only_from_none() {
    let mut a = base();
    a.clock = None;
    let mut b = base();
    b.clock = Some(60);
    assert_eq!(ev(&a, &b), vec![MeetEvent::ClockStarted]);
    a.clock = Some(60);
    b.clock = Some(59);
    assert!(ev(&a, &b).is_empty());
}

#[test]
fn decision_needs_two_good_lights() {
    let a = base();
    for (lights, good) in [([G, G, G], true), ([G, B, G], true), ([B, G, B], false), ([B, B, B], false)] {
        let mut b = base();
        b.lights = Some(lights);
        assert_eq!(ev(&a, &b), vec![MeetEvent::Decision { good }], "{lights:?}");
    }
    let mut lit = base();
    lit.lights = Some([G, G, G]);
    assert!(ev(&lit, &lit).is_empty());
    assert!(ev(&lit, &a).is_empty());
}

#[test]
fn flight_and_lift_changes() {
    let a = base();
    let mut b = base();
    b.flight = "B".into();
    assert_eq!(ev(&a, &b), vec![MeetEvent::FlightStarted]);
    let mut c = base();
    c.lift = Lift::Bench;
    assert_eq!(ev(&a, &c), vec![MeetEvent::LiftChanged]);
}

#[test]
fn flight_ended_when_last_attempt_of_round_decided() {
    // Sample is squat attempt 2 with all four attempt-2 slots undecided.
    let mut m = base();
    for l in &mut m.lifters[..3] {
        l.attempts.squat[1].result = Some(G);
    }
    let before = m.clone();
    m.lifters[3].attempts.squat[1].result = Some(B);
    assert_eq!(ev(&before, &m), vec![MeetEvent::Decision { good: false }, MeetEvent::FlightEnded]);
    // Not again on the next snapshot.
    assert!(ev(&m, &m).is_empty());
    // Mid-round decisions do not end the flight.
    let mut mid = base();
    mid.lifters[0].attempts.squat[1].result = Some(G);
    assert_eq!(ev(&base(), &mid), vec![MeetEvent::Decision { good: true }]);
}

#[test]
fn flight_ended_uses_the_round_prev_was_in() {
    let mut a = base();
    for l in &mut a.lifters[..3] {
        l.attempts.squat[1].result = Some(G);
    }
    let mut b = a.clone();
    b.lifters[3].attempts.squat[1].result = Some(G);
    // The same snapshot also moved to the next round and lifter.
    b.attempt = 3;
    b.current_id = Some("l2".into());
    assert_eq!(ev(&a, &b), vec![MeetEvent::LifterCalled, MeetEvent::Decision { good: true }, MeetEvent::FlightEnded]);
}

#[test]
fn flight_ended_ignores_lifters_in_other_flights_and_unentered_slots() {
    let mut a = base();
    a.lifters[3].flight = "B".into();
    a.lifters[2].attempts.squat[1].weight = None;
    a.lifters[0].attempts.squat[1].result = Some(G);
    let mut b = a.clone();
    b.lifters[1].attempts.squat[1].result = Some(G);
    assert_eq!(ev(&a, &b), vec![MeetEvent::Decision { good: true }, MeetEvent::FlightEnded]);
}

fn finished() -> MeetState {
    let mut m = base();
    for l in &mut m.lifters {
        for lift in Lift::ALL {
            for a in l.attempts.of_mut(lift) {
                a.weight = Some(100.0);
                a.result = Some(G);
            }
        }
    }
    m
}

#[test]
fn session_ended_once_when_every_third_deadlift_is_decided() {
    let mut a = finished();
    a.lifters[3].attempts.dead[2].result = None;
    let b = finished();
    assert_eq!(ev(&a, &b), vec![MeetEvent::Decision { good: true }, MeetEvent::FlightEnded, MeetEvent::SessionEnded]);
    assert!(ev(&b, &b).is_empty());
    let mut c = finished();
    c.lifters[0].attempts.dead[2].result = None;
    assert!(!ev(&base(), &c).contains(&MeetEvent::SessionEnded));
}

#[test]
fn simultaneous_events_have_a_fixed_order() {
    let mut a = finished();
    a.lifters[3].attempts.dead[2].result = None;
    a.lifters[3].attempts.squat[1].result = None;
    a.clock = None;
    a.lights = None;
    let mut b = finished();
    b.lights = Some([G, G, B]);
    b.clock = Some(60);
    b.flight = "B".into();
    b.lift = Lift::Bench;
    b.current_id = Some("l2".into());
    assert_eq!(
        ev(&a, &b),
        vec![
            MeetEvent::LifterCalled,
            MeetEvent::Decision { good: true },
            MeetEvent::FlightEnded,
            MeetEvent::SessionEnded,
            MeetEvent::LiftChanged,
            MeetEvent::FlightStarted,
            MeetEvent::ClockStarted,
        ]
    );
}

#[test]
fn result_and_next_call_in_one_update_give_one_decision_and_keep_flight_ended() {
    // Last attempt of the round: l1 is on the platform, the others are decided.
    let mut a = base();
    for l in &mut a.lifters[1..] {
        l.attempts.squat[1].result = Some(G);
    }
    a.clock = None;
    // One update: l1's result is in and LiftingCast has already called the next lifter, whose
    // lights are not in.
    let mut b = a.clone();
    b.lifters[0].attempts.squat[1].result = Some(B);
    b.attempt = 3;
    b.current_id = Some("l2".into());
    assert_eq!(ev(&a, &b), vec![MeetEvent::LifterCalled, MeetEvent::Decision { good: false }, MeetEvent::FlightEnded]);
}

#[test]
fn result_after_its_lights_is_not_a_second_decision() {
    let a = base();
    let mut lit = base();
    lit.lights = Some([G, G, B]);
    assert_eq!(ev(&a, &lit), vec![MeetEvent::Decision { good: true }]);
    // The result follows a second later, together with the next call.
    let mut b = lit.clone();
    b.lifters[0].attempts.squat[1].result = Some(G);
    b.lights = None;
    b.current_id = Some("l2".into());
    assert_eq!(ev(&lit, &b), vec![MeetEvent::LifterCalled]);
    // Lights and result in the same update are one decision.
    let mut both = base();
    both.lights = Some([B, B, G]);
    both.lifters[0].attempts.squat[1].result = Some(B);
    assert_eq!(ev(&a, &both), vec![MeetEvent::Decision { good: false }]);
}

#[test]
fn several_results_in_one_update_give_one_decision_for_the_lifter_on_the_platform() {
    let a = base();
    let mut b = base();
    b.lifters[2].attempts.squat[1].result = Some(G);
    b.lifters[0].attempts.squat[1].result = Some(B);
    assert_eq!(ev(&a, &b), vec![MeetEvent::Decision { good: false }]);
}

#[test]
fn stepping_back_to_a_judged_attempt_is_no_decision() {
    // l1 is on attempt 2, undecided; the scorer sets the current attempt back to l1's judged
    // attempt 1, and the reader supplies its stored lights.
    let a = base();
    let mut b = base();
    b.attempt = 1;
    b.lights = Some([G, G, G]);
    assert!(ev(&a, &b).is_empty());
    // Back to attempt 2 again: the lights go, nothing is decided.
    assert!(ev(&b, &a).is_empty());
    // Lights arriving for an attempt whose result was already in are no decision either.
    let mut judged = base();
    judged.lifters[0].attempts.squat[1].result = Some(G);
    let mut lit = judged.clone();
    lit.lights = Some([G, G, G]);
    assert!(ev(&judged, &lit).is_empty());
}

#[test]
fn a_result_cleared_and_given_again_is_a_new_decision() {
    let mut decided = base();
    decided.lifters[0].attempts.squat[1].result = Some(B);
    let cleared = base();
    assert!(ev(&decided, &cleared).is_empty());
    let mut relift = base();
    relift.lights = Some([G, G, G]);
    assert_eq!(ev(&cleared, &relift), vec![MeetEvent::Decision { good: true }]);
}

#[test]
fn current_attempt_changing_under_a_running_clock_is_a_clock_start() {
    let mut a = base();
    a.clock = Some(31);
    let mut b = a.clone();
    b.current_id = Some("l2".into());
    b.clock = Some(60);
    assert_eq!(ev(&a, &b), vec![MeetEvent::LifterCalled, MeetEvent::ClockStarted]);
    // The same lifter on another attempt counts too.
    let mut c = a.clone();
    c.attempt = 3;
    c.clock = Some(60);
    assert_eq!(ev(&a, &c), vec![MeetEvent::ClockStarted]);
    // The clock ticking on the same attempt does not.
    let mut d = a.clone();
    d.clock = Some(30);
    assert!(ev(&a, &d).is_empty());
}

#[test]
fn round_end_seen_when_the_last_lifter_leaves_the_list_in_the_same_lift_and_flight() {
    // l1's last undecided attempt of the round is decided and l1 drops out of the list (nothing
    // left to lift in this lift and flight); the next round starts with l2.
    let mut a = base();
    for l in &mut a.lifters[1..] {
        l.attempts.squat[1].result = Some(G);
    }
    let mut b = a.clone();
    b.lifters.remove(0);
    b.attempt = 3;
    b.current_id = Some("l2".into());
    assert_eq!(ev(&a, &b), vec![MeetEvent::LifterCalled, MeetEvent::FlightEnded]);
}

#[test]
fn lift_and_flight_change_together_lift_first() {
    let a = base();
    let mut b = base();
    b.flight = "B".into();
    b.lift = Lift::Bench;
    assert_eq!(ev(&a, &b), vec![MeetEvent::LiftChanged, MeetEvent::FlightStarted]);
}

#[test]
fn lights_that_come_with_the_next_call_decide_once() {
    // The lights for l1 arrive in the same update as the call of l2, whose attempt is undecided.
    let a = base();
    let mut b = base();
    b.current_id = Some("l2".into());
    b.lights = Some([G, B, G]);
    assert_eq!(ev(&a, &b), vec![MeetEvent::LifterCalled, MeetEvent::Decision { good: true }]);
    // l1's result follows while the lights still show: no second decision.
    let mut c = b.clone();
    c.lifters[0].attempts.squat[1].result = Some(G);
    assert!(ev(&b, &c).is_empty());
}
