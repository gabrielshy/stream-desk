//! LiftingCast's public list of meets: `GET https://liftingcast.com/api/meets`, which answers
//! `{"docs":[{"_id","name","date","dateFormat","createDate","showOnHomePage"}, ...]}`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::http::{CouchClient, HttpError};

/// The site that serves `/api/meets`.
pub const MEETS_BASE_URL: &str = "https://liftingcast.com";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublicMeet {
    pub id: String,
    pub name: String,
    /// As listed, written per `date_format` (e.g. `"11/21/2026"`).
    pub date: String,
    /// E.g. `"MM/DD/YYYY"`; empty when absent.
    pub date_format: String,
}

impl PublicMeet {
    /// The date as days since 1970-01-01, read per `date_format` (`MM/DD/YYYY`, `DD/MM/YYYY`,
    /// `YYYY-MM-DD`, ...; any separator). `None` when it cannot be read.
    pub fn days(&self) -> Option<i64> {
        let nums: Vec<i64> =
            self.date.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect();
        let order: Vec<char> = self
            .date_format
            .to_ascii_uppercase()
            .split(|c: char| !c.is_ascii_alphabetic())
            .filter_map(|s| s.chars().next())
            .collect();
        let [a, b, c] = nums[..] else { return None };
        let (y, m, d) = match order[..] {
            ['D', 'M', 'Y'] => (c, b, a),
            ['Y', 'M', 'D'] => (a, b, c),
            ['Y', 'D', 'M'] => (a, c, b),
            _ => (c, a, b),
        };
        ((1..=12).contains(&m) && (1..=31).contains(&d)).then(|| days_from_civil(y, m as u32, d as u32))
    }
}

/// Blocking (run it on a worker thread). GET `<base>/api/meets`, no credentials. Entries without
/// a string `_id` are skipped.
pub fn public_meets(base: &str) -> Result<Vec<PublicMeet>, HttpError> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| HttpError::Transport(e.to_string()))?;
    let url = format!("{}/api/meets", base.trim_end_matches('/'));
    let client = CouchClient::plain(url, Duration::from_secs(30))?;
    let v = rt.block_on(client.get_json(""))?;
    let docs = v.get("docs").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let text = |d: &Value, k: &str| d.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
    Ok(docs
        .iter()
        .filter(|d| d.get("_id").is_some_and(Value::is_string))
        .map(|d| PublicMeet { id: text(d, "_id"), name: text(d, "name"), date: text(d, "date"), date_format: text(d, "dateFormat") })
        .collect())
}

/// Today (UTC) as days since 1970-01-01.
pub fn today_utc_days() -> i64 {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    i64::try_from(secs / 86_400).unwrap_or(0)
}

/// Days since 1970-01-01 for a proleptic Gregorian date (H. Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The inverse of [`days_from_civil`]: `(year, month, day)`.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}
