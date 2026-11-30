//! Matching through the whole job against a fake archive. All names are invented.

mod common;
mod fake;

use common::{config, person, run};
use fake::{Archive, Fake, fixture_sc, hit, page, record};
use sd_attempt::{Conflict, Config, Match, Sex};
use serde_json::Value;

const LAST: &str = "2026-09-01";

fn tess() -> (Value, Value) {
    (
        hit("Tess Harlow", "tess-harlow", "female", "63", "Raw", 450.0),
        record("Tess Harlow", "tess-harlow", "female", "63", "AMP", LAST, [160.0, 90.0, 200.0, 450.0]),
    )
}

fn serve(archive: Archive) -> Fake {
    Fake::start(move |req, _| archive.answer(req))
}

fn confident(m: &Match) -> &sd_attempt::Candidate {
    match m {
        Match::Confident(c) => c,
        other => panic!("expected confident, got {other:?}"),
    }
}

fn check(m: &Match) -> (&[sd_attempt::Candidate], u32) {
    match m {
        Match::Check { candidates, unchecked } => (candidates, *unchecked),
        other => panic!("expected check, got {other:?}"),
    }
}

#[test]
fn single_exact_hit_with_nothing_against_is_confident() {
    let (h, r) = tess();
    let fake = serve(Archive::default().search("Tess Harlow", vec![page(vec![h])]).record(r));
    let run = run(config(&fake.url), vec![person("l1", "Tess Harlow", Sex::Female, "63")]);
    let c = confident(run.of("l1").outcome.as_ref().unwrap());
    assert_eq!(c.slug, "tess-harlow");
    assert_eq!(c.conflict, Conflict::None);
    assert_eq!(c.reasons_for, ["Same sex (female)", "Competed in AMP", "Same class (63 kg)", "Has raw results", "Last meet 2026-09-01"]);
    assert!(c.reasons_against.is_empty());
    assert_eq!(c.score, 2 + 2 + 3 + 2 + 2);
    assert_eq!(run.of("l1").records.len(), 1);
    assert_eq!(fake.log().iter().map(|l| l.tool()).collect::<Vec<_>>(), ["search_lifters", "get_lifter"]);
    assert_eq!(run.progress, [(0, 1), (1, 1)]);
    assert_eq!((run.summary.confident, run.summary.check, run.summary.none, run.summary.calls), (1, 0, 0, 2));
}

#[test]
fn same_name_pair_is_always_a_check() {
    // Recorded pair (anonymised): #1 female 69 kg, #2 female 52 kg, both AMP raw.
    let archive = Archive::default()
        .search("Dana Whitfield", vec![fixture_sc("search_pair.json")])
        .record(fixture_sc("get_lifter_dana_whitfield.json"))
        .record(fixture_sc("get_lifter_dana_whitfield_2.json"));
    let fake = serve(archive);
    let mut unknown_class = person("both", "Dana Whitfield", Sex::Female, "All Guest");
    unknown_class.federation = None;
    let people = vec![person("p69", "Dana Whitfield", Sex::Female, "69"), unknown_class];
    let run = run(config(&fake.url), people);

    // Declared 69 kg: #1 fits, #2 is far off, still a check (never a guess between two people).
    let (cands, unchecked) = check(run.of("p69").outcome.as_ref().unwrap());
    assert_eq!(unchecked, 0);
    assert_eq!(cands.iter().map(|c| c.slug.as_str()).collect::<Vec<_>>(), ["dana-whitfield", "dana-whitfield-2"]);
    assert_eq!(cands[0].conflict, Conflict::None);
    assert_eq!(cands[1].conflict, Conflict::Soft);
    assert!(cands[1].reasons_against.contains(&"On record at 52 kg, entered at 69 kg".to_owned()));

    // Nothing tells them apart: both plausible, a check.
    let (cands, _) = check(run.of("both").outcome.as_ref().unwrap());
    assert_eq!(cands.len(), 2);
    assert!(cands.iter().all(|c| c.conflict == Conflict::None));
    assert_eq!(run.summary.check, 2);
}

