use super::*;
use sd_model::{Attempt, Lifter};

fn att(w: f32, r: Option<Verdict>) -> Attempt {
    Attempt { weight: Some(w), result: r, calls: None }
}

const G: Option<Verdict> = Some(Verdict::Good);
const B: Option<Verdict> = Some(Verdict::Bad);

fn lifter(id: &str, lot: u32, class: &str) -> Lifter {
    Lifter { id: id.into(), name: id.into(), class_label: class.into(), lot, ..Default::default() }
}

fn meet(lifters: Vec<Lifter>) -> MeetState {
    MeetState {
        lift: Lift::Squat,
        attempt: 1,
        flight: "A".into(),
        division: "X".into(),
        current_id: None,
        clock: None,
        lights: None,
        calls: None,
        lifters,
    }
}

#[test]
fn best_lift_ignores_misses_and_unentered() {
    let mut l = lifter("a", 1, "X");
    l.attempts.squat = [att(100.0, G), att(110.0, B), Attempt::default()];
    assert_eq!(best_lift(&l, Lift::Squat), Some(100.0));
    l.attempts.squat[2] = att(105.0, G);
    assert_eq!(best_lift(&l, Lift::Squat), Some(105.0));
    assert_eq!(best_lift(&l, Lift::Bench), None);
}

#[test]
fn best_lift_takes_heaviest_even_if_not_last() {
    let mut l = lifter("a", 1, "X");
    l.attempts.dead = [att(200.0, G), att(210.0, G), att(220.0, B)];
    assert_eq!(best_lift(&l, Lift::Dead), Some(210.0));
}

#[test]
fn subtotal_counts_only_made_lifts() {
    let mut l = lifter("a", 1, "X");
    assert_eq!(subtotal(&l), None);
    l.attempts.squat[0] = att(100.0, G);
    assert_eq!(subtotal(&l), Some(100.0));
    l.attempts.bench[0] = att(60.0, B);
    assert_eq!(subtotal(&l), Some(100.0));
    l.attempts.bench[1] = att(60.0, G);
    assert_eq!(subtotal(&l), Some(160.0));
}

#[test]
fn total_needs_all_three_lifts() {
    let mut l = lifter("a", 1, "X");
    l.attempts.squat[0] = att(100.0, G);
    l.attempts.bench[0] = att(60.0, G);
    assert_eq!(total(&l), None);
    assert_eq!(running_total(&l), 160.0);
    l.attempts.dead[0] = att(180.0, G);
    assert_eq!(total(&l), Some(340.0));
}

#[test]
fn bombed_out_lift_means_no_total_but_still_ranked() {
    let mut a = lifter("a", 1, "X");
    a.attempts.squat = [att(100.0, B), att(100.0, B), att(100.0, B)];
    a.attempts.bench[0] = att(60.0, G);
    a.attempts.dead[0] = att(150.0, G);
    assert_eq!(total(&a), None);
    assert_eq!(running_total(&a), 210.0);
}

#[test]
fn leaderboard_ranks_by_running_total_within_class() {
    let mut a = lifter("a", 5, "X");
    a.attempts.squat[0] = att(100.0, G);
    let mut b = lifter("b", 6, "X");
    b.attempts.squat[0] = att(120.0, G);
    let mut c = lifter("c", 7, "Y");
    c.attempts.squat[0] = att(50.0, G);
    let rows = leaderboard(&meet(vec![a, b, c]));
    let ids: Vec<_> = rows.iter().map(|r| (r.id.as_str(), r.place)).collect();
    assert_eq!(ids, vec![("b", 1), ("a", 2), ("c", 1)]);
    assert_eq!(rows[0].subtotal, Some(120.0));
    assert_eq!(rows[0].total, None);
}

#[test]
fn ties_go_to_lower_lot_and_places_stay_distinct() {
    let mut a = lifter("a", 9, "X");
    a.attempts.squat[0] = att(100.0, G);
    let mut b = lifter("b", 2, "X");
    b.attempts.squat[0] = att(100.0, G);
    let rows = leaderboard(&meet(vec![a, b]));
    assert_eq!((rows[0].id.as_str(), rows[0].place), ("b", 1));
    assert_eq!((rows[1].id.as_str(), rows[1].place), ("a", 2));
}

#[test]
fn lifters_with_nothing_yet_are_ranked_last_by_lot() {
    let mut a = lifter("a", 9, "X");
    a.attempts.squat[0] = att(100.0, B);
    let b = lifter("b", 2, "X");
    let mut c = lifter("c", 5, "X");
    c.attempts.squat[0] = att(80.0, G);
    let rows = leaderboard(&meet(vec![a, b, c]));
    let ids: Vec<_> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, vec!["c", "b", "a"]);
}

#[test]
fn place_if_successful_counts_current_attempt() {
    let mut a = lifter("a", 1, "X");
    a.attempts.squat = [att(100.0, G), att(110.0, None), Attempt::default()];
    let mut b = lifter("b", 2, "X");
    b.attempts.squat = [att(105.0, G), att(115.0, None), Attempt::default()];
    let mut m = meet(vec![a, b]);
    m.attempt = 2;
    m.current_id = Some("a".into());
    assert_eq!(place_if_successful(&m), Some(1));
    m.current_id = Some("b".into());
    assert_eq!(place_if_successful(&m), Some(1));
    // A lighter attempt than the current best does not raise the best: a stays behind b's 105.
    m.current_id = Some("a".into());
    m.lifters[0].attempts.squat[1].weight = Some(90.0);
    assert_eq!(place_if_successful(&m), Some(2));
}

#[test]
fn place_if_successful_tie_uses_lot_and_ignores_other_classes() {
    let mut a = lifter("a", 8, "X");
    a.attempts.squat[0] = att(100.0, None);
    let mut b = lifter("b", 3, "X");
    b.attempts.squat[0] = att(100.0, G);
    let mut c = lifter("c", 1, "Y");
    c.attempts.squat[0] = att(500.0, G);
    let mut m = meet(vec![a, b, c]);
    m.current_id = Some("a".into());
    assert_eq!(place_if_successful(&m), Some(2));
    m.lifters[0].lot = 1;
    assert_eq!(place_if_successful(&m), Some(1));
}

#[test]
fn place_if_successful_none_without_lifter_or_weight() {
    let mut a = lifter("a", 1, "X");
    let mut m = meet(vec![a.clone()]);
    assert_eq!(place_if_successful(&m), None);
    m.current_id = Some("a".into());
    assert_eq!(place_if_successful(&m), None);
    a.attempts.squat[0] = att(100.0, None);
    m.lifters = vec![a];
    assert_eq!(place_if_successful(&m), Some(1));
    m.attempt = 0;
    assert_eq!(place_if_successful(&m), None);
    m.attempt = 4;
    assert_eq!(place_if_successful(&m), None);
}

#[test]
fn place_if_successful_on_sample() {
    // Mateo's 205 would trail Tran (207.5) and Daniel (200 < 205 so no): only Tran is ahead.
    assert_eq!(place_if_successful(&MeetState::sample()), Some(2));
}
