# Project direction

Noctum searches Rust functions for useful CPU and memory reductions. It uses static findings to select experiments and measured workloads to decide whether to keep changes. Each run preserves the user's source and records the evidence needed to review accepted changes.

The search resumes across nights. Function coverage records show where selected workloads need more work. A local model can create a test patch for review. The user checks its inputs and expected results before measurement and optimization. Future work can add typed analysis, generated comparison tests, peak heap measurements, and changes across related functions.
