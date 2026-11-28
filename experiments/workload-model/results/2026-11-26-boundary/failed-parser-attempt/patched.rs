//! Profile record parsing from src/profile.rs.

use anyhow::{Context, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileDump {
    pub total: u64,
    pub blocks: Vec<(u64, u64)>,
    pub error: Option<String>,
}

pub fn parse_dump(text: &str) -> Result<ProfileDump> {
    let mut total = None;
    let mut blocks = Vec::new();
    let mut error = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        match parts.next() {
            Some("total") => {
                total = Some(
                    parts
                        .next()
                        .context("total is missing a count")?
                        .parse::<u64>()
                        .context("total is not an integer")?,
                );
            }
            Some("bb") => {
                let pc = parse_pc(parts.next().context("bb is missing a pc")?)?;
                let count = parts
                    .next()
                    .context("bb is missing a count")?
                    .parse::<u64>()
                    .context("bb count is not an integer")?;
                blocks.push((pc, count));
            }
            Some("error") => {
                error = Some(parts.collect::<Vec<_>>().join(" "));
            }
            Some(other) => {
                anyhow::bail!("unknown profile record {other}");
            }
            None => {}
        }
    }
    Ok(ProfileDump {
        total: total.unwrap_or(0),
        blocks,
        error,
    })
}

fn parse_pc(text: &str) -> Result<u64> {
    let hex = text.strip_prefix("0x").unwrap_or(text);
    u64::from_str_radix(hex, 16).with_context(|| format!("bad pc {text}"))
}

#[test]
fn reads_profile_records() {
    let dump = parse_dump("total 1000\nbb 0x1000 700\nbb 0x2000 200\n").unwrap();
    assert_eq!(dump.total, 1000);
    assert_eq!(dump.blocks, vec![(0x1000, 700), (0x2000, 200)]);
    assert_eq!(dump.error, None);
}

#[test]
fn reads_error_record() {
    let dump = parse_dump("total 10\nerror second_fence\n").unwrap();
    assert_eq!(dump.error.as_deref(), Some("second_fence"));
}

#[cfg(test)]
mod parse_dump_tests {
    use super::parse_dump;
    use std::hint::black_box;

    #[test]
    fn empty_input_defaults_total_and_keeps_empty_blocks() {
        let input = black_box("");
        let dump = black_box(parse_dump(input).unwrap());
        assert_eq!(dump.total, 0);
        assert_eq!(dump.blocks, Vec::<(u64, u64)>::new());
        assert_eq!(dump.error, None);
    }

    #[test]
    fn blank_lines_and_comments_are_skipped() {
        let input = black_box("# comment\n\ntotal 7\n# another\n");
        let dump = black_box(parse_dump(input).unwrap());
        assert_eq!(dump.total, 7);
        assert_eq!(dump.blocks, Vec::<(u64, u64)>::new());
        assert_eq!(dump.error, None);
    }

    #[test]
    fn zero_total_alone_keeps_empty_blocks() {
        let input = black_box("total 0\n");
        let dump = black_box(parse_dump(input).unwrap());
        assert_eq!(dump.total, 0);
        assert_eq!(dump.blocks, Vec::<(u64, u64)>::new());
        assert_eq!(dump.error, None);
    }

    #[test]
    fn complete_valid_zero_valued_record_is_preserved() {
        let input = black_box("total 0\nbb 0x0 0\n");
        let dump = black_box(parse_dump(input).unwrap());
        assert_eq!(dump.total, 0);
        assert_eq!(dump.blocks, vec![(0, 0)]);
        assert_eq!(dump.error, None);
    }

    #[test]
    fn ordinary_records_preserve_order_and_fields() {
        let input = black_box("total 1000\nbb 0x1000 700\nbb 0x2000 200\n");
        let dump = black_box(parse_dump(input).unwrap());
        assert_eq!(dump.total, 1000);
        assert_eq!(dump.blocks, vec![(0x1000, 700), (0x2000, 200)]);
        assert_eq!(dump.error, None);
    }

    #[test]
    fn error_record_joins_multiple_words() {
        let input = black_box("total 10\nerror second fence line\n");
        let dump = black_box(parse_dump(input).unwrap());
        assert_eq!(dump.total, 10);
        assert_eq!(dump.blocks, Vec::<(u64, u64)>::new());
        assert_eq!(dump.error.as_deref(), Some("second fence line"));
    }

