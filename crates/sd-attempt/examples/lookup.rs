//! Look a list of people up on Attempt and print what was found (read-only).
//!
//!   cargo run -p sd-attempt --example lookup -- <people.json> [--url <mcp url>] [--cache <file>]
//!                                              [--user-agent <text>] [--max-age-days N]
//!
//! `people.json` is a JSON array of `Person` (see `sd_attempt::Person`), for example
//! `[{"id":"l1","name":"Dana Whitfield","sex":"female","team":"","federation":"USAPL",
//!   "division":"Open","raw_or_equipped":"raw","weight_class":"63","body_weight":null,
//!   "opening_total_hint":null}]`.
//! `--cache <file>` is the output cache the app reads later (default location
//! `%APPDATA%\Stream Desk\attempt\<meet id>.json`; the folder must exist). One supervised run
//! fills it; a second run reuses fresh facts and makes no calls for them.
//! Do not point it at the real server without the owner's go-ahead.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use sd_attempt::{Config, Match, Person, Update, lookup};

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let mut file = None;
    let mut config = Config::default();
    while let Some(a) = args.next() {
        let mut value = |name: &str| args.next().ok_or_else(|| format!("{name} needs a value"));
        let r = match a.as_str() {
            "--url" => value("--url").map(|v| config.base_url = v),
            "--cache" => value("--cache").map(|v| config.cache_path = Some(PathBuf::from(v))),
            "--user-agent" => value("--user-agent").map(|v| config.user_agent = v),
            "--max-age-days" => value("--max-age-days")
                .and_then(|v| v.parse().map_err(|_| "--max-age-days takes a whole number".to_owned()))
                .map(|v| config.max_age_days = v),
            other if file.is_none() && !other.starts_with("--") => {
                file = Some(PathBuf::from(other));
                Ok(())
            }
            other => Err(format!("unknown argument {other}")),
        };
        if let Err(e) = r {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    }
    let Some(file) = file else {
        eprintln!("usage: lookup <people.json> [--url <mcp url>] [--cache <file>] [--user-agent <text>]");
        return ExitCode::FAILURE;
    };
    let people: Vec<Person> = match std::fs::read_to_string(&file).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string())) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("cannot read {}: {e}", file.display());
            return ExitCode::FAILURE;
        }
    };
    let names: Vec<(String, String)> = people.iter().map(|p| (p.id.clone(), p.name.clone())).collect();
    println!("looking up {} people at {}", people.len(), config.base_url);
    let job = lookup(config, people);
    loop {
        let Some(update) = job.recv_timeout(Duration::from_secs(120)) else {
            eprintln!("no update for two minutes; cancelling");
            job.cancel();
            continue;
        };
        match update {
            Update::Progress { done, total } => println!("  {done}/{total}"),
            Update::Person(r) => {
                let name = names.iter().find(|(id, _)| *id == r.person_id).map_or("?", |(_, n)| n.as_str());
                let text = match &r.outcome {
                    Ok(Match::Confident(c)) => format!("confident: {} ({}) score {}", c.slug, c.url, c.score),
                    Ok(Match::Check { candidates, unchecked }) => {
                        let list: Vec<String> = candidates
                            .iter()
                            .map(|c| format!("{} score {} for [{}] against [{}]", c.slug, c.score, c.reasons_for.join("; "), c.reasons_against.join("; ")))
                            .collect();
                        format!("check ({} more not looked up): {}", unchecked, list.join(" | "))
                    }
                    Ok(Match::None { searched }) => format!("none (searched: {searched})"),
                    Err(e) => format!("failed: {e}"),
                };
                let cached = if r.from_cache { " [from cache]" } else { "" };
                println!("{name}: {text}{cached} decision {:?}", r.decision);
            }
            Update::Finished(s) => {
                println!(
                    "done: {} confident, {} check, {} none, {} failed of {}; {:.1} s, {} calls{}",
                    s.confident,
                    s.check,
                    s.none,
                    s.failed,
                    s.total,
                    s.elapsed.as_secs_f32(),
                    s.calls,
                    if s.cancelled { ", cancelled" } else { "" }
                );
                if let Some(m) = s.stopped.or(s.cache_message) {
                    println!("note: {m}");
                }
                if let Some(a) = s.attribution {
                    println!("{a}");
                }
                return ExitCode::SUCCESS;
            }
        }
    }
}
