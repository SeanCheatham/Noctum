#!/usr/bin/env python3
"""Check real workload suggestions with the pinned local model."""

import argparse
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
import time
import tomllib

ROOT = Path(__file__).resolve().parents[2]
CASES = {
    "hex": ("experiments/inkling/fixtures/hex.rs", "hex_encode"),
    "rotation": ("experiments/inkling/fixtures/rotation.rs", "is_rotation"),
    "pairs": ("qemu/fixtures/observed/src/lib.rs", "equal_pairs"),
    "utf8": ("experiments/workload-model/fixtures/utf8.rs", "tail_str"),
    "stdout": ("experiments/workload-model/fixtures/stdout.rs", "comparable_stdout"),
    "profile": ("experiments/workload-model/fixtures/profile.rs", "parse_dump"),
}
SUITES = {"basic": ["hex", "rotation", "pairs"], "hard": ["utf8", "stdout", "profile"]}


def command(args, cwd, output, name, timeout=1800):
    print(f"{output.name}: {name}", flush=True)
    start = time.monotonic()
    with (output / f"{name}.stdout").open("wb") as stdout:
        with (output / f"{name}.stderr").open("wb") as stderr:
            result = subprocess.run(args, cwd=cwd, stdout=stdout, stderr=stderr, timeout=timeout)
    return {"exit_code": result.returncode, "seconds": round(time.monotonic() - start, 2)}


