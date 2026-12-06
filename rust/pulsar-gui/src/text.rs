//! Small text helpers the apps share.

/// The first `n` characters of `s`.
pub fn first_chars(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

/// The last `n` characters of `s`.
pub fn last_chars(s: &str, n: usize) -> &str {
    match n.checked_sub(1).and_then(|k| s.char_indices().nth_back(k)) {
        Some((i, _)) => &s[i..],
        None if n == 0 => "",
        None => s,
    }
}

/// The words of `s` with one space between them.
pub fn squeeze(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The home folder as text: std's (HOME, else the password database's),
/// "~" when there is none.
pub fn home_dir() -> String {
    std::env::home_dir().map_or_else(|| "~".into(), |h| h.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters() {
        assert_eq!(first_chars("h\u{e9}llo", 2), "h\u{e9}");
        assert_eq!(first_chars("ab", 5), "ab");
        assert_eq!(last_chars("h\u{e9}llo", 4), "\u{e9}llo");
        assert_eq!(last_chars("ab", 5), "ab");
        assert_eq!(last_chars("ab", 2), "ab");
        assert_eq!(last_chars("ab", 0), "");
        assert_eq!(squeeze(" a  b\tc "), "a b c");
    }
}
