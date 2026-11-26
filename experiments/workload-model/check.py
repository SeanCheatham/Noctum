#!/usr/bin/env python3
"""Check that generated tests can find a wrong function result."""

import argparse
import json
from pathlib import Path
import re
import subprocess


def body_range(source, function):
    start = source.index("{", source.index(f"pub fn {function}("))
    depth = 1
    end = start + 1
    while depth:
        depth += (source[end] == "{") - (source[end] == "}")
        end += 1
    return start, end


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    report_path = output / "report.json"
    report = json.loads(report_path.read_text())
    replacements = {"hex": 'String::new()', "rotation": "false", "pairs": "0"}
    for name, case in report["cases"].items():
        if case.get("host_tests", {}).get("exit_code") != 0:
            continue
        directory = output / name
        repo = directory / "repo"
        source_path = repo / "src/lib.rs"
        source = source_path.read_text()
        listing = subprocess.run(["cargo", "test", "--offline", "--lib", "--", "--list"], cwd=repo, text=True, capture_output=True, timeout=180)
        (directory / "test-list.txt").write_text(listing.stdout + listing.stderr)
        listing.check_returncode()
        original = subprocess.check_output(["git", "show", "HEAD:src/lib.rs"], cwd=repo).decode()
        existing = set(re.findall(r"#\[test\]\s*fn\s+(\w+)", original))
        tests = [line.removesuffix(": test") for line in listing.stdout.splitlines() if line.endswith(": test") and line.removesuffix(": test") not in existing]
        case["generated_tests"] = tests
        assert tests, f"{name}: no added tests"
        start, end = body_range(source, case["function"])
        mutated = source[:start] + "{ " + replacements[name] + " }" + source[end:]
        checks = []
        try:
            source_path.write_text(mutated)
            build = subprocess.run(["cargo", "test", "--offline", "--lib", "--no-run", "--message-format=json"], cwd=repo, text=True, capture_output=True, timeout=180)
            (directory / "mutation-build.txt").write_text(build.stdout + build.stderr)
            build.check_returncode()
            artifacts = [json.loads(line) for line in build.stdout.splitlines() if line.startswith("{")]
            executable = next(item["executable"] for item in artifacts if item.get("reason") == "compiler-artifact" and item.get("executable") and item["profile"]["test"])
            for index, test in enumerate(tests):
                run = subprocess.run([executable, "--exact", test, "--nocapture"], cwd=repo, text=True, capture_output=True, timeout=180)
                (directory / f"mutation-{index}.txt").write_text(run.stdout + run.stderr)
                checks.append({"test": test, "wrong_result_detected": run.returncode != 0})
        finally:
            source_path.write_text(source)
        case["mutation_checks"] = checks
        case["wrong_result_detected"] = any(check["wrong_result_detected"] for check in checks)
        report_path.write_text(json.dumps(report, indent=2) + "\n")
        print(json.dumps({"case": name, "tests": tests, "wrong_result_detected": case["wrong_result_detected"]}), flush=True)
    raise SystemExit(0 if report["cases"] and all(case.get("wrong_result_detected") for case in report["cases"].values()) else 1)


if __name__ == "__main__":
    main()
