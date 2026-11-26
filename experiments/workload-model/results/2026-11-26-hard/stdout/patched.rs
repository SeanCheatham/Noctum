//! Output comparison from src/ports.rs. Keep binary bytes and line endings.

pub fn comparable_stdout(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let marker = b"finished in ";
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        let ending = if line.ends_with(b"\r\n") {
            2
        } else {
            usize::from(line.ends_with(b"\n"))
        };
        let content = &line[..line.len() - ending];
        let timer = content
            .windows(marker.len())
            .position(|part| part == marker);
        if let Some(index) = timer.filter(|_| content.starts_with(b"test result:")) {
            let duration = &content[index + marker.len()..];
            if let Some(number) = duration.strip_suffix(b"s") {
                if number.first().is_some_and(u8::is_ascii_digit)
                    && number.last().is_some_and(u8::is_ascii_digit)
                    && number.iter().all(|b| b.is_ascii_digit() || *b == b'.')
                    && number.iter().filter(|b| **b == b'.').count() <= 1
                {
                    out.extend_from_slice(&content[..index]);
                    out.extend_from_slice(b"finished in TIME");
                    out.extend_from_slice(&line[line.len() - ending..]);
                    continue;
                }
            }
        }
        out.extend_from_slice(line);
    }
    out
}

#[test]
fn output_comparison_keeps_non_utf8_bytes_and_plain_text_timers() {
        assert_ne!(comparable_stdout(b"\xff\n"), comparable_stdout(b"\xfe\n"));
        let plain = b"test result: input finished in a different state\n";
        assert_eq!(comparable_stdout(plain), plain);
        let binary = b"\xff\nfinished in 0.01s\n";
        assert_eq!(comparable_stdout(binary), binary);
    }

#[test]
fn libtest_duration_is_not_part_of_the_comparison() {
        let slow = b"test tests::encode_batch ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.42s\n";
        let fast = b"test tests::encode_batch ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n";
        assert_eq!(comparable_stdout(slow), comparable_stdout(fast));
        let failed = b"test tests::encode_batch ... ok\ntest result: ok. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n";
        assert_ne!(comparable_stdout(slow), comparable_stdout(failed));
    }

#[cfg(test)]
mod comparable_stdout_tests {
    use super::comparable_stdout;
    use std::hint::black_box;

    #[test]
    fn empty_input_is_unchanged() {
        let input = b"";
        assert_eq!(comparable_stdout(black_box(input)), input);
    }

    #[test]
    fn line_without_newline_is_preserved() {
        let input = b"test result: ok. 1 passed; finished in 0.42s";
        let expected = b"test result: ok. 1 passed; finished in TIME";
        assert_eq!(comparable_stdout(black_box(input)), expected);
    }

    #[test]
    fn crlf_line_ending_is_preserved() {
        let input = b"test result: ok. 1 passed; finished in 0.42s\r\n";
        let expected = b"test result: ok. 1 passed; finished in TIME\r\n";
        assert_eq!(comparable_stdout(black_box(input)), expected);
    }

    #[test]
    fn malformed_timer_is_left_unchanged() {
        let input = b"test result: ok. 1 passed; finished in s\n";
        assert_eq!(comparable_stdout(black_box(input)), input);
        let input = b"test result: ok. 1 passed; finished in 1.2.3s\n";
        assert_eq!(comparable_stdout(black_box(input)), input);
        let input = b"test result: ok. 1 passed; finished in .5s\n";
        assert_eq!(comparable_stdout(black_box(input)), input);
    }

    #[test]
    fn marker_without_test_result_prefix_is_left_unchanged() {
        let input = b"finished in 0.42s\n";
        assert_eq!(comparable_stdout(black_box(input)), input);
    }

    #[test]
    fn binary_bytes_and_plain_text_timers_are_preserved() {
        let plain = b"test result: input finished in a different state\n";
        assert_eq!(comparable_stdout(black_box(plain)), plain);
        let binary = b"\xff\nfinished in 0.01s\n";
        assert_eq!(comparable_stdout(black_box(binary)), binary);
    }

    #[test]
    fn fixed_workload_comparison_is_stable() {
        let slow = b"test tests::encode_batch ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.42s\n";
        let fast = b"test tests::encode_batch ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n";
        let mut slow_out = Vec::new();
        let mut fast_out = Vec::new();
        for _ in 0..100 {
            slow_out = comparable_stdout(black_box(slow));
            fast_out = comparable_stdout(black_box(fast));
        }
        assert_eq!(black_box(slow_out), black_box(fast_out));
    }
}
