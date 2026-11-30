//! The Meet setup tab's "Meet link or ID" field: a pasted LiftingCast link, or the bare meet ID.

/// What the field says when [`meet_id_from`] finds no meet in it.
pub const NOT_A_MEET: &str = "That doesn't look like a LiftingCast meet link or ID.";

/// A meet ID is 6 to 32 lowercase letters and digits (real ones are `m` and about 11 more).
fn id_shaped(s: &str) -> bool {
    (6..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// The meet ID in `input`, after trimming spaces:
/// * any text containing `/meets/`: the run of lowercase letters and digits right after the first
///   `/meets/`, which must be 6 to 32 long and end the text or be followed by `/`, `?` or `#`
///   (so `https://liftingcast.com/meets/mkkqgh1kxe8m/results?x=1` gives `mkkqgh1kxe8m`);
/// * otherwise the whole text, if it is 6 to 32 lowercase letters and digits.
///
/// `None` for anything else (no guessing: uppercase, dashes or spaces inside are rejected).
pub fn meet_id_from(input: &str) -> Option<String> {
    let s = input.trim();
    if let Some(at) = s.find("/meets/") {
        let rest = &s[at + "/meets/".len()..];
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let id = &rest[..end];
        return id_shaped(id).then(|| id.to_string());
    }
    id_shaped(s).then(|| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::meet_id_from;

    #[test]
    fn a_full_link_with_extra_path_and_query() {
        let link = "https://liftingcast.com/meets/mkkqgh1kxe8m/lifting/platforms/pb36fa0im0tr?view=board#top";
        assert_eq!(meet_id_from(link).as_deref(), Some("mkkqgh1kxe8m"));
    }

    #[test]
    fn a_link_to_the_results_page() {
        assert_eq!(meet_id_from("https://liftingcast.com/meets/mkkqgh1kxe8m/results").as_deref(), Some("mkkqgh1kxe8m"));
        assert_eq!(meet_id_from("liftingcast.com/meets/mkkqgh1kxe8m").as_deref(), Some("mkkqgh1kxe8m"), "no scheme, no tail");
    }

    #[test]
    fn a_bare_id() {
        assert_eq!(meet_id_from("mkkqgh1kxe8m").as_deref(), Some("mkkqgh1kxe8m"));
    }

    #[test]
    fn surrounding_spaces() {
        assert_eq!(meet_id_from("  mkkqgh1kxe8m \t").as_deref(), Some("mkkqgh1kxe8m"));
        assert_eq!(meet_id_from(" https://liftingcast.com/meets/mkkqgh1kxe8m/results\n").as_deref(), Some("mkkqgh1kxe8m"));
    }

    #[test]
    fn rubbish() {
        for bad in [
            "",
            "   ",
            "hello world",
            "demo-meet-2026",
            "MKKQGH1KXE8M",
            "abc12",
            "https://liftingcast.com/",
            "https://liftingcast.com/meets/",
            "https://liftingcast.com/meets/ab1/results",
            "https://liftingcast.com/meets/mkkq-gh1kxe8m",
            "https://liftingcast.com/meets/mkkqgh1kxe8m.html",
            "a123456789012345678901234567890123",
        ] {
            assert_eq!(meet_id_from(bad), None, "{bad:?}");
        }
    }
}
