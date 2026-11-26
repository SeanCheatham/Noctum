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

#[cfg(test)]
mod tail_str_tests {
    use super::tail_str;
    use std::hint::black_box;

    #[test]
    fn tail_str_empty_input_and_zero_max() {
        let text = black_box("");
        let max = black_box(0usize);
        let result = black_box(tail_str(text, max));
        assert_eq!(result, "");

        let text = black_box("abc");
        let max = black_box(0usize);
        let result = black_box(tail_str(text, max));
        assert_eq!(result, "");
    }

    #[test]
    fn tail_str_max_larger_than_len() {
        let text = black_box("abc");
        let max = black_box(10usize);
        let result = black_box(tail_str(text, max));
        assert_eq!(result, "abc");
    }

    #[test]
    fn tail_str_multibyte_suffix_is_valid_suffix() {
        let text = black_box("héllo");
        let max = black_box(2usize);
        let result = black_box(tail_str(text, max));
        assert!(text.ends_with(result.as_str()));
        assert!(result.len() <= 2);
        assert!(result.chars().count() <= 2);
    }

    #[test]
    fn tail_str_large_input_suffix_limit() {
        let text = black_box("a".repeat(10_000));
        let max = black_box(7usize);
        let result = black_box(tail_str(&text, max));
        assert!(text.ends_with(result.as_str()));
        assert_eq!(result.len(), 7);
    }

    #[test]
    fn tail_str_fixed_workload() {
        let text = black_box("abcdefghijklmnop");
        let max = black_box(5usize);
        let mut total_len = 0usize;
        for _ in 0..100 {
            let result = black_box(tail_str(text, max));
            assert!(text.ends_with(result.as_str()));
            assert!(result.len() <= 5);
            total_len += black_box(result.len());
        }
        assert!(total_len > 0);
    }
}
