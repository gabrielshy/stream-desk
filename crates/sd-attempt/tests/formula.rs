//! DOTS and IPF GL against answers recorded from Attempt's own tools, and best-lifter standings.

mod fake;

use fake::fixture;
use sd_attempt::formula::round2;
use sd_attempt::{Contender, Equipment, Event, Formula, Sex, Units, best_lifters, contenders, dots, goodlift};
use sd_model::{Attempt, Attempts, Entrant, Roster, Verdict};

#[test]
fn local_formulas_match_every_recorded_server_answer() {
    let answers = fixture("formula_answers.json");
    let rows = answers["answers"].as_array().unwrap();
    let mut per_sex = [0, 0];
    for r in rows {
        let sex = Sex::parse(r["sex"].as_str().unwrap()).unwrap();
        let (bw, total, want) = (r["bodyweight_kg"].as_f64().unwrap(), r["total_kg"].as_f64().unwrap(), r["value"].as_f64().unwrap());
        let (tool, mine) = match r["tool"].as_str().unwrap() {
            "dots" => ("DOTS", dots(sex, bw, total)),
            _ => {
                let eq = if r["equipment"] == "equipped" { Equipment::Equipped } else { Equipment::Raw };
                let ev = if r["event"] == "bench_only" { Event::BenchOnly } else { Event::FullPower };
                ("GL", goodlift(sex, bw, total, eq, ev))
            }
        };
        println!("{tool:4} {:6} bw {bw:5} total {total:5} {} {}: server {want:7.2} local {:7.2}", sex.api(),
            r["equipment"].as_str().unwrap_or("-"), r["event"].as_str().unwrap_or("-"), round2(mine));
        assert_eq!(round2(mine), want, "{r}");
        if tool == "DOTS" {
            per_sex[usize::from(sex == Sex::Female)] += 1;
        }
    }
    assert!(per_sex.iter().all(|n| *n >= 8), "{per_sex:?}");
    assert_eq!(rows.len(), 34);
    // The clamped ends really are clamped: 30 kg scores as 40 kg; 250 kg as 210 kg (men).
    assert_eq!(round2(dots(Sex::Male, 30.0, 300.0)), round2(dots(Sex::Male, 40.0, 300.0)));
    assert_eq!(round2(dots(Sex::Male, 250.0, 900.0)), round2(dots(Sex::Male, 210.0, 900.0)));
    assert_eq!(round2(dots(Sex::Female, 180.0, 550.0)), round2(dots(Sex::Female, 150.0, 550.0)));
}

fn c(id: &str, sex: Sex, lot: u32, bw: Option<f32>, total: Option<f32>) -> Contender {
    Contender { id: id.into(), name: format!("Lifter {id}"), team: "T".into(), class_label: "Open".into(), sex: Some(sex), lot, body_weight: bw, total }
}

#[test]
fn best_lifters_groups_orders_and_caps() {
    let mut all = vec![
        c("w1", Sex::Female, 1, Some(57.0), Some(400.0)),
        c("w2", Sex::Female, 2, Some(84.0), Some(500.0)),
        c("nobw", Sex::Female, 3, None, Some(600.0)),
        c("nototal", Sex::Male, 4, Some(80.0), None),
        Contender { sex: None, ..c("nosex", Sex::Male, 5, Some(80.0), Some(900.0)) },
    ];
    for i in 0..12 {
        all.push(c(&format!("m{i:02}"), Sex::Male, 10 + i, Some(93.0), Some(600.0 + 10.0 * i as f32)));
    }
    let groups = best_lifters(&all, Formula::Dots, Units::Kg, Some("m11"));
    assert_eq!(groups.iter().map(|g| (g.group.as_str(), g.formula.as_str(), g.rows.len())).collect::<Vec<_>>(),
        [("Men", "DOTS", 10), ("Women", "DOTS", 2)]);
    let men = &groups[0].rows;
    assert_eq!(men[0].id, "m11");
    assert!(men[0].current && !men[1].current);
    assert_eq!(men.iter().map(|r| r.place).collect::<Vec<_>>(), (1..=10).collect::<Vec<u32>>());
    // Recorded server answers: 84 kg / 500 is 460.08 DOTS, 57 kg / 400 is 458.28.
    let women = &groups[1].rows;
    assert_eq!((women[0].id.as_str(), women[0].score), ("w2", 460.08));
    assert_eq!((women[1].id.as_str(), women[1].score), ("w1", 458.28));
    let v = serde_json::to_value(&groups[1]).unwrap();
    assert_eq!(v["rows"][0]["class"], "Open");
    assert_eq!(v["rows"][0]["bodyweight"], 84.0);
}

