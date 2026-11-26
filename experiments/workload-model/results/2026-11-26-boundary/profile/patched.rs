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
    use super::*;
    use std::hint::black_box;

    #[test]
    fn empty_input_returns_defaults() {
        let text = black_box("");
        let dump = parse_dump(text).unwrap();
        assert_eq!(black_box(dump.total), 0);
        assert_eq!(black_box(dump.blocks), Vec::<(u64, u64)>::new());
        assert_eq!(black_box(dump.error), None);
    }

    #[test]
    fn zero_total_and_zero_block_are_preserved() {
        let text = black_box("total 0\nbb 0x0 0\n");
        let dump = parse_dump(text).unwrap();
        assert_eq!(black_box(dump.total), 0);
        assert_eq!(black_box(dump.blocks), vec![(0, 0)]);
        assert_eq!(black_box(dump.error), None);
    }

    #[test]
    fn ordinary_records_keep_order() {
        let text = black_box("total 42\nbb 0x1a2b 7\nbb 0x100 9\n");
        let dump = parse_dump(text).unwrap();
        assert_eq!(black_box(dump.total), 42);
        assert_eq!(black_box(dump.blocks), vec![(0x1a2b, 7), (0x100, 9)]);
        assert_eq!(black_box(dump.error), None);
    }

    #[test]
    fn maximum_total_and_count_parse() {
        let text = black_box("total 18446744073709551615\nbb 0xffffffffffffffff 18446744073709551615\n");
        let dump = parse_dump(text).unwrap();
        assert_eq!(black_box(dump.total), u64::MAX);
        assert_eq!(black_box(dump.blocks), vec![(u64::MAX, u64::MAX)]);
        assert_eq!(black_box(dump.error), None);
    }

    #[test]
    fn overflow_total_text_is_rejected() {
        let text = black_box("total 18446744073709551616\n");
        assert!(parse_dump(text).is_err());
    }

    #[test]
    fn overflow_pc_text_is_rejected() {
        let text = black_box("bb 0x10000000000000000 1\n");
        assert!(parse_dump(text).is_err());
    }

    #[test]
    fn missing_total_defaults_to_zero() {
        let text = black_box("bb 0x10 2\n");
        let dump = parse_dump(text).unwrap();
        assert_eq!(black_box(dump.total), 0);
        assert_eq!(black_box(dump.blocks), vec![(0x10, 2)]);
    }

    #[test]
    fn missing_bb_count_is_rejected() {
        let text = black_box("bb 0x10\n");
        assert!(parse_dump(text).is_err());
    }

    #[test]
    fn malformed_total_is_rejected() {
        let text = black_box("total nope\n");
        assert!(parse_dump(text).is_err());
    }

    #[test]
    fn malformed_pc_is_rejected() {
        let text = black_box("bb 0xzz 1\n");
        assert!(parse_dump(text).is_err());
    }

    #[test]
    fn unknown_record_is_rejected() {
        let text = black_box("foo 1\n");
        assert!(parse_dump(text).is_err());
    }

    #[test]
    fn error_record_joins_remaining_words() {
        let text = black_box("error a b c\n");
        let dump = parse_dump(text).unwrap();
        assert_eq!(black_box(dump.error.as_deref()), Some("a b c"));
    }

    #[test]
    fn blank_lines_and_comments_are_ignored() {
        let text = black_box("# comment\n\ntotal 3\n");
        let dump = parse_dump(text).unwrap();
        assert_eq!(black_box(dump.total), 3);
        assert_eq!(black_box(dump.blocks), Vec::<(u64, u64)>::new());
    }

    #[test]
    fn fixed_performance_workload() {
        let text = black_box("total 1000\nbb 0x1000 700\nbb 0x2000 200\n");
        let mut total = 0u64;
        for _ in 0..100 {
            let dump = parse_dump(text).unwrap();
            total = total.saturating_add(black_box(dump.total));
        }
        assert_eq!(black_box(total), 100_000);
    }
}
