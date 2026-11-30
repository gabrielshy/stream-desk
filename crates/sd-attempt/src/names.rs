//! Name normalisation for matching, and the search text sent to Attempt.
//!
//! [`name_key`] is what two names must share to count as the same name:
//! * "Last, First" becomes "First Last" (one comma; a part after a comma that is only a suffix,
//!   as in "Smith, Jr.", is dropped rather than moved).
//! * Generational suffixes (Jr, Sr, II, III, IV, with or without a dot) are dropped when they are
//!   not the first word, and so are the archive's "#2"-style disambiguators.
//! * Lower case; Latin diacritics folded (é to e, ø to o, ß to ss, æ to ae, and combining marks
//!   removed); apostrophes removed (O'Neil is oneil); other punctuation (hyphens, dots, quotes,
//!   brackets, underscores, slashes) becomes a space; runs of spaces become one.
//!
//! [`search_text`] applies the same reordering and dropping but keeps the original letters and
//! punctuation: the server folds diacritics itself and matches on part of a name, so the cleaner
//! the text, the fewer unrelated hits.

const SUFFIXES: [&str; 5] = ["jr", "sr", "ii", "iii", "iv"];

/// The comparison key for a name (see the module docs). Empty when nothing is left.
pub fn name_key(name: &str) -> String {
    let ordered = reorder(name);
    let mut out = String::with_capacity(ordered.len());
    for c in ordered.chars().flat_map(char::to_lowercase) {
        match c {
            '\'' | '\u{2019}' | '\u{2018}' | '`' | '\u{02BC}' => {}
            '\u{0300}'..='\u{036F}' => {}
            c if c.is_alphanumeric() => match fold(c) {
                Some(s) => out.push_str(s),
                None => out.push(c),
            },
            _ => out.push(' '),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text to search Attempt with: reordered, suffixes and disambiguators dropped, spaces
/// collapsed, at most 80 characters. `None` when fewer than 2 characters are left.
pub fn search_text(name: &str) -> Option<String> {
    let text: String = reorder(name).chars().take(80).collect();
    let text = text.trim().to_owned();
    (text.chars().count() >= 2).then_some(text)
}

/// "Last, First Jr." to "First Last", words separated by single spaces.
fn reorder(name: &str) -> String {
    let parts: Vec<&str> = name.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
    let parts: Vec<&str> = parts
        .iter()
        .enumerate()
        .filter(|(i, p)| *i == 0 || !p.split_whitespace().all(is_suffix))
        .map(|(_, p)| *p)
        .collect();
    let joined = match parts.as_slice() {
        [last, first] => format!("{first} {last}"),
        other => other.join(" "),
    };
    joined
        .split_whitespace()
        .enumerate()
        .filter(|(i, w)| *i == 0 || !(is_suffix(w) || is_disambiguator(w)))
        .map(|(_, w)| w)
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_suffix(word: &str) -> bool {
    let w = word.trim_end_matches('.').to_ascii_lowercase();
    SUFFIXES.contains(&w.as_str())
}

/// The archive writes "Name #1", "Name #2" for different people with the same name.
fn is_disambiguator(word: &str) -> bool {
    word.strip_prefix('#').is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// Latin letters with diacritics (lower case) to plain ASCII.
fn fold(c: char) -> Option<&'static str> {
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ĵ' => "j",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => "s",
        'ţ' | 'ť' | 'ŧ' | 'ț' => "t",
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        'þ' => "th",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(name_key("  Dana   WHITFIELD "), "dana whitfield");
        assert_eq!(name_key("Whitfield, Dana"), "dana whitfield");
        assert_eq!(name_key("Dana Whitfield Jr."), "dana whitfield");
        assert_eq!(name_key("Whitfield, Dana, III"), "dana whitfield");
        assert_eq!(name_key("Whitfield Jr., Dana"), "dana whitfield");
        assert_eq!(name_key("Dana Whitfield #2"), "dana whitfield");
        assert_eq!(name_key("Mira Ekström"), "mira ekstrom");
        assert_eq!(name_key("Mira Ekstro\u{0308}m"), "mira ekstrom");
        assert_eq!(name_key("Søren Æbelø-Łukasz"), "soren aebelo lukasz");
        assert_eq!(name_key("Tess O'Rourke"), "tess orourke");
        assert_eq!(name_key("Tess O\u{2019}Rourke"), "tess orourke");
        assert_eq!(name_key("Ana-Lucía Brevan"), "ana lucia brevan");
        assert_eq!(name_key("J.R. Hale"), "j r hale");
        // A suffix-like first word is a name, not a suffix.
        assert_eq!(name_key("Ii Kato"), "ii kato");
        assert_eq!(name_key(""), "");
    }

    #[test]
    fn search_texts() {
        assert_eq!(search_text("Whitfield, Dana Jr.").as_deref(), Some("Dana Whitfield"));
        assert_eq!(search_text("Mira  Ekström").as_deref(), Some("Mira Ekström"));
        assert_eq!(search_text("A"), None);
        assert_eq!(search_text(&"x".repeat(100)).map(|s| s.len()), Some(80));
    }
}