#[test]
fn same_name_of_the_other_sex_does_not_block_confidence() {
    let (h, r) = tess();
    let other = hit("Tess Harlow", "tess-harlow-2", "male", "93", "Raw", 700.0);
    let other_r = record("Tess Harlow", "tess-harlow-2", "male", "93", "AMP", LAST, [250.0, 170.0, 280.0, 700.0]);
    let fake = serve(Archive::default().search("Tess Harlow", vec![page(vec![other, h])]).record(r).record(other_r));
    let run = run(config(&fake.url), vec![person("l1", "Tess Harlow", Sex::Female, "63")]);
    assert_eq!(confident(run.of("l1").outcome.as_ref().unwrap()).slug, "tess-harlow");
}

#[test]
fn suffixes_and_last_first_order() {
    let (h, r) = tess();
    let quinn = hit("Quinn Abbott Jr.", "quinn-abbott", "male", "83", "Raw", 700.0);
    let quinn_r = record("Quinn Abbott Jr.", "quinn-abbott", "male", "83", "AMP", LAST, [250.0, 170.0, 280.0, 700.0]);
    let archive = Archive::default()
        .search("Tess Harlow", vec![page(vec![h])])
        .search("Quinn Abbott", vec![page(vec![quinn])])
        .record(r)
        .record(quinn_r);
    let fake = serve(archive);
    let people = vec![
        person("a", "Harlow, Tess", Sex::Female, "63"),
        person("b", "Tess Harlow Jr.", Sex::Female, "63"),
        person("c", "HARLOW,  tess", Sex::Female, "63"),
        person("d", "Quinn Abbott", Sex::Male, "83"),
        person("e", "Abbott, Quinn III", Sex::Male, "83"),
    ];
    let run = run(config(&fake.url), people);
    for id in ["a", "b", "c", "d", "e"] {
        assert!(matches!(run.of(id).outcome, Ok(Match::Confident(_))), "{id}: {:?}", run.of(id).outcome);
    }
    let queries: Vec<String> = fake.log().iter().filter_map(|l| l.arg("q")).collect();
    assert!(queries.iter().all(|q| q == "Tess Harlow" || q == "Quinn Abbott" || q == "tess HARLOW"), "{queries:?}");
}

#[test]
fn diacritics_match_either_way() {
    // Recorded single hit (anonymised) "Mira Ekström", female 63 kg raw.
    let r = record("Mira Ekström", "mira-ekstrom", "female", "63", "IPF", LAST, [200.0, 120.0, 230.0, 550.0]);
    let archive = Archive::default()
        .search("Mira Ekstrom", vec![fixture_sc("search_single.json")])
        .search("Mira Ekström", vec![fixture_sc("search_single.json")])
        .record(r);
    let fake = serve(archive);
    let mut plain = person("plain", "Mira Ekstrom", Sex::Female, "63");
    plain.federation = Some("IPF".into());
    let mut accented = plain.clone();
    accented.id = "accented".into();
    accented.name = "Mira Ekström".into();
    let run = run(config(&fake.url), vec![plain, accented]);
    assert_eq!(confident(run.of("plain").outcome.as_ref().unwrap()).name, "Mira Ekström");
    assert!(matches!(run.of("accented").outcome, Ok(Match::Confident(_))));
}

#[test]
fn wrong_sex_and_far_off_class_are_checks() {
    let (h, r) = tess();
    let fake = serve(Archive::default().search("Tess Harlow", vec![page(vec![h])]).record(r));
    let people = vec![
        person("sex", "Tess Harlow", Sex::Male, "63"),
        person("class", "Tess Harlow", Sex::Female, "84"),
        person("near", "Tess Harlow", Sex::Female, "69"),
    ];
    let run = run(config(&fake.url), people);
    let (c, _) = check(run.of("sex").outcome.as_ref().unwrap());
    assert_eq!(c[0].conflict, Conflict::Hard);
    assert!(c[0].reasons_against.contains(&"On record as female, entered as male".to_owned()));
    let (c, _) = check(run.of("class").outcome.as_ref().unwrap());
    assert_eq!(c[0].conflict, Conflict::Soft);
    // One class up is not a conflict.
    let c = confident(run.of("near").outcome.as_ref().unwrap());
    assert!(c.reasons_for.contains(&"On record at 63 kg, one class from 69 kg".to_owned()));
}