    #[test]
    fn total_max_value_is_accepted() {
        let input = black_box(format!("total {}\n", u64::MAX));
        let dump = black_box(parse_dump(&input).unwrap());
        assert_eq!(dump.total, u64::MAX);
        assert_eq!(dump.blocks, Vec::<(u64, u64)>::new());
        assert_eq!(dump.error, None);
    }

    #[test]
    fn total_overflow_is_rejected() {
        let input = black_box(format!("total {}\n", u64::MAX.checked_add(1).unwrap()));
        let err = parse_dump(&input).unwrap_err();
        assert_eq!(err.to_string(), "total is not an integer");
    }

    #[test]
    fn block_count_max_value_is_accepted() {
        let input = black_box(format!("bb 0x10 {}\n", u64::MAX));
        let dump = black_box(parse_dump(&input).unwrap());
        assert_eq!(dump.total, 0);
        assert_eq!(dump.blocks, vec![(0x10, u64::MAX)]);
        assert_eq!(dump.error, None);
    }

    #[test]
    fn block_count_overflow_is_rejected() {
        let input = black_box(format!("bb 0x10 {}\n", u64::MAX.checked_add(1).unwrap()));
        let err = parse_dump(&input).unwrap_err();
        assert_eq!(err.to_string(), "bb count is not an integer");
    }

    #[test]
    fn pc_max_value_is_accepted() {
        let input = black_box("bb 0xFFFFFFFFFFFFFFFF 1\n");
        let dump = black_box(parse_dump(input).unwrap());
        assert_eq!(dump.total, 0);
        assert_eq!(dump.blocks, vec![(u64::MAX, 1)]);
        assert_eq!(dump.error, None);
    }

    #[test]
    fn pc_overflow_is_rejected() {
        let input = black_box("bb 0x1_0000_0000_0000_0000 1\n");
        let err = parse_dump(input).unwrap_err();
        assert_eq!(err.to_string(), "bad pc 0x1_0000_0000_0000_0000");
    }

    #[test]
    fn pc_without_prefix_is_accepted() {
        let input = black_box("bb 10 2\n");
        let dump = black_box(parse_dump(input).unwrap());
        assert_eq!(dump.blocks, vec![(0x10, 2)]);
    }

    #[test]
    fn missing_total_count_is_rejected() {
        let input = black_box("total\n");
        let err = parse_dump(input).unwrap_err();
        assert_eq!(err.to_string(), "total is missing a count");
    }

    #[test]
    fn malformed_total_is_rejected() {
        let input = black_box("total nope\n");
        let err = parse_dump(input).unwrap_err();
        assert_eq!(err.to_string(), "total is not an integer");
    }

    #[test]
    fn missing_block_pc_is_rejected() {
        let input = black_box("bb\n");
        let err = parse_dump(input).unwrap_err();
        assert_eq!(err.to_string(), "bb is missing a pc");
    }

    #[test]
    fn missing_block_count_is_rejected() {
        let input = black_box("bb 0x10\n");
        let err = parse_dump(input).unwrap_err();
        assert_eq!(err.to_string(), "bb is missing a count");
    }

    #[test]
    fn malformed_block_count_is_rejected() {
        let input = black_box("bb 0x10 nope\n");
        let err = parse_dump(input).unwrap_err();
        assert_eq!(err.to_string(), "bb count is not an integer");
    }

    #[test]
    fn malformed_pc_is_rejected() {
        let input = black_box("bb 0xZZ 1\n");
        let err = parse_dump(input).unwrap_err();
        assert_eq!(err.to_string(), "bad pc 0xZZ");
    }

    #[test]
    fn unknown_record_is_rejected() {
        let input = black_box("foo\n");
        let err = parse_dump(input).unwrap_err();
        assert_eq!(err.to_string(), "unknown profile record foo");
    }

    #[test]
    fn fixed_performance_workload_parses_repeated_records() {
        let input = black_box("total 7\nbb 0x10 3\n");
        let mut sum = 0u64;
        for _ in 0..1000 {
            let dump = black_box(parse_dump(input).unwrap());
            sum += dump.total + dump.blocks[0].1;
        }
        black_box(sum);
        assert_eq!(sum, 1000 * (7 + 3));
    }
}