def source_state(repo):
    return {
        "source_sha256": hashlib.sha256((repo / "src/lib.rs").read_bytes()).hexdigest(),
        "index_sha256": hashlib.sha256((repo / ".git/index").read_bytes()).hexdigest(),
        "head": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo).decode().strip(),
        "branches": subprocess.check_output(["git", "for-each-ref", "refs/heads"], cwd=repo).decode(),
        "status": subprocess.check_output(["git", "status", "--porcelain"], cwd=repo).decode(),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/noctum")
    parser.add_argument("--data-dir", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--phase", choices=["draft", "measure"], required=True)
    parser.add_argument("--case", choices=list(CASES), action="append")
    parser.add_argument("--suite", choices=list(SUITES), default="basic")
    parser.add_argument("--max-tests", type=int, default=3)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    binary = str(args.binary.resolve())
    config = output / "config.toml"
    config.write_text(f"data_dir = {json.dumps(str(args.data_dir.resolve()))}\n[guest]\nmemory_mb = 512\n[gate]\nmax_tests = {args.max_tests}\nmax_scan = {max(20, args.max_tests)}\n")
    report_path = output / "report.json"
    report = json.loads(report_path.read_text()) if report_path.exists() else {
        "started_at": datetime.now(timezone.utc).isoformat(),
        "model": tomllib.loads((ROOT / "model.lock.toml").read_text())["models"]["q2"],
        "model_lock_sha256": hashlib.sha256((ROOT / "model.lock.toml").read_bytes()).hexdigest(),
        "workload_source_sha256": hashlib.sha256((ROOT / "src/workload.rs").read_bytes()).hexdigest(),
        "binary_sha256": hashlib.sha256(Path(binary).read_bytes()).hexdigest(),
        "cases": {},
    }
    prefix = [binary, "--config", str(config)]
    selection = args.case or SUITES[args.suite]
    for name in selection:
        source_path, function = CASES[name]
        directory = output / name
        directory.mkdir(exist_ok=True)
        repo = directory / "repo"
        case = report["cases"].setdefault(name, {"function": function})
        if args.phase == "draft":
            repo.mkdir(exist_ok=False)
            (repo / "src").mkdir()
            (repo / "src/lib.rs").write_text((ROOT / source_path).read_text())
            (repo / "Cargo.toml").write_text(f'[package]\nname = "workload-{name}"\nversion = "0.1.0"\nedition = "2021"\n')
            if name == "profile":
                with (repo / "Cargo.toml").open("a") as manifest:
                    manifest.write('\n[dependencies]\nanyhow = "1"\n')
            (repo / "noctum.toml").write_text(f'package = "workload-{name}"\n')
            (repo / ".gitignore").write_text("/target/\n")
            subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
            subprocess.run(["git", "add", "."], cwd=repo, check=True)
            subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "-qm", "Add fixture"], cwd=repo, check=True)
            before = (repo / "src/lib.rs").read_bytes()
            case["source_sha256"] = hashlib.sha256(before).hexdigest()
            case["draft_binary_sha256"] = hashlib.sha256(Path(binary).read_bytes()).hexdigest()
            case["draft"] = command(prefix + [
                "workload", "--repo", str(repo), "--file", "src/lib.rs", "--function", function,
                "--output", str(directory / "draft"), "--instructions",
                "Use the existing tests as the source for expected results. Add useful boundary cases and a fixed performance workload. Keep generated inputs deterministic.",
            ], ROOT, directory, "draft")
            case["source_preserved"] = before == (repo / "src/lib.rs").read_bytes()
            if case["draft"]["exit_code"] == 0:
                case["apply"] = command(["git", "apply", "--recount", str(directory / "draft/workload.patch")], repo, directory, "apply")
                if case["apply"]["exit_code"] == 0:
                    case["host_tests"] = command(["cargo", "test", "--offline"], repo, directory, "host-tests")
                    (directory / "patched.rs").write_bytes((repo / "src/lib.rs").read_bytes())
        elif case.get("host_tests", {}).get("exit_code") == 0:
            before = source_state(repo)
            case["measure_binary_sha256"] = hashlib.sha256(Path(binary).read_bytes()).hexdigest()
            case["measure"] = command(prefix + ["measure", "--repo", str(repo)], ROOT, directory, "measure")
            case["measurement_kept_source"] = before == source_state(repo)
            stderr = (directory / "measure.stderr").read_text()
            paths = [line.removeprefix("Results: ") for line in stderr.splitlines() if line.startswith("Results: ")]
            if paths:
                database = Path(paths[-1]).with_name("results.db")
                with sqlite3.connect(database) as db:
                    db.row_factory = sqlite3.Row
                    run = dict(db.execute("SELECT * FROM runs ORDER BY id DESC LIMIT 1").fetchone())
                    case["baselines"] = [dict(row) for row in db.execute("SELECT * FROM test_baselines WHERE run_id = ?", (run["id"],))]
                    coverage = json.loads(run["coverage_json"]) if run.get("coverage_json") else None
                case["results_database"] = str(database)
                if coverage:
                    case["function_coverage"] = [f for f in coverage["functions"] if f["function"] == function]
                    added = set(case.get("generated_tests", []))
                    evidence = [w for f in case["function_coverage"] for w in f["workloads"] if any(w["test"] == name or w["test"].endswith("::" + name) for name in added)]
                    case["generated_stable_workloads"] = [w for w in evidence if w["state"] in ("ready", "insufficient_work")]
                    case["generated_ready_workloads"] = [w for w in evidence if w["state"] == "ready"]
                    case["generated_performance_workloads"] = [w for w in case["generated_ready_workloads"] if any(word in w["test"].rsplit("::", 1)[-1] for word in ("fixed", "performance"))]
                    case["target"] = coverage["target"]
                    case["measurement_profile"] = coverage["measurement_profile"]
                    case["analyze"] = command(prefix + ["analyze", "--repo", str(repo), "--results", str(database), "--json"], ROOT, directory, "analyze")
                    if case["analyze"]["exit_code"] == 0:
                        functions = json.loads((directory / "analyze.stdout").read_text())
                        case["analyzed_coverage"] = next(f["coverage"] for f in functions if f["function"] == function)
        report_path.write_text(json.dumps(report, indent=2) + "\n")
        print(json.dumps({"case": name, "result": case}), flush=True)
    selected = [report["cases"][name] for name in selection]
    if args.phase == "draft":
        passed = all(case.get("source_preserved") and case.get("apply", {}).get("exit_code") == 0 and case.get("host_tests", {}).get("exit_code") == 0 for case in selected)
    else:
        passed = all(case.get("measure", {}).get("exit_code") == 0 and case.get("generated_performance_workloads") and case.get("measurement_kept_source") and case.get("analyzed_coverage") == "ready" for case in selected)
    raise SystemExit(0 if passed else 1)


if __name__ == "__main__":
    main()