#[test]
fn ties_go_to_the_lighter_lifter_then_the_lower_lot() {
    // Both under 40 kg: DOTS clamps body weight, so the scores are equal.
    let all = vec![
        c("heavy", Sex::Male, 1, Some(39.0), Some(300.0)),
        c("light", Sex::Male, 9, Some(35.0), Some(300.0)),
        c("lot7", Sex::Male, 7, Some(35.0), Some(300.0)),
    ];
    let rows = &best_lifters(&all, Formula::Dots, Units::Kg, None)[0].rows;
    assert_eq!(rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["lot7", "light", "heavy"]);
    assert_eq!(rows[0].score, rows[2].score);
}

#[test]
fn pounds_are_converted_for_the_formula_only() {
    let kg = best_lifters(&[c("a", Sex::Male, 1, Some(93.0), Some(750.0))], Formula::Dots, Units::Kg, None);
    let lb_bw = (93.0 * sd_attempt::LB_PER_KG) as f32;
    let lb_total = (750.0 * sd_attempt::LB_PER_KG) as f32;
    let lb = best_lifters(&[c("a", Sex::Male, 1, Some(lb_bw), Some(lb_total))], Formula::Dots, Units::Lb, None);
    assert_eq!(kg[0].rows[0].score, 477.19);
    assert_eq!(lb[0].rows[0].score, 477.19);
    assert_eq!(lb[0].rows[0].total, lb_total);
    let gl = best_lifters(&[c("a", Sex::Male, 1, Some(93.0), Some(750.0))],
        Formula::IpfGl { equipment: Equipment::Raw, event: Event::FullPower }, Units::Kg, None);
    assert_eq!((gl[0].formula.as_str(), gl[0].rows[0].score), ("IPF GL", 98.12));
}

#[test]
fn contenders_come_from_the_roster_with_sd_core_totals() {
    let good = |w: f32| Attempt { weight: Some(w), result: Some(Verdict::Good), calls: None };
    let mut a = Attempts::default();
    a.squat[0] = good(200.0);
    a.bench[0] = good(120.0);
    a.dead = [good(220.0), good(240.0), Attempt { weight: Some(250.0), result: Some(Verdict::Bad), calls: None }];
    let e = Entrant { lifter_id: "l1".into(), name: "Lifter One".into(), lot: 3, body_weight: Some(82.0), attempts: a, ..Entrant::default() };
    let second_division = Entrant { division_id: "d2".into(), ..e.clone() };
    let unfinished = Entrant { lifter_id: "l2".into(), attempts: Attempts { squat: a.squat, ..Attempts::default() }, ..e.clone() };
    let roster = Roster { entrants: vec![e, second_division, unfinished], units: "KG".into(), federation: String::new() };
    let cs = contenders(&roster, |_| Some(Sex::Male));
    assert_eq!(cs.len(), 2, "one per lifter");
    assert_eq!(cs[0].total, Some(560.0));
    assert_eq!(cs[1].total, None);
    let groups = best_lifters(&cs, Formula::Dots, Units::from_roster(&roster.units), None);
    assert_eq!(groups[0].rows.len(), 1);
}
