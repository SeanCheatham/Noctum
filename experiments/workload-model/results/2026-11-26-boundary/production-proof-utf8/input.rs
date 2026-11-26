//! UTF-8 tail selection from src/hashutil.rs.

pub fn tail_str(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut start = text.len() - max;
    while start > 0 && !text.is_char_boundary(start) {
        start -= 1;
    }
    text[start..].to_string()
}

#[test]
fn tail_keeps_the_end() {
        assert_eq!(tail_str("abcdef", 3), "def");
        assert_eq!(tail_str("héllo", 3), "llo");
        assert_eq!(tail_str("aé", 1), "é");
    }

#[test]
fn tail_keeps_whole_unicode_characters_at_byte_limits() {
        for (text, limit, expected) in [
            ("aéz", 2, "éz"),
            ("a界z", 2, "界z"),
            ("a界z", 3, "界z"),
            ("a🦀z", 2, "🦀z"),
            ("a🦀z", 3, "🦀z"),
            ("a🦀z", 4, "🦀z"),
            ("a🦀z", 5, "🦀z"),
            ("a🦀z", 1, "z"),
            ("a🦀z", 0, ""),
            ("a🦀z", 6, "a🦀z"),
            ("a🦀z", usize::MAX, "a🦀z"),
        ] {
            assert_eq!(
                tail_str(text, limit),
                expected,
                "text={text:?}, limit={limit}"
            );
        }
    }
