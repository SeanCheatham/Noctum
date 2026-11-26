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
