# Workload model checks

This check uses the pinned Inkling 2 Mini Q2 model through `noctum workload`.
It uses the production server, context size, reasoning limit, and patch checks.
It keeps the source and logs for each request.

The three fixtures have different input types and expected results:

| Fixture | Function | Existing checks |
| --- | --- | --- |
| Hex | `hex_encode` | Empty input, mixed bytes, repeated bytes |
| Rotation | `is_rotation` | Empty input, unequal lengths, valid and invalid rotations |
| Pairs | `equal_pairs` | Empty input, repeated values, fixed input patterns |

Build the CLI and helper. Select a data directory with the pinned model files.
Select a new output directory outside the source repository.

```bash
cargo build --release --locked --bin noctum
sh scripts/build-host.sh release
python3 experiments/workload-model/run.py \
  --binary target/release/noctum \
  --data-dir /path/to/data --output /path/to/new-results --phase draft
python3 experiments/workload-model/check.py /path/to/new-results
```

The draft phase checks source preservation, patch application, and native tests.
Review each saved patch and its expected results before measurement.
The fault check replaces each selected function with a constant result.
It runs only the added tests and records which assertions detect the fault.
It then restores the source. This check does not establish complete coverage.

After all model requests stop, prepare the worker and measure the workloads:

```bash
target/release/noctum --config /path/to/new-results/config.toml runtime prepare
python3 experiments/workload-model/run.py \
  --binary target/release/noctum \
  --data-dir /path/to/data --output /path/to/new-results --phase measure
```

Each measurement checks two guest runs. `report.json` records the instruction
counts and mapped execution for the selected function. Check the added test names
against the saved coverage records. Existing tests also run in this phase.

The model samples use temperature `0.2`. Later requests can produce different
patches. These fixtures do not establish general model quality or native speed.

## Harder checks

The hard suite uses functions copied from Noctum. The fixture source records are
in `fixtures/sources.json`. The function bodies are kept. The profile fixture uses
the `anyhow` dependency and omits serialization derives that the parser does not need.

| Fixture | Function | Additional checks |
| --- | --- | --- |
| UTF-8 | `tail_str` | Byte limits, character boundaries, four byte Unicode text |
| Binary output | `comparable_stdout` | Malformed timers, CRLF, missing final newline |
| Profile records | `parse_dump` | Missing totals, zero counts, unknown records |

```bash
python3 experiments/workload-model/run.py \
  --binary target/release/noctum --suite hard --max-tests 64 \
  --data-dir /path/to/data --output /path/to/new-hard-results --phase draft
python3 experiments/workload-model/hard_check.py /path/to/new-hard-results
python3 experiments/workload-model/run.py \
  --binary target/release/noctum --suite hard --max-tests 64 \
  --data-dir /path/to/data --output /path/to/new-hard-results --phase measure
```

Review the saved drafts before measurement. The worker must be ready.
The higher scan limit permits measurement of all selected tests up to that limit.

The fault checks use eight changes that keep the existing examples valid.
Separate reference checks detect each fault. Inkling does not receive these checks
or the fault definitions. The report shows which faults the added tests detect.
Reference checks are removed before guest measurement.

## Measured results: 2026-11-26

The pinned Q2 model produced three valid drafts after one patch construction fix.
The generated test code was not edited before these checks.

| Function | Added tests | Fixed workload guest instructions |
| --- | ---: | ---: |
| `hex_encode` | 4 | 38,411,291 |
| `is_rotation` | 7 | 16,058,232 |
| `equal_pairs` | 5 | 336,169 |

All 16 added tests passed natively. Each draft had tests that detected the injected
wrong result. Twelve added tests detected that result. The other four check empty
inputs or negative cases where the injected result is correct.

The default scan measured three eligible tests per crate: six added tests and
three existing tests. Each selected test passed two guest runs with equal counts.
All three generated fixed workloads mapped execution to their selected function.
`analyze` reported `Ready` for each function. Measurement kept the fixture source,
index, HEAD, and branch references unchanged.

The first request asked the model for a unified diff. That sample failed because
one source line did not match. Noctum now asks for new test code and constructs the
patch. A rotation request was stopped during this change. The three completed
samples with the new request all passed.

