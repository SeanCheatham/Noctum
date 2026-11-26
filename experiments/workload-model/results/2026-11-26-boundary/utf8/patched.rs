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
mod tail_str_workload_tests {
    use super::tail_str;
    use std::hint::black_box;

    #[test]
    fn empty_input_returns_empty() {
        assert_eq!(black_box(tail_str(black_box(""), black_box(0))), black_box(""));
        assert_eq!(black_box(tail_str(black_box(""), black_box(5))), black_box(""));
    }

    #[test]
    fn zero_max_returns_empty_for_nonempty_text() {
        assert_eq!(black_box(tail_str(black_box("abc"), black_box(0))), black_box(""));
        assert_eq!(black_box(tail_str(black_box("héllo"), black_box(0))), black_box(""));
        assert_eq!(black_box(tail_str(black_box("😀"), black_box(0))), black_box(""));
    }

    #[test]
    fn ordinary_and_oversized_max_return_whole_text() {
        assert_eq!(black_box(tail_str(black_box("abcdef"), black_box(10))), black_box("abcdef"));
        assert_eq!(black_box(tail_str(black_box("héllo"), black_box(100))), black_box("héllo"));
        assert_eq!(black_box(tail_str(black_box("😀"), black_box(usize::MAX))), black_box("😀"));
    }

    #[test]
    fn ascii_boundary_cases_use_exact_end_text() {
        assert_eq!(black_box(tail_str(black_box("abcdef"), black_box(6))), black_box("abcdef"));
        assert_eq!(black_box(tail_str(black_box("abcdef"), black_box(3))), black_box("def"));
        assert_eq!(black_box(tail_str(black_box("abcdef"), black_box(0))), black_box(""));
    }

    #[test]
    fn two_byte_char_limits_move_backward_to_char_boundary() {
        assert_eq!(black_box(tail_str(black_box("é"), black_box(1))), black_box("é"));
        assert_eq!(black_box(tail_str(black_box("é"), black_box(2))), black_box("é"));
        assert_eq!(black_box(tail_str(black_box("é"), black_box(0))), black_box(""));
        assert_eq!(black_box(tail_str(black_box("é"), black_box(3))), black_box("é"));
        assert_eq!(black_box(tail_str(black_box("xéy"), black_box(1))), black_box("y"));
        assert_eq!(black_box(tail_str(black_box("xéy"), black_box(2))), black_box("éy"));
        assert_eq!(black_box(tail_str(black_box("xéy"), black_box(3))), black_box("éy"));
        assert_eq!(black_box(tail_str(black_box("xéy"), black_box(4))), black_box("xéy"));
    }

    #[test]
    fn three_byte_char_limits_move_backward_to_char_boundary() {
        assert_eq!(black_box(tail_str(black_box("€"), black_box(1))), black_box("€"));
        assert_eq!(black_box(tail_str(black_box("€"), black_box(2))), black_box("€"));
        assert_eq!(black_box(tail_str(black_box("€"), black_box(3))), black_box("€"));
        assert_eq!(black_box(tail_str(black_box("€"), black_box(0))), black_box(""));
        assert_eq!(black_box(tail_str(black_box("€"), black_box(4))), black_box("€"));
        assert_eq!(black_box(tail_str(black_box("x€y"), black_box(1))), black_box("y"));
        assert_eq!(black_box(tail_str(black_box("x€y"), black_box(2))), black_box("€y"));
        assert_eq!(black_box(tail_str(black_box("x€y"), black_box(3))), black_box("€y"));
        assert_eq!(black_box(tail_str(black_box("x€y"), black_box(4))), black_box("€y"));
        assert_eq!(black_box(tail_str(black_box("x€y"), black_box(5))), black_box("x€y"));
    }

    #[test]
    fn four_byte_char_limits_cut_inside_and_move_backward() {
        assert_eq!(black_box(tail_str(black_box("😀"), black_box(1))), black_box("😀"));
        assert_eq!(black_box(tail_str(black_box("😀"), black_box(2))), black_box("😀"));
        assert_eq!(black_box(tail_str(black_box("😀"), black_box(3))), black_box("😀"));
        assert_eq!(black_box(tail_str(black_box("😀"), black_box(4))), black_box("😀"));
        assert_eq!(black_box(tail_str(black_box("😀"), black_box(0))), black_box(""));
        assert_eq!(black_box(tail_str(black_box("😀"), black_box(5))), black_box("😀"));
        assert_eq!(black_box(tail_str(black_box("x😀y"), black_box(1))), black_box("y"));
        assert_eq!(black_box(tail_str(black_box("x😀y"), black_box(2))), black_box("😀y"));
        assert_eq!(black_box(tail_str(black_box("x😀y"), black_box(3))), black_box("😀y"));
        assert_eq!(black_box(tail_str(black_box("x😀y"), black_box(4))), black_box("😀y"));
        assert_eq!(black_box(tail_str(black_box("x😀y"), black_box(5))), black_box("😀y"));
        assert_eq!(black_box(tail_str(black_box("x😀y"), black_box(6))), black_box("x😀y"));
    }

    #[test]
    fn tail_str_fixed_workload() {
        let text = "x😀y";
        let max = 2;
        let mut total_len = 0usize;
        for _ in 0..100 {
            let out = tail_str(black_box(text), black_box(max));
            total_len += black_box(out.len());
        }
        assert_eq!(black_box(total_len), black_box(100 * 5));
    }
}
