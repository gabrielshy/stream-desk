//! Watch a LiftingCast meet and print one line per change (read-only, GET only).
//!
//!   cargo run -p sd-liftingcast --example watch -- <meet-id> [platform name or id] [options]
//!   cargo run -p sd-liftingcast --example watch -- --list [text]
//!   cargo run -p sd-liftingcast --example watch -- --play <file> [platform name or id] [--speed N] [--from S]
//!
//! By default the meet's public read-only copy is read with no credentials. Options:
//!   --password-from-env   read the main database with the password in LIFTINGCAST_PASSWORD
//!                         (the password is never taken from the command line)
//!   --record <file>       also write everything received to a JSON-lines recording
//!   --dump <dir>          first write the first few raw documents of each id prefix to
//!                         `<dir>/<prefix>.json` (any string equal to the password is replaced)
//!   --base-url <url>      another CouchDB host (e.g. https://couchdb.archive.liftingcast.com)
//!   --list [text]         list public meets dated yesterday to tomorrow (UTC, to cover every
//!                         time zone's "today"), optionally only those whose name or id contains text
//!   --play <file>         play a recording through the same printer; --speed N (default 1),
//!                         --from S jumps to S seconds into the recording first

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::Value;

use sd_liftingcast::meets::today_utc_days;
use sd_liftingcast::{
    Access, Config, Follower, MEETS_BASE_URL, Password, Player, Update, connect, connect_recording, fetch_all_docs,
    playback, public_meets,
};
use sd_model::MeetState;

const DUMP_PER_TYPE: usize = 5;

#[derive(Default)]
struct Args {
    positional: Vec<String>,
    dump: Option<PathBuf>,
    base_url: Option<String>,
    password_from_env: bool,
    record: Option<PathBuf>,
    list: bool,
    play: Option<PathBuf>,
    speed: f64,
    from: f64,
}

fn parse() -> Args {
    let mut a = Args { speed: 1.0, ..Args::default() };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dump" => a.dump = args.next().map(PathBuf::from),
            "--base-url" => a.base_url = args.next(),
            "--password-from-env" => a.password_from_env = true,
            "--record" => a.record = args.next().map(PathBuf::from),
            "--list" => a.list = true,
            "--play" => a.play = args.next().map(PathBuf::from),
            "--speed" => a.speed = args.next().and_then(|s| s.parse().ok()).unwrap_or(1.0),
            "--from" => a.from = args.next().and_then(|s| s.parse().ok()).unwrap_or(0.0),
            _ => a.positional.push(arg),
        }
    }
    a
}

fn usage() -> ! {
    eprintln!("usage: watch <meet-id> [platform name or id] [--password-from-env] [--record <file>]");
    eprintln!("             [--dump <dir>] [--base-url <url>]");
    eprintln!("       watch --list [text]");
    eprintln!("       watch --play <file> [platform name or id] [--speed N] [--from S]");
    std::process::exit(2);
}

/// The live follower or a recording, behind the same few calls.
enum Source {
    Live(Follower),
    Play(Box<Player>),
}

impl Source {
    fn drain(&self) -> Vec<Update> {
        match self {
            Source::Live(f) => f.drain(),
            Source::Play(p) => p.drain(),
        }
    }
    fn set_platform(&self, id: &str) {
        match self {
            Source::Live(f) => f.set_platform(id),
            Source::Play(p) => p.set_platform(id),
        }
    }
    fn data_age(&self) -> Option<Duration> {
        match self {
            Source::Live(f) => f.data_age(),
            Source::Play(p) => p.data_age(),
        }
    }
}

fn main() {
    let a = parse();
    if a.list {
        return list(a.positional.first().map(String::as_str));
    }
    let (source, wanted) = if let Some(file) = &a.play {
        let wanted = a.positional.first().cloned();
        match playback::open(file, None, a.speed) {
            Ok(p) => {
                if a.from > 0.0 {
                    p.jump_to(Duration::from_secs_f64(a.from));
                }
                (Source::Play(Box::new(p)), wanted)
            }
            Err(e) => {
                eprintln!("cannot play {}: {e}", file.display());
                std::process::exit(1);
            }
        }
    } else {
        let Some(meet_id) = a.positional.first().cloned() else { usage() };
        let mut config = if a.password_from_env {
            let Ok(password) = std::env::var("LIFTINGCAST_PASSWORD") else {
                eprintln!("--password-from-env: set LIFTINGCAST_PASSWORD to the meet password");
                std::process::exit(2);
            };
            Config::with_password(meet_id, password)
        } else {
            Config::public(meet_id)
        };
        if let Some(url) = &a.base_url {
            config.base_url = url.clone();
        }
        if let Some(dir) = &a.dump {
            match fetch_all_docs(&config) {
                Ok(docs) => write_dump(dir, docs, &config.access),
                Err(e) => eprintln!("dump failed: {e}"),
            }
        }
        let follower = match &a.record {
            Some(path) => match connect_recording(config, path) {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("cannot record to {}: {e}", path.display());
                    std::process::exit(1);
                }
            },
            None => connect(config),
        };
        (Source::Live(follower), a.positional.get(1).cloned())
    };
    watch(&source, wanted.as_deref());
}

