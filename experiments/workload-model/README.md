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
