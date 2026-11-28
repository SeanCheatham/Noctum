#[inline(never)]
pub fn is_rotation(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    if a.is_empty() {
        return true;
    }
    for shift in 0..a.len() {
        let rotated: Vec<u8> = a.iter().skip(shift).chain(a.iter().take(shift)).copied().collect();
        if rotated == b {
            return true;
        }
    }
    false
}

#[test]
fn encode_batch() {
    assert!(is_rotation(b"", b""));
    assert!(is_rotation(b"abcd", b"cdab"));
    assert!(!is_rotation(b"abcd", b"abdc"));
    assert!(!is_rotation(b"a", b""));
    for shift in 0..32 {
        let input: Vec<u8> = (0..32).collect();
        let rotated: Vec<u8> = input[shift..].iter().chain(input[..shift].iter()).copied().collect();
        assert!(is_rotation(&input, &rotated));
    }
}

#[cfg(test)]
mod rotation_tests {
    use super::is_rotation;
    use std::hint::black_box;

    #[test]
    fn empty_inputs_are_rotation() {
        let result = is_rotation(black_box(b""), black_box(b""));
        assert!(black_box(result));
    }

    #[test]
    fn single_byte_inputs() {
        let same = is_rotation(black_box(b"a"), black_box(b"a"));
        assert!(black_box(same));
        let different = is_rotation(black_box(b"a"), black_box(b"b"));
        assert!(!black_box(different));
    }

    #[test]
    fn mismatched_lengths_are_not_rotation() {
        let result = is_rotation(black_box(b"abc"), black_box(b"abcd"));
        assert!(!black_box(result));
    }

    #[test]
    fn duplicate_bytes_rotation_is_true() {
        let result = is_rotation(black_box(b"aaa"), black_box(b"a"));
        assert!(!black_box(result));
        let result = is_rotation(black_box(b"aaa"), black_box(b"aaa"));
        assert!(black_box(result));
    }

    #[test]
    fn large_input_rotation_is_true() {
        let input: Vec<u8> = (0..1024u16).map(|i| (i % 251) as u8).collect();
        let shift = 37usize;
        let rotated: Vec<u8> = input[shift..].iter().chain(input[..shift].iter()).copied().collect();
        let result = is_rotation(black_box(&input), black_box(&rotated));
        assert!(black_box(result));
    }

    #[test]
    fn large_input_non_rotation_is_false() {
        let input: Vec<u8> = (0..1024u16).map(|i| (i % 251) as u8).collect();
        let mut changed = input.clone();
        changed[0] = changed[0].wrapping_add(1);
        let result = is_rotation(black_box(&input), black_box(&changed));
        assert!(!black_box(result));
    }

    #[test]
    fn fixed_performance_workload() {
        const PERF_ITERS: usize = 64;
        let input: Vec<u8> = (0..256u16).map(|i| (i % 256) as u8).collect();
        let shift = 91usize;
        let rotated: Vec<u8> = input[shift..].iter().chain(input[..shift].iter()).copied().collect();
        let mut all_true = true;
        for _ in 0..PERF_ITERS {
            all_true &= is_rotation(black_box(&input), black_box(&rotated));
        }
        assert!(black_box(all_true));
    }
}
