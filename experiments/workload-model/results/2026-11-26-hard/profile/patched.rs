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
mod parse_dump_workload_tests {
    use super::parse_dump;
    use std::hint::black_box;

    #[test]
    fn parses_small_records_with_black_box() {
        let text = black_box("total 1000\nbb 0x1000 700\nbb 0x2000 200\n");
        let dump = parse_dump(text).unwrap();
        black_box(&dump);
        assert_eq!(dump.total, 1000);
        assert_eq!(dump.blocks, vec![(0x1000, 700), (0x2000, 200)]);
        assert_eq!(dump.error, None);
    }

    #[test]
    fn parses_empty_input() {
        let dump = parse_dump(black_box("")).unwrap();
        black_box(&dump);
        assert_eq!(dump.total, 0);
        assert!(dump.blocks.is_empty());
        assert_eq!(dump.error, None);
    }

    #[test]
    fn parses_large_values() {
        let text = black_box("total 18446744073709551615\nbb 0xffffffffffffffff 18446744073709551615\n");
        let dump = parse_dump(text).unwrap();
        black_box(&dump);
        assert_eq!(dump.total, u64::MAX);
        assert_eq!(dump.blocks, vec![(u64::MAX, u64::MAX)]);
        assert_eq!(dump.error, None);
    }

    #[test]
    fn parses_error_record_with_black_box() {
        let text = black_box("total 10\nerror second_fence\n");
        let dump = parse_dump(text).unwrap();
        black_box(&dump);
        assert_eq!(dump.error.as_deref(), Some("second_fence"));
    }

    #[test]
    fn rejects_unknown_record() {
        let result = parse_dump(black_box("wat 1\n"));
        black_box(&result);
        assert!(result.is_err());
    }

    #[test]
    fn rejects_total_without_count() {
        let result = parse_dump(black_box("total\n"));
        black_box(&result);
        assert!(result.is_err());
    }

    #[test]
    fn rejects_bb_without_count() {
        let result = parse_dump(black_box("bb 0x1000\n"));
        black_box(&result);
        assert!(result.is_err());
    }

    #[test]
    fn rejects_bad_pc() {
        let result = parse_dump(black_box("bb 0xZZ 1\n"));
        black_box(&result);
        assert!(result.is_err());
    }

    #[test]
    fn rejects_bad_total() {
        let result = parse_dump(black_box("total not_a_number\n"));
        black_box(&result);
        assert!(result.is_err());
    }

    #[test]
    fn fixed_workload_parses_records_repeatedly() {
        const ITERATIONS: usize = 100;
        let text = black_box("total 1000\nbb 0x1000 700\nbb 0x2000 200\n");
        let mut acc = 0u64;
        for _ in 0..ITERATIONS {
            let dump = parse_dump(text).unwrap();
            black_box(&dump);
            acc = acc.wrapping_add(dump.total);
            acc = acc.wrapping_add(dump.blocks.len() as u64);
        }
        black_box(acc);
        assert_eq!(acc, ITERATIONS as u64 * (1000 + 2));
    }
}
