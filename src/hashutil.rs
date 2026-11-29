//! SHA-256 helpers. Checksums are compared as lowercase hex.

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::Path;

pub fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex(hasher.finalize())
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(hasher.finalize()))
}

fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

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

pub fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}

/// Keep the first failure and the end of the command output.
pub fn repair_output(output: &str) -> String {
    let lines: Vec<_> = output.lines().collect();
    let tail = lines.len().saturating_sub(80);
    let failure = lines.iter().position(|line| {
        let line = line.trim_start();
        line.starts_with("error:") || line.starts_with("error[") || line.contains(" panicked at ")
    });
    let mut excerpt = String::new();
    if let Some(first) = failure.filter(|line| *line < tail) {
        let detail = lines[first..tail.min(first + 30)].join("\n");
        excerpt.push_str(&detail[..detail.floor_char_boundary(4000.min(detail.len()))]);
        excerpt.push_str("\n...\n");
    }
    excerpt.push_str(&tail_str(&lines[tail..].join("\n"), 4000));
    excerpt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repair_keeps_an_early_error_and_the_final_result() {
        let output = format!(
            "warning\nerror[E0425]: missing function\n  --> src/lib.rs:5\n{}final failure",
            "warning\n".repeat(160)
        );
        let excerpt = repair_output(&output);
        assert!(excerpt.contains("error[E0425]"));
        assert!(excerpt.contains("src/lib.rs:5"));
        assert!(excerpt.ends_with("final failure"));
        assert!(excerpt.len() < output.len());
    }

    #[test]
    fn hashes_known_vector() {
        assert_eq!(
            sha256_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn tail_keeps_the_end() {
        assert_eq!(tail_str("abcdef", 3), "def");
        assert_eq!(tail_str("héllo", 3), "llo");
        assert_eq!(tail_str("aé", 1), "é");
    }

    #[test]
    fn tail_keeps_whole_unicode_characters_at_byte_limits() {
        for (text, limit, expected) in [
            ("aéz", 2, "éz"),
            ("a界z", 2, "界z"),
            ("a界z", 3, "界z"),
            ("a🦀z", 2, "🦀z"),
            ("a🦀z", 3, "🦀z"),
            ("a🦀z", 4, "🦀z"),
            ("a🦀z", 5, "🦀z"),
            ("a🦀z", 1, "z"),
            ("a🦀z", 0, ""),
            ("a🦀z", 6, "a🦀z"),
            ("a🦀z", usize::MAX, "a🦀z"),
        ] {
            assert_eq!(
                tail_str(text, limit),
                expected,
                "text={text:?}, limit={limit}"
            );
        }
    }

    #[test]
    fn last_lines_keeps_the_tail() {
        assert_eq!(last_lines("a\nb\nc", 2), "b\nc");
    }
}
