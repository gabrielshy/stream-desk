use super::*;
use sd_model::{Attempt, LiftSet};

const G: Option<Verdict> = Some(Verdict::Good);
const B: Option<Verdict> = Some(Verdict::Bad);
const BENCH_ONLY: LiftSet = LiftSet { squat: false, bench: true, dead: false };

fn att(w: f32, r: Option<Verdict>) -> Attempt {
    Attempt { weight: Some(w), result: r, calls: None }
}

fn ent(id: &str, lot: u32) -> Entrant {
    Entrant {
        lifter_id: id.into(),
        name: id.into(),
        division_id: "d1".into(),
        division: "Open".into(),
        weight_class: "82.5".into(),
        class_label: "Open 82.5 kg".into(),
        score_by: "TOTAL".into(),
        session: Some(1),
        flight: "A".into(),
        platform_id: "p1".into(),
        lot,
        ..Entrant::default()
    }
}

/// Squat, bench and deadlift with one good attempt each (`None` leaves the lift empty).
fn lifts(mut e: Entrant, s: Option<f32>, b: Option<f32>, d: Option<f32>) -> Entrant {
    for (lift, w) in [(Lift::Squat, s), (Lift::Bench, b), (Lift::Dead, d)] {
        if let Some(w) = w {
            e.attempts.of_mut(lift)[0] = att(w, G);
        }
    }
    e
}

fn roster(entrants: Vec<Entrant>) -> Roster {
    Roster { entrants, units: "KG".into(), federation: String::new() }
}

fn order(r: &Roster) -> Vec<String> {
    class_board(r, "d1", "82.5").rows.into_iter().map(|r| r.lifter_id).collect()
}

