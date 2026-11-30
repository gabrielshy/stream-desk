//! "Export weigh-in sheet" (Lifters tab): the roster with what the saved lookup matched for each
//! lifter and how confident the match is, as a CSV to check at weigh-in.
//!
//! `weigh-in sheet.csv` in today's folder of the clip library (as the timestamps are), written by
//! the clip library's thread (`clips::write_text`). One row per lifter by lot: lot, name, class,
//! team, the profile the Lifters tab shows for them (the confirmed one, else the suggestion or
//! the candidate chosen for a check; none for a rejected or unmatched lifter): its last meet and
//! date and its best total on record in the meet's units, then the match confidence.

use crate::clips;
use crate::lifters::{Control, equipment, lifters_of, roster, units};
use crate::state::App;

pub const FILE: &str = "weigh-in sheet.csv";

/// The sheet's text (CRLF lines, quoted fields), `None` without a roster.
pub fn sheet(app: &App) -> Option<String> {
    let r = roster(app)?;
    let u = units(app, r);
    let unit = if u == sd_attempt::Units::Lb { "lb" } else { "kg" };
    let header = ["Lot", "Name", "Class", "Team", "Last meet on record", "Last meet date", &format!("Best total on record ({unit})"), "Confidence"];
    let mut lines = vec![header.iter().map(|h| clips::field(h)).collect::<Vec<_>>().join(",")];
    let mut people = lifters_of(r);
    people.sort_by(|a, b| a.lot.cmp(&b.lot).then(a.name.cmp(&b.name)));
    for e in people {
        let l = &app.lifters;
        let confidence = crate::confidence::assess(app, r, &e.lifter_id).confidence;
        let shows = l.control(&e.lifter_id) != Control::NotThisPerson && confidence != sd_attempt::Confidence::None;
        let profile = shows
            .then(|| l.shown_slug(&e.lifter_id))
            .flatten()
            .and_then(|s| l.cache.record(&s))
            .map(|rec| sd_attempt::profile(rec, equipment(e), u));
        let (meet, date) = profile.as_ref().and_then(|p| p.last_meet.as_ref()).map_or((String::new(), String::new()), |m| (m.name.clone(), m.date.clone()));
        let total = profile.and_then(|p| p.best.total).map(crate::ui::now::kg).unwrap_or_default();
        let lot = if e.lot > 0 { e.lot.to_string() } else { String::new() };
        let word = if shows { crate::ui::lifters::confidence_word(confidence).to_string() } else { String::new() };
        let row = [lot, e.name.clone(), e.class_label.clone(), e.team.clone(), meet, date, total, word];
        lines.push(row.iter().map(|f| clips::field(f)).collect::<Vec<_>>().join(","));
    }
    let mut text = lines.join("\r\n");
    text.push_str("\r\n");
    Some(text)
}

/// "Export weigh-in sheet".
pub fn export(app: &mut App) {
    let Some(text) = sheet(app) else {
        app.say("Weigh-in sheet not saved: no roster yet.");
        return;
    };
    if app.clips.library.as_os_str().is_empty() {
        app.say("Weigh-in sheet not saved: no clip library folder. Choose one on the OBS tab.");
        return;
    }
    let meet = app.lc.meet_name().unwrap_or(&app.meet_name).to_string();
    let path = clips::day_dir(&app.clips.library, &meet, &clips::wall_now().0).join(FILE);
    if !clips::write_text(app, path, text) {
        app.say("Weigh-in sheet not saved: the clip library thread could not start.");
    }
}
