//! Shared helpers for the job, matching and cache tests (included with `#[path]`).

#![allow(dead_code)]

use std::time::Duration;

use sd_attempt::{Config, Date, Equipment, Job, Person, PersonResult, Sex, Summary, Update, lookup};

pub fn today() -> Date {
    Date::parse("2026-11-21").unwrap()
}

pub fn config(url: &str) -> Config {
    Config {
        base_url: url.to_owned(),
        user_agent: "stream-desk-test/0.1".into(),
        call_timeout: Duration::from_secs(3),
        calls_per_second: 1000.0,
        max_in_flight: 2,
        backoff: Duration::from_millis(10),
        today: Some(today()),
        ..Config::default()
    }
}

pub fn person(id: &str, name: &str, sex: Sex, class: &str) -> Person {
    Person {
        id: id.into(),
        name: name.into(),
        sex: Some(sex),
        team: "Test Barbell".into(),
        federation: Some("AMP".into()),
        division: "Open".into(),
        raw_or_equipped: Some(Equipment::Raw),
        weight_class: class.into(),
        body_weight: None,
        opening_total_hint: None,
    }
}

pub struct Run {
    pub results: Vec<PersonResult>,
    pub summary: Summary,
    pub progress: Vec<(u32, u32)>,
}

impl Run {
    pub fn of(&self, id: &str) -> &PersonResult {
        self.results.iter().find(|r| r.person_id == id).unwrap()
    }
}

/// Collects a job's updates until `Finished` (fails after 20 s).
pub fn finish(job: &Job) -> Run {
    let mut results = Vec::new();
    let mut progress = Vec::new();
    loop {
        match job.recv_timeout(Duration::from_secs(20)) {
            Some(Update::Progress { done, total }) => progress.push((done, total)),
            Some(Update::Person(r)) => results.push(*r),
            Some(Update::Finished(summary)) => return Run { results, summary, progress },
            None => panic!("job did not finish"),
        }
    }
}

pub fn run(config: Config, people: Vec<Person>) -> Run {
    let job = lookup(config, people);
    finish(&job)
}