Hex and rotation spend most guest instructions in callees. Their exclusive
function counts are below the default hot-function threshold. Use sweep selection
to include these functions in optimization requests. `Ready` describes measurement
checks; it does not bypass candidate selection.

The [saved report](results/2026-11-26/report.json) contains model hashes, run settings,
coverage records, and limits. The result directory also contains generated patches,
review notes, native test output, fault check output, and guest measurement logs.

## Harder results: 2026-11-26

All three drafts applied and passed native tests. The generated test code was not
edited. All 27 tests, including 22 added tests, passed two guest runs with equal
counts. Each generated fixed workload mapped execution to its selected function.
Source, index, HEAD, and branch references were kept.

| Function | Added tests | Faults detected | Fixed workload instructions |
| --- | ---: | ---: | ---: |
| `tail_str` | 5 | 2 of 3 | 42,487 |
| `comparable_stdout` | 7 | 2 of 2 | 4,858,798 |
| `parse_dump` | 10 | 2 of 3 | 215,531 |

All eight faults passed the existing examples. The separate reference checks
detected all eight. The generated tests detected six and missed two:

- A fault that returns an empty string for text with a four byte character.
  The generated UTF-8 test uses a suffix that contains only ASCII characters.
- A fault that drops profile blocks with a zero count. The generated parser tests
  check missing totals and large values, but do not check a valid zero-count block.

The existing UTF-8 and parser tests used at most 865 and 4,524 instructions in this
run. Both were below the 10,000-instruction CPU floor. Their new fixed workloads
were above that floor. The existing output comparison tests already had a workload
above the floor. The generated tests added malformed timer and line-ending cases.
The output comparison function needs sweep selection because its exclusive share
is below one percent of the fixed workload total.

The real worker memory acceptance test also passed. It used fixed model responses,
not Inkling responses. Two accepted changes reduced allocation requests from 256
to 192 to 128, and requested bytes from 65,536 to 49,152 to 32,768. The test checked
saved coverage records and source preservation. These counters do not measure peak
heap size or native elapsed time.

The [harder report](results/2026-11-26-hard/report.json) records the complete fault
matrix, generated tests, guest counts, source hashes, build hashes, and limits.
Logs include the missed faults. This run shows useful added coverage, with gaps
that still need explicit case selection and review.

## Boundary case follow-up: 2026-11-26

Workload requests now include a checklist from the selected function's syntax.
UTF-8 byte handling gets two, three, and four byte character cases with exact
expected text. Numeric record parsing gets valid zero-valued records and full
record assertions. The same checklist is saved in the review notes. It gives
guidance and does not prove complete coverage.

The UTF-8 and parser fixtures and fault definitions were kept unchanged.
Fresh drafts detected both previously missed faults. All six selected faults
passed the original examples and failed the separate reference checks.

| Function | Added tests | Faults detected | Fixed workload instructions |
| --- | ---: | ---: | ---: |
| `tail_str` | 8 | 3 of 3 | 37,150 |
| `parse_dump` | 14 | 3 of 3 | 229,002 |

The 22 added tests and three original tests passed natively. All 25 passed two
guest runs with equal counts. Both fixed workloads mapped execution to their
selected functions. Source, index, HEAD, and branch references were kept.

One earlier parser draft failed two native tests. Its overflow input construction
unwrapped checked addition at `u64::MAX`, before the parser could receive input.
The guidance now requires otherwise valid overflow text from a literal or a wider
integer type. A fresh parser draft passed. The failed draft is retained, and the
successful generated code was not edited.

The full parser guest batch also exposed a VM network resource failure. It failed
twice during repeated worker restarts. The helper now reuses one `VmnetNetwork`
for its process. The complete 16-test parser batch then passed. A separate helper
check passed 40 worker starts with networking, changed source reads, repeated
stops, and shutdown during an active command.

Permanent production tests cover whole Unicode characters at byte limits and
preservation of zero-valued blocks. Each passed on the original function and
failed with its known fault. The standard suite passed 136 tests. Formatting,
Clippy, and the release Swift build passed.

The [follow-up report](results/2026-11-26-boundary/report.json) contains successful
drafts, the failed parser attempt, both network failures, regression proof logs,
and the helper restart result. Request source snapshots record both guidance
versions. The numeric overflow correction did not change the UTF-8 checklist.
