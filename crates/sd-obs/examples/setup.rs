//! "Set up OBS for me" against a real OBS at 127.0.0.1:4455, then exit. The password comes from
//! `OBS_WS_PASSWORD`. It refuses to run while the stream is live.
//!
//!     OBS_WS_PASSWORD=... cargo run -p sd-obs --example setup -- [camera input] [safe slate path]
//!
//! It goes through `sd_obs::connect`, so like the app it starts the replay buffer if it is
//! enabled in OBS and stopped.

use std::time::{Duration, Instant};

use sd_obs::{Cmd, Config, Password, SetupReport, Status, Update};

const WAIT: Duration = Duration::from_secs(20);

fn main() {
    if let Err(e) = run() {
        eprintln!("setup failed: {e}");
        std::process::exit(1);
    }
}

/// The next update matching `f`, or an error after `WAIT`. A lost connection ends the wait.
fn wait_for<T>(obs: &sd_obs::Obs, mut f: impl FnMut(&Update) -> Option<T>) -> Result<T, String> {
    let start = Instant::now();
    while start.elapsed() < WAIT {
        while let Some(u) = obs.try_recv() {
            match &u {
                Update::Status(Status::AuthFailed) => return Err("wrong password (set OBS_WS_PASSWORD)".into()),
                Update::Status(Status::Unreachable) => return Err("OBS is not reachable at 127.0.0.1:4455".into()),
                Update::Status(Status::Reconnecting) => return Err("the connection to OBS was lost".into()),
                _ => {}
            }
            if let Some(t) = f(&u) {
                return Ok(t);
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err("timed out waiting for OBS".into())
}

fn list(v: &[String]) -> String {
    if v.is_empty() { "none".into() } else { v.join(", ") }
}

fn print(r: &SetupReport) {
    println!("canvas: {}x{}", r.canvas.0, r.canvas.1);
    println!("scenes created: {}", list(&r.created_scenes));
    println!("scenes already there: {}", list(&r.existing_scenes));
    println!("scenes laid out again: {}", list(&r.repaired_scenes));
    println!("items added to existing scenes: {}", list(&r.added_items));
    println!("sources created: {}", list(&r.created_sources));
    println!("sources already there: {}", list(&r.existing_sources));
    for n in &r.notes {
        println!("note: {n}");
    }
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let config = Config {
        password: Password::new(std::env::var("OBS_WS_PASSWORD").unwrap_or_default()),
        camera_source: args.next().filter(|s| !s.is_empty()),
        safe_slate: args.next().map(Into::into).unwrap_or_default(),
        ..Config::default()
    };
    let obs = sd_obs::connect(config);
    let version = wait_for(&obs, |u| match u {
        Update::Status(Status::Connected { obs_version }) => Some(obs_version.clone()),
        _ => None,
    })?;
    println!("connected to OBS {version}");
    // The health sweep after connecting reports the stream first.
    let live = wait_for(&obs, |u| match u {
        Update::Stream { live, .. } => Some(*live),
        _ => None,
    })?;
    if live {
        return Err("the stream is live; not changing any scene".into());
    }
    obs.send(Cmd::SetupScenes);
    let report = wait_for(&obs, |u| match u {
        Update::SetupDone(r) => Some(Ok(r.clone())),
        Update::SetupFailed(why) => Some(Err(why.clone())),
        _ => None,
    })??;
    print(&report);
    Ok(())
}
