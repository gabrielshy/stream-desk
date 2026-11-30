//! Check a theme pack zip the way the app's upload does, without installing it anywhere real:
//! `cargo run -p sd-theme --example check -- "<path to zip>"`.
//! It imports into a throwaway folder, prints every finding, then deletes the folder.

use std::path::PathBuf;

use sd_theme::{Error, Level, Report, import_zip};

fn show(report: &Report) {
    for f in &report.findings {
        let mark = match f.level {
            Level::Ok => "ok     ",
            Level::Warning => "WARNING",
            Level::Error => "ERROR  ",
        };
        println!("{mark} {}", f.text);
    }
}

fn main() {
    let Some(zip) = std::env::args().nth(1).map(PathBuf::from) else {
        eprintln!("usage: check <path to theme zip>");
        std::process::exit(2);
    };
    let library = std::env::temp_dir().join(format!("sd-theme-check-{}", std::process::id()));
    let outcome = import_zip(&zip, &library);
    match &outcome {
        Ok(pack) => {
            println!("ACCEPTED: {} (id {})", pack.name, pack.id);
            show(&pack.report);
            if let Some(m) = &pack.report.manifest {
                println!("scenes: {}", m.scenes.join(", "));
                println!("replay clip window: {:?}", m.replay.clip_window);
                println!("replay camera window: {:?}", m.replay.camera_window);
            }
        }
        Err(Error::Rejected(report)) => {
            println!("REJECTED");
            show(report);
        }
        Err(e) => println!("REJECTED: {e}"),
    }
    let _ = std::fs::remove_dir_all(&library);
    if outcome.is_err() {
        std::process::exit(1);
    }
}
