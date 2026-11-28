#[inline(never)]
pub fn hex_encode(input: &[u8]) -> String {
    let mut output = String::new();
    for byte in input {
        output.push_str(&format!("{byte:02x}"));
    }
    output
}

#[test]
fn encode_batch() {
    assert_eq!(hex_encode(&[]), "");
    assert_eq!(hex_encode(&[0, 15, 16, 128, 255]), "000f1080ff");
    for seed in 0..32u8 {
        let input = [seed; 64];
        assert_eq!(hex_encode(&input), format!("{seed:02x}").repeat(64));
    }
}

#[cfg(test)]
mod hex_encode_workload_tests {
    use super::hex_encode;
    use std::hint::black_box;

    #[test]
    fn empty_input_is_empty() {
        let input: &[u8] = &[];
        assert_eq!(black_box(hex_encode(black_box(input))), "");
    }

    #[test]
    fn boundary_bytes_match_existing_format() {
        for byte in [0u8, 15, 16, 128, 255] {
            let input = [byte];
            assert_eq!(
                black_box(hex_encode(black_box(&input))),
                black_box(format!("{byte:02x}"))
            );
        }
    }

    #[test]
    fn large_deterministic_input_matches_repeat_pattern() {
        let input = [0xA5u8; 1024];
        let expected = format!("{:02x}", 0xA5).repeat(1024);
        assert_eq!(black_box(hex_encode(black_box(&input))), black_box(expected));
    }

    #[test]
    fn fixed_workload_loop_count() {
        let input = [0x5Au8; 256];
        let mut total_len = 0usize;
        for _ in 0..100 {
            let output = hex_encode(black_box(&input));
            total_len += black_box(output.len());
        }
        assert_eq!(black_box(total_len), 256 * 2 * 100);
    }
}
