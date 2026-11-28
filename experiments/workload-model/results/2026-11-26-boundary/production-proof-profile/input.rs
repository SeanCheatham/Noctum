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

#[test]
fn parser_keeps_zero_valued_blocks_in_order() {
        let dump = parse_dump("total 7\nbb 0x0 0\nbb 0x1 7\nbb 0x2 0\nbb 0 0\n").unwrap();
        assert_eq!(dump.total, 7);
        assert_eq!(dump.blocks, vec![(0, 0), (1, 7), (2, 0), (0, 0)]);
        assert_eq!(dump.error, None);
        let zero = parse_dump("total 0\nbb 0x0 0\n").unwrap();
        assert_eq!(zero.total, 0);
        assert_eq!(zero.blocks, vec![(0, 0)]);
    }
