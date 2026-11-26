#!/usr/bin/env python3
"""Check added tests against faults that keep existing examples valid."""

import argparse
import json
from pathlib import Path
import re
import subprocess

FAULTS = {
    "utf8": [
        ("zero_limit", "if text.len() <= max {", "if max == 0 { return text.to_string(); }\n    if text.len() <= max {"),
        ("oversize_limit", "if text.len() <= max {", "if max > text.len() { return String::new(); }\n    if text.len() <= max {"),
        ("four_byte_text", "if text.len() <= max {", "if text.chars().any(|c| c.len_utf8() == 4) { return String::new(); }\n    if text.len() <= max {"),
    ],
    "stdout": [
        ("two_decimal_points", "number.iter().filter(|b| **b == b'.').count() <= 1", "number.iter().filter(|b| **b == b'.').count() <= 2"),
        ("line_endings", "out.extend_from_slice(&line[line.len() - ending..]);", "out.push(b'\\n');"),
    ],
    "profile": [
        ("missing_total", "total: total.unwrap_or(0)", "total: total.unwrap_or(1)"),
        ("zero_block", "blocks.push((pc, count));", "if count > 0 { blocks.push((pc, count)); }"),
        ("unknown_record", 'anyhow::bail!("unknown profile record {other}");', "let _ = other;"),
    ],
}

REFERENCES = {
    "utf8": '''
        assert_eq!(tail_str("abc", 0), "");
        assert_eq!(tail_str("abc", 10), "abc");
        assert_eq!(tail_str("a🦀z", 3), "🦀z");
    ''',
    "stdout": r'''
        let invalid = b"test result: ok; finished in 1.2.3s\r\n";
        assert_eq!(comparable_stdout(invalid), invalid);
        assert_eq!(comparable_stdout(b"test result: ok; finished in 0.2s\r\n"), b"test result: ok; finished in TIME\r\n");
        assert_eq!(comparable_stdout(b"test result: ok; finished in 0.2s"), b"test result: ok; finished in TIME");
    ''',
    "profile": r'''
        assert_eq!(parse_dump("").unwrap().total, 0);
        assert_eq!(parse_dump("bb 0x0 0\n").unwrap().blocks, vec![(0, 0)]);
        assert!(parse_dump("unknown 1\n").is_err());
    ''',
}


def compile_tests(repo, output):
    build = subprocess.run(["cargo", "test", "--offline", "--lib", "--no-run", "--message-format=json"], cwd=repo, text=True, capture_output=True, timeout=180)
    output.write_text(build.stdout + build.stderr)
    build.check_returncode()
    artifacts = [json.loads(line) for line in build.stdout.splitlines() if line.startswith("{")]
    return next(item["executable"] for item in artifacts if item.get("reason") == "compiler-artifact" and item.get("executable") and item["profile"]["test"])


def run_tests(executable, tests, repo, directory, prefix):
    results = []
    for index, test in enumerate(tests):
        run = subprocess.run([executable, "--exact", test, "--nocapture"], cwd=repo, text=True, capture_output=True, timeout=180)
        (directory / f"{prefix}-{index}.txt").write_text(run.stdout + run.stderr)
        results.append({"test": test, "exit_code": run.returncode})
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--case", choices=list(FAULTS), action="append")
    args = parser.parse_args()
    output = args.output.resolve()
    report_path = output / "report.json"
    report = json.loads(report_path.read_text())
    selection = args.case or list(report["cases"])
    for name, case in report["cases"].items():
        if name not in selection:
            continue
        if case.get("host_tests", {}).get("exit_code") != 0:
            continue
        directory = output / name
        repo = directory / "repo"
        source_path = repo / "src/lib.rs"
        source = source_path.read_text()
        executable = compile_tests(repo, directory / "test-build.txt")
        listing = subprocess.check_output([executable, "--list"], cwd=repo).decode()
        original = subprocess.check_output(["git", "show", "HEAD:src/lib.rs"], cwd=repo).decode()
        existing = sorted(set(re.findall(r"#\[test\]\s*fn\s+(\w+)", original)))
        added = [line.removesuffix(": test") for line in listing.splitlines() if line.endswith(": test") and line.removesuffix(": test") not in existing]
        assert added, f"{name}: no added tests"
        case["generated_tests"] = added
        reference = "\n#[cfg(test)] mod held_out { use super::*; #[test] fn contract() {" + REFERENCES[name] + "} }\n"
        checks = []
        try:
            source_path.write_text(source + reference)
            executable = compile_tests(repo, directory / "reference-build.txt")
            baseline = run_tests(executable, ["held_out::contract"], repo, directory, "reference")
            assert baseline[0]["exit_code"] == 0, f"{name}: reference check failed on the original function"
            for fault, old, new in FAULTS[name]:
                assert old in source, f"{name}: fault source is missing"
                source_path.write_text(source.replace(old, new, 1) + reference)
                executable = compile_tests(repo, directory / f"{fault}-build.txt")
                controls = run_tests(executable, existing, repo, directory, f"{fault}-existing")
                tests = run_tests(executable, added, repo, directory, f"{fault}-added")
                reference_result = run_tests(executable, ["held_out::contract"], repo, directory, f"{fault}-reference")
                checks.append({
                    "fault": fault,
                    "existing_tests_passed": all(test["exit_code"] == 0 for test in controls),
                    "added_tests_detected_fault": any(test["exit_code"] != 0 for test in tests),
                    "reference_detected_fault": reference_result[0]["exit_code"] != 0,
                    "existing_tests": controls,
                    "added_tests": tests,
                })
        finally:
            source_path.write_text(source)
        case["fault_checks"] = checks
        case["faults_validated"] = all(check["existing_tests_passed"] and check["reference_detected_fault"] for check in checks)
        case["new_faults_detected"] = sum(check["existing_tests_passed"] and check["added_tests_detected_fault"] for check in checks)
        report_path.write_text(json.dumps(report, indent=2) + "\n")
        print(json.dumps({"case": name, "added_tests": len(added), "new_faults_detected": case["new_faults_detected"], "faults": len(checks)}), flush=True)
    passed = selection and all(report["cases"][name].get("new_faults_detected", 0) > 0 and report["cases"][name].get("faults_validated") for name in selection)
    raise SystemExit(0 if passed else 1)


if __name__ == "__main__":
    main()
