//! YouTube chapter lines from marks taken during the stream, e.g. "0:00 Start" and
//! "1:02:14 Flight B, Bench".
//!
//! YouTube's rules kept here: the first line is at 0:00, times ascend, and chapters are at least
//! 10 s apart. Marks are sorted by time (marks at the same time keep their given order); when no
//! mark is at 0 s a "0:00 Start" line is added; a mark less than [`MIN_GAP_S`] after the last
//! kept line is dropped (the earlier one wins). Marks with empty text are dropped; line breaks in
//! a text become spaces. YouTube also asks for at least three chapters; that is left to the caller.

/// The shortest gap YouTube allows between two chapters.
pub const MIN_GAP_S: u32 = 10;

/// `"0:00"`, `"12:05"`, `"1:02:14"`.
pub fn stamp(secs: u32) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// Chapter lines for `(stream_seconds, text)` marks. See the module docs for the rules.
pub fn youtube_chapters<S: AsRef<str>>(marks: &[(u32, S)]) -> Vec<String> {
    let mut sorted: Vec<(u32, String)> = marks
        .iter()
        .map(|(t, text)| (*t, text.as_ref().split_whitespace().collect::<Vec<_>>().join(" ")))
        .filter(|(_, text)| !text.is_empty())
        .collect();
    sorted.sort_by_key(|(t, _)| *t);
    if sorted.first().is_none_or(|(t, _)| *t != 0) {
        sorted.insert(0, (0, "Start".to_owned()));
    }
    let mut out = Vec::with_capacity(sorted.len());
    let mut last: Option<u32> = None;
    for (t, text) in sorted {
        // Sorted, so `t >= l`.
        if last.is_some_and(|l| t.saturating_sub(l) < MIN_GAP_S) {
            continue;
        }
        last = Some(t);
        out.push(format!("{} {text}", stamp(t)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps() {
        assert_eq!(stamp(0), "0:00");
        assert_eq!(stamp(9), "0:09");
        assert_eq!(stamp(725), "12:05");
        assert_eq!(stamp(3599), "59:59");
        assert_eq!(stamp(3600), "1:00:00");
        assert_eq!(stamp(3734), "1:02:14");
        assert_eq!(stamp(36_000 + 61), "10:01:01");
        assert_eq!(stamp(u32::MAX), "1193046:28:15");
    }

    #[test]
    fn adds_start_sorts_and_formats() {
        let marks = [(3734, "Flight B, Bench"), (725, "Flight A, Squat")];
        assert_eq!(youtube_chapters(&marks), ["0:00 Start", "12:05 Flight A, Squat", "1:02:14 Flight B, Bench"]);
    }

    #[test]
    fn a_mark_at_zero_replaces_start() {
        let marks = [(0, "Welcome".to_string()), (0, "Also zero".to_string()), (30, "Flight A".to_string())];
        assert_eq!(youtube_chapters(&marks), ["0:00 Welcome", "0:30 Flight A"]);
    }

    #[test]
    fn marks_closer_than_ten_seconds_are_dropped() {
        let marks = [(5, "Too early"), (10, "Ten"), (19, "Nine later"), (20, "Exactly ten"), (100, "  Spaced \n out  ")];
        assert_eq!(youtube_chapters(&marks), ["0:00 Start", "0:10 Ten", "0:20 Exactly ten", "1:40 Spaced out"]);
    }

    #[test]
    fn empty_input_and_empty_text() {
        let none: [(u32, &str); 0] = [];
        assert_eq!(youtube_chapters(&none), ["0:00 Start"]);
        assert_eq!(youtube_chapters(&[(0, " "), (50, "")]), ["0:00 Start"]);
        assert_eq!(youtube_chapters(&[(u32::MAX, "End"), (u32::MAX - 5, "Near end")]), ["0:00 Start", "1193046:28:10 Near end"]);
    }
}