#[test]
fn implausible_openers_are_a_check() {
    let (h, r) = tess();
    let fake = serve(Archive::default().search("Tess Harlow", vec![page(vec![h])]).record(r));
    let mut far = person("far", "Tess Harlow", Sex::Female, "63");
    far.opening_total_hint = Some(650.0);
    let mut fine = person("fine", "Tess Harlow", Sex::Female, "63");
    fine.opening_total_hint = Some(420.0);
    let run = run(config(&fake.url), vec![far, fine]);
    let (c, _) = check(run.of("far").outcome.as_ref().unwrap());
    assert!(c[0].reasons_against.contains(&"Openers add up to 650 kg, 144% of the best total 450 kg".to_owned()));
    let c = confident(run.of("fine").outcome.as_ref().unwrap());
    assert!(c.reasons_for.contains(&"Openers add up to 420 kg, 93% of the best total 450 kg".to_owned()));
}

#[test]
fn no_hits_and_partial_names_are_none() {
    let (h, r) = tess();
    let fake = serve(Archive::default().search("Tess Harl", vec![page(vec![h])]).record(r));
    let run = run(
        config(&fake.url),
        vec![person("none", "Nobody Here", Sex::Male, "83"), person("partial", "Tess Harl", Sex::Female, "63")],
    );
    assert_eq!(run.of("none").outcome, Ok(Match::None { searched: true }));
    assert_eq!(run.of("partial").outcome, Ok(Match::None { searched: true }));
    // Only the two searches: a partial name is never looked up further.
    assert_eq!(fake.requests(), 2);
    assert_eq!(run.summary.none, 2);
}

fn carrow_pages(exact_on: usize, pages: usize) -> Vec<Value> {
    (0..pages)
        .map(|p| {
            let mut items: Vec<Value> = (0..25)
                .map(|i| hit(&format!("Sam Carrowby{p}x{i}"), &format!("sam-carrowby-{p}-{i}"), "male", "83", "Raw", 600.0))
                .collect();
            if p == exact_on {
                items[24] = hit("Sam Carrow", "sam-carrow", "male", "83", "Raw", 600.0);
            }
            page(items)
        })
        .collect()
}

#[test]
fn exact_name_on_the_third_page_is_found() {
    let r = record("Sam Carrow", "sam-carrow", "male", "83", "AMP", LAST, [220.0, 140.0, 240.0, 600.0]);
    let fake = serve(Archive::default().search("Sam Carrow", carrow_pages(2, 3)).record(r));
    let run = run(config(&fake.url), vec![person("s", "Sam Carrow", Sex::Male, "83")]);
    assert_eq!(confident(run.of("s").outcome.as_ref().unwrap()).slug, "sam-carrow");
    let tools: Vec<String> = fake.log().iter().map(|l| l.tool()).collect();
    assert_eq!(tools, ["search_lifters", "search_lifters", "search_lifters", "get_lifter"]);
}

#[test]
fn a_capped_search_is_never_confident() {
    let r = record("Sam Carrow", "sam-carrow", "male", "83", "AMP", LAST, [220.0, 140.0, 240.0, 600.0]);
    let fake = serve(Archive::default().search("Sam Carrow", carrow_pages(0, 3)).record(r));
    let capped = Config { search_pages: 2, ..config(&fake.url) };
    let run = run(capped, vec![person("s", "Sam Carrow", Sex::Male, "83")]);
    // Found on page 1, but page 3 was never read: someone else of that name may be there.
    let (c, _) = check(run.of("s").outcome.as_ref().unwrap());
    assert_eq!(c[0].slug, "sam-carrow");
    assert_eq!(fake.log().iter().filter(|l| l.tool() == "search_lifters").count(), 2);
}

#[test]
fn at_most_three_records_are_fetched_per_person() {
    let hits: Vec<Value> =
        (1..=5).map(|i| hit(&format!("Lee Moss #{i}"), &format!("lee-moss-{i}"), "male", "83", "Raw", 600.0)).collect();
    let mut archive = Archive::default().search("Lee Moss", vec![page(hits)]);
    for i in 1..=5 {
        archive = archive.record(record(&format!("Lee Moss #{i}"), &format!("lee-moss-{i}"), "male", "83", "AMP", LAST, [1.0, 1.0, 1.0, 600.0]));
    }
    let fake = serve(archive);
    let run = run(config(&fake.url), vec![person("m", "Lee Moss", Sex::Male, "83")]);
    let (c, unchecked) = check(run.of("m").outcome.as_ref().unwrap());
    assert_eq!((c.len(), unchecked), (3, 2));
    assert_eq!(fake.log().iter().filter(|l| l.tool() == "get_lifter").count(), 3);
}