fn watch(source: &Source, wanted: Option<&str>) {
    let start = Instant::now();
    let mut last_age_note = Instant::now();
    let mut picked = false;
    loop {
        for u in source.drain() {
            let t = start.elapsed().as_secs_f64();
            match u {
                Update::Status(s) => println!("[{t:6.1}] status: {s:?}"),
                Update::Platforms(list) => {
                    let names: Vec<String> = list.iter().map(|p| format!("{} \"{}\"", p.id, p.name)).collect();
                    println!("[{t:6.1}] platforms: {}", names.join(", "));
                    if let (Some(w), false) = (wanted, picked)
                        && let Some(p) = list.iter().find(|p| p.id == w || p.name.eq_ignore_ascii_case(w))
                    {
                        picked = true;
                        println!("[{t:6.1}] following platform {} \"{}\"", p.id, p.name);
                        source.set_platform(&p.id);
                    }
                }
                Update::Info(i) => println!(
                    "[{t:6.1}] meet: \"{}\" | {} | {} | {} ({}) | {} platform(s)",
                    i.name,
                    i.units,
                    i.federation,
                    i.date,
                    i.date_format,
                    i.platforms.len()
                ),
                Update::BreakTimer(b) => {
                    println!("[{t:6.1}] break timer: {}", b.map_or("stopped".to_owned(), |s| format!("{s} s")))
                }
                Update::Flags(f) => println!("[{t:6.1}] flags: {f:?}"),
                Update::Roster(r) => println!("[{t:6.1}] roster: {} entrant(s)", r.entrants.len()),
                Update::Meet(m) => println!("[{t:6.1}] {}", line(&m)),
            }
        }
        if last_age_note.elapsed() >= Duration::from_secs(5) {
            last_age_note = Instant::now();
            if let Some(age) = source.data_age().filter(|a| *a >= Duration::from_secs(20)) {
                println!("no data for {} s", age.as_secs());
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn line(m: &MeetState) -> String {
    let current = m.current();
    let name = current.map_or("-", |l| l.name.as_str());
    let weight = current
        .and_then(|l| l.attempts.of(m.lift).get(usize::from(m.attempt.saturating_sub(1))))
        .and_then(|a| a.weight)
        .map_or("-".to_owned(), |w| format!("{w}"));
    let clock = m.clock.map_or("off".to_owned(), |s| format!("{s} s"));
    let lights = m.lights.map_or("-".to_owned(), |l| format!("{:?} {:?} {:?}", l[0], l[1], l[2]));
    let mut next = m.upcoming().map(|l| l.name.as_str());
    let (deck, hole) = (next.next().unwrap_or("-"), next.next().unwrap_or("-"));
    format!(
        "current: {name} | {} {} | {weight} | {} | flight {} | clock {clock} | lights {lights} | on deck: {deck} | in the hole: {hole}",
        m.lift.label(),
        m.attempt,
        m.division,
        m.flight
    )
}

fn list(filter: Option<&str>) {
    let meets = match public_meets(MEETS_BASE_URL) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("cannot read the meet list: {e}");
            std::process::exit(1);
        }
    };
    let today = today_utc_days();
    let needle = filter.map(str::to_lowercase);
    let mut shown: Vec<_> = meets
        .iter()
        .filter(|m| m.days().is_some_and(|d| (today - 1..=today + 1).contains(&d)))
        .filter(|m| {
            needle.as_deref().is_none_or(|n| m.name.to_lowercase().contains(n) || m.id.to_lowercase().contains(n))
        })
        .collect();
    shown.sort_by(|a, b| a.days().cmp(&b.days()).then_with(|| a.name.cmp(&b.name)));
    for m in &shown {
        println!("{}  {}  {}", m.id, m.date, m.name);
    }
    println!("{} of {} public meets", shown.len(), meets.len());
}

fn write_dump(dir: &PathBuf, docs: Vec<Value>, access: &Access) {
    let mut by_prefix: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for mut doc in docs {
        let prefix = doc
            .get("_id")
            .and_then(Value::as_str)
            .and_then(|id| id.chars().next())
            .filter(char::is_ascii_alphanumeric)
            .map_or("other".to_owned(), |c| c.to_string());
        let list = by_prefix.entry(prefix).or_default();
        if list.len() < DUMP_PER_TYPE {
            if let Access::Password(password) = access {
                scrub(&mut doc, password);
            }
            list.push(doc);
        }
    }
    if let Err(e) = std::fs::create_dir_all(dir) {
        eprintln!("dump: cannot create {}: {e}", dir.display());
        return;
    }
    for (prefix, list) in by_prefix {
        let path = dir.join(format!("{prefix}.json"));
        let text = serde_json::to_string_pretty(&Value::Array(list)).unwrap_or_default();
        match std::fs::write(&path, text) {
            Ok(()) => println!("dump: wrote {}", path.display()),
            Err(e) => eprintln!("dump: cannot write {}: {e}", path.display()),
        }
    }
}

/// Replaces any string (value or key) equal to the password.
fn scrub(v: &mut Value, password: &Password) {
    const GONE: &str = "<password removed>";
    match v {
        Value::String(s) if password.matches(s) => *s = GONE.to_owned(),
        Value::Array(items) => items.iter_mut().for_each(|i| scrub(i, password)),
        Value::Object(map) => {
            let keys: Vec<String> = map.keys().filter(|k| password.matches(k)).cloned().collect();
            for k in keys {
                if let Some(val) = map.remove(&k) {
                    map.insert(GONE.to_owned(), val);
                }
            }
            map.values_mut().for_each(|i| scrub(i, password));
        }
        _ => {}
    }
}
