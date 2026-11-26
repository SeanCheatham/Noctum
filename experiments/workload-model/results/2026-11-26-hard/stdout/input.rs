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