#[test]
fn ranks_by_total_across_flights_sessions_and_platforms() {
    let mut a = lifts(ent("a", 1), Some(200.0), Some(120.0), Some(250.0));
    let mut b = lifts(ent("b", 2), Some(210.0), Some(130.0), Some(260.0));
    b.flight = "C".into();
    b.session = Some(2);
    b.platform_id = "p2".into();
    let c = lifts(ent("c", 3), Some(190.0), None, None);
    a.flight = "B".into();
    let mut other = lifts(ent("x", 4), Some(400.0), Some(300.0), Some(400.0));
    other.weight_class = "90".into();
    let board = class_board(&roster(vec![a, b, c, other]), "d1", "82.5");
    let ids: Vec<&str> = board.rows.iter().map(|r| r.lifter_id.as_str()).collect();
    assert_eq!(ids, ["b", "a", "c"]);
    assert_eq!(board.rows.iter().map(|r| r.place).collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!((board.rows[0].total, board.rows[0].subtotal), (Some(600.0), Some(340.0)));
    assert_eq!((board.rows[2].total, board.rows[2].ranking_total), (None, 190.0));
    assert_eq!(board.class_label, "Open 82.5 kg");
    assert_eq!(board.scored_by_other, None);
}

#[test]
fn bench_only_division_ignores_squat_and_deadlift() {
    let mut a = lifts(ent("a", 1), Some(300.0), Some(150.0), Some(300.0));
    let mut b = lifts(ent("b", 2), None, Some(160.0), None);
    a.lifts = BENCH_ONLY;
    b.lifts = BENCH_ONLY;
    // A missed squat or deadlift is no bomb-out in a bench-only division.
    a.attempts.dead = [att(1.0, B); 3];
    let board = class_board(&roster(vec![a, b]), "d1", "82.5");
    let ids: Vec<&str> = board.rows.iter().map(|r| r.lifter_id.as_str()).collect();
    assert_eq!(ids, ["b", "a"], "a's 300 squat and deadlift do not count");
    let a_row = &board.rows[1];
    assert_eq!((a_row.squat, a_row.bench, a_row.dead), (None, Some(150.0), None));
    assert_eq!((a_row.subtotal, a_row.total, a_row.ranking_total, a_row.bombed_out), (Some(150.0), Some(150.0), 150.0, false));
    assert_eq!(board.lifts, BENCH_ONLY);
}

#[test]
fn bomb_out_ranks_below_every_live_total_and_is_marked() {
    let mut big = lifts(ent("big", 1), Some(300.0), None, None);
    big.attempts.bench = [att(200.0, B), att(200.0, B), att(200.0, B)];
    let small = lifts(ent("small", 2), Some(100.0), None, None);
    let fresh = ent("fresh", 3);
    let board = class_board(&roster(vec![big, small, fresh]), "d1", "82.5");
    let ids: Vec<&str> = board.rows.iter().map(|r| r.lifter_id.as_str()).collect();
    assert_eq!(ids, ["small", "fresh", "big"], "a lifter who has not started outranks a bomb-out");
    assert!(board.rows[2].bombed_out && !board.rows[0].bombed_out && !board.rows[1].bombed_out);
    assert_eq!((board.rows[2].total, board.rows[2].ranking_total), (None, 300.0));
}

#[test]
fn two_misses_with_a_third_to_come_is_not_a_bomb_out() {
    let mut e = lifts(ent("a", 1), Some(100.0), None, None);
    e.attempts.bench = [att(80.0, B), att(80.0, B), att(80.0, None)];
    assert!(!bombed_out(&e));
    e.attempts.bench[2] = Attempt::default();
    assert!(!bombed_out(&e), "an unentered third attempt is not decided");
}

#[test]
fn ties_lighter_body_weight_first_when_known_else_lower_lot() {
    let mut a = lifts(ent("a", 1), Some(100.0), None, None);
    let mut b = lifts(ent("b", 2), Some(100.0), None, None);
    a.body_weight = Some(80.0);
    b.body_weight = Some(79.5);
    assert_eq!(order(&roster(vec![a.clone(), b.clone()])), ["b", "a"]);
    b.body_weight = None;
    assert_eq!(order(&roster(vec![a.clone(), b.clone()])), ["a", "b"]);
    // A three-way tie with one unknown body weight falls back to lot for the whole tie, which
    // keeps the order consistent whatever the input order.
    let mut c = lifts(ent("c", 3), Some(100.0), None, None);
    c.body_weight = Some(70.0);
    a.lot = 1;
    let r1 = order(&roster(vec![a.clone(), b.clone(), c.clone()]));
    let r2 = order(&roster(vec![c, b, a]));
    assert_eq!(r1, ["a", "b", "c"]);
    assert_eq!(r1, r2);
}

#[test]
fn same_body_weight_falls_back_to_lot() {
    let mut a = ent("a", 9);
    let mut b = ent("b", 4);
    a.body_weight = Some(80.0);
    b.body_weight = Some(80.0);
    assert_eq!(order(&roster(vec![a, b])), ["b", "a"]);
}

#[test]
fn other_score_by_is_ranked_by_total_and_flagged() {
    let mut a = lifts(ent("a", 1), Some(100.0), None, None);
    let mut b = lifts(ent("b", 2), Some(110.0), None, None);
    a.score_by = "WILKS".into();
    b.score_by = "WILKS".into();
    let board = class_board(&roster(vec![a, b]), "d1", "82.5");
    assert_eq!(board.scored_by_other.as_deref(), Some("WILKS"));
    assert_eq!(board.rows[0].lifter_id, "b");
    assert_eq!(class_board(&roster(vec![]), "d1", "82.5").rows, vec![]);
}

#[test]
fn place_if_successful_counts_the_whole_class() {
    let mut cur = lifts(ent("cur", 5), Some(200.0), None, None);
    cur.attempts.squat[1] = att(220.0, None);
    let mut far = lifts(ent("far", 1), Some(210.0), None, None);
    far.session = Some(3);
    far.platform_id = "p2".into();
    let near = lifts(ent("near", 2), Some(215.0), None, None);
    let r = roster(vec![cur, far, near]);
    assert_eq!(place_if_successful(&r, "cur", Lift::Squat, 2), Some(1));
    assert_eq!(order(&r), ["near", "far", "cur"], "as it stands");
    assert_eq!(place_if_successful(&r, "cur", Lift::Squat, 3), None, "no weight entered");
    assert_eq!(place_if_successful(&r, "cur", Lift::Squat, 0), None);
    assert_eq!(place_if_successful(&r, "cur", Lift::Squat, 4), None);
    assert_eq!(place_if_successful(&r, "nobody", Lift::Squat, 1), None);
}

#[test]
fn place_if_successful_uses_the_first_division_and_its_lifts() {
    let mut full = lifts(ent("cur", 5), Some(200.0), Some(100.0), None);
    full.attempts.bench[1] = att(110.0, None);
    let mut bench = full.clone();
    bench.division_id = "d2".into();
    bench.lifts = BENCH_ONLY;
    let rival = {
        let mut e = lifts(ent("rival", 1), None, Some(105.0), None);
        e.division_id = "d2".into();
        e.lifts = BENCH_ONLY;
        e
    };
    let leader = lifts(ent("leader", 2), Some(250.0), Some(150.0), None);
    let r = roster(vec![full.clone(), bench.clone(), rival.clone(), leader.clone()]);
    // First division d1: 310 against 400.
    assert_eq!(place_if_successful(&r, "cur", Lift::Bench, 2), Some(2));
    // With the bench-only entry first: 110 against 105.
    let r = roster(vec![bench, full, rival, leader]);
    assert_eq!(place_if_successful(&r, "cur", Lift::Bench, 2), Some(1));
    assert_eq!(place_if_successful(&r, "cur", Lift::Squat, 1), None, "bench-only division");
}

#[test]
fn a_third_attempt_can_save_a_bomb_out() {
    let mut cur = lifts(ent("cur", 5), Some(200.0), None, None);
    cur.attempts.bench = [att(100.0, B), att(100.0, B), att(100.0, None)];
    let other = lifts(ent("o", 1), Some(150.0), Some(90.0), None);
    let r = roster(vec![cur.clone(), other.clone()]);
    assert_eq!(place_if_successful(&r, "cur", Lift::Bench, 3), Some(1));
    cur.attempts.bench[2].result = B;
    let r = roster(vec![cur, other]);
    assert_eq!(order(&r), ["o", "cur"]);
}

/// The current lifter with a second squat entered, behind on the first.
fn on_second_squat() -> Entrant {
    let mut cur = lifts(ent("cur", 5), Some(200.0), None, None);
    cur.attempts.squat[1] = att(220.0, None);
    cur
}

#[test]
fn no_place_if_successful_for_a_sole_entrant() {
    let r = roster(vec![on_second_squat()]);
    assert!(!has_rival(&r, "cur"));
    assert_eq!(place_if_successful(&r, "cur", Lift::Squat, 2), None);
    assert!(!has_rival(&r, "nobody"));
}

#[test]
fn two_entrants_still_get_a_place() {
    let r = roster(vec![on_second_squat(), lifts(ent("o", 1), Some(230.0), None, None)]);
    assert!(has_rival(&r, "cur"));
    assert_eq!(place_if_successful(&r, "cur", Lift::Squat, 2), Some(2));
    // A rival who has not lifted yet is still in it.
    let r = roster(vec![on_second_squat(), ent("o", 1)]);
    assert_eq!(place_if_successful(&r, "cur", Lift::Squat, 2), Some(1));
}

#[test]
fn no_place_if_successful_when_every_rival_bombed_out() {
    let mut bombed = lifts(ent("o", 1), Some(250.0), None, None);
    bombed.attempts.bench = [att(150.0, B); 3];
    let r = roster(vec![on_second_squat(), bombed.clone()]);
    assert_eq!(place_if_successful(&r, "cur", Lift::Squat, 2), None);
    // One rival still in it is enough.
    let r = roster(vec![on_second_squat(), bombed, lifts(ent("p", 2), Some(100.0), None, None)]);
    assert_eq!(place_if_successful(&r, "cur", Lift::Squat, 2), Some(1));
}

#[test]
fn rivals_only_count_in_the_same_division_and_weight_class() {
    let mut heavier = lifts(ent("h", 1), Some(300.0), None, None);
    heavier.weight_class = "90".into();
    let mut other_div = lifts(ent("d", 2), Some(300.0), None, None);
    other_div.division_id = "d2".into();
    let r = roster(vec![on_second_squat(), heavier, other_div.clone()]);
    assert!(!has_rival(&r, "cur"));
    assert_eq!(place_if_successful(&r, "cur", Lift::Squat, 2), None);
    // The lifter's own second division does not count as a rival either: the first one ranks.
    let mut second = on_second_squat();
    second.division_id = "d2".into();
    let r = roster(vec![on_second_squat(), second, other_div]);
    assert_eq!(place_if_successful(&r, "cur", Lift::Squat, 2), None, "d1 has nobody else");
}

#[test]
fn session_finished_needs_every_entrant_done() {
    let done = |id: &str| {
        let mut e = ent(id, 1);
        e.attempts.dead[2] = att(200.0, B);
        e
    };
    let mut r = roster(vec![done("a"), done("b")]);
    assert!(session_finished(&r, "p1", 1));
    assert!(!session_finished(&r, "p1", 2), "no entrants");
    assert!(!session_finished(&r, "p2", 1), "no entrants");
    r.entrants.push(ent("c", 3));
    assert!(!session_finished(&r, "p1", 1));
    // Bombed out in squat: done.
    r.entrants[2].attempts.squat = [att(100.0, B); 3];
    assert!(session_finished(&r, "p1", 1));
    // Bench-only entrant: done after the third bench.
    let mut bench = ent("d", 4);
    bench.lifts = BENCH_ONLY;
    bench.attempts.bench[2] = att(100.0, G);
    r.entrants.push(bench.clone());
    assert!(session_finished(&r, "p1", 1));
    // The same lifter's full-power entry is not done yet: the session is not either.
    let mut full = bench;
    full.lifts = LiftSet::default();
    full.division_id = "d9".into();
    r.entrants.push(full);
    assert!(!session_finished(&r, "p1", 1));
    // Another platform or session does not count.
    let mut elsewhere = ent("e", 5);
    elsewhere.session = Some(2);
    r.entrants.pop();
    r.entrants.push(elsewhere);
    assert!(session_finished(&r, "p1", 1));
}

#[test]
fn odd_data_does_not_panic() {
    let mut a = ent("a", 0);
    a.lifts = LiftSet { squat: false, bench: false, dead: false };
    a.attempts.squat[0] = Attempt { weight: None, result: G, calls: None };
    a.attempts.bench[0] = att(f32::NAN, G);
    let mut b = ent("b", 0);
    b.attempts.bench[0] = att(f32::NAN, G);
    b.body_weight = Some(f32::NAN);
    let mut c = ent("c", 0);
    c.body_weight = Some(f32::INFINITY);
    let r = roster(vec![a.clone(), b, c, a]);
    let board = class_board(&r, "d1", "82.5");
    assert_eq!(board.rows.len(), 4);
    assert_eq!(board.rows[0].total, None, "no lift included: no total");
    assert!(entrant_done(&r.entrants[0]));
}
