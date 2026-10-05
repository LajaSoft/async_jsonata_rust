# Comparative suite benchmark

Run from the repository root:

```bash
./benchmarks/run.sh
```

All toolchains run inside Docker Compose. This builds and tests the Rust crate,
checks the Rust worker formatting, builds it with `--release`, runs benchmark
self-tests and measures every JSON fixture in the official suite. No additional
Rust dependency is needed. JavaScript uses Node 26 and JSONata 2.2.2, locked with
npm integrity hashes.

Outputs:

- `results/report.html`: standalone searchable and sortable report.
- `results/results.json`: all raw batch timings, outcomes, per-test means and
  aggregate statistics, with CPU/runtime metadata.
- `results/progress.json`: progress during the run.
- `results/rust-version.txt`: compiler version.

The timed operation is **parse + evaluate**, not evaluation of a cached AST.
Input conversion, evaluator construction, JSON serialization, process startup
and IPC are outside Rust timing. JS prepares input/bindings before timing and
awaits the official async implementation. Rust calls the public synchronous
facade over the async evaluator. No custom function is registered.

Each case has a warmup of 5 iterations and a single-iteration calibration.
The slower engine determines a common iteration count, targeting 10 ms per
batch, clamped to 3–10,000 iterations. Both engines use 5 measured batches.
Long cases may exceed the target. Per-test time is the arithmetic mean of batch
microseconds per iteration. Engines run sequentially; their order alternates by
case. The result is a local measurement, not a claim about every deployment.

For comparable cases:

```text
ratio    = mean_js / mean_rust
(delta)  = mean_js - mean_rust                 [microseconds]
percent  = (mean_js - mean_rust) / mean_js * 100
```

The report shows the arithmetic mean and median across each of these per-test
metrics. Each case has equal weight, independent of its iteration count.
Positive difference/percentage and a ratio above 1 favor Rust.

Correctness is checked against fixture values, undefined results or expected
error codes and messages when supplied. Arrays are compared as multisets only when the fixture requests
`unordered`. Numbers are compared exactly; last-bit floating-point differences
are visible and excluded from aggregates. Failures stay in the report.
Two lone-surrogate fixtures cannot be sent through serde_json; they are still
measured with JS and shown as unsupported for Rust. The fixture-specific
`depth` and `timelimit` controls are not applied. Worker requests have a process
timeout (at least 20 seconds, adjusted for slow batches); a worker is restarted
after a timeout or crash. The benchmark never substitutes JS for Rust.

Verification covers:

- Odd/even median and arithmetic mean.
- Expected errors, undefined vs null and ordered/unordered arrays, including
  duplicate elements.
- HTML escaping and aggregate statistics from known sample data.
- All Rust library, integration, official-suite and documentation tests.
- Full benchmark traversal and report coverage, with each fixture represented.

## Performance diagnosis

The Rust worker also accepts `mode`: `parse`, `eval-sync`, `eval-async`,
`full-sync` (default), or `full-async`. Evaluation-only modes prepare the AST
outside timing. Async modes use `futures::executor::block_on` on the current
thread; Tokio is not involved. Full modes include the same parse + evaluation
work as the comparative report.

```bash
# Run before editing the evaluator, then again with the optimized release build:
docker compose run --rm benchmark-js node benchmarks/diagnose.cjs before
docker compose run --rm benchmark-js node benchmarks/diagnose.cjs after

# Preserve the original full-suite report and measure the optimized version:
docker compose run --rm -e BENCHMARK_OUTPUT=benchmarks/results/optimized benchmark-js
```

`results/diagnostics-before.json`, `diagnostics-executor.json` and
`diagnostics-after.json` record the original facade, ready-first facade only,
and ready-first facade plus allocation-free operator precedence respectively.
The diagnostic sample is 18 representative cases, with 7 batches, 20 warmups
and a 20 ms batch target. The full suite remains the performance coverage check.

The original sync facade spawned and joined an OS thread for every evaluation.
The optimized facade polls once on the caller, returning immediately if ready.
Only a suspended future moves to a worker. A stable forwarding waker preserves
notifications across that handoff; the same future continues without repeating
side effects. Ready recursion retains on-demand stack growth. User panics are
propagated instead of being mislabeled as JSONata recursion errors. The async
entry points retain their existing cooperative behavior. No dependencies were
added. Operator precedence is now a fixed match rather than a newly allocated
HashMap of strings for each parser.

Generate the combined before/after HTML and machine-readable summary:

```bash
docker compose run --rm benchmark-js node benchmarks/compare.cjs
```

Outputs: `results/optimization.html` and `results/optimization-summary.json`.
The comparison uses the same case IDs in both full-suite runs and includes
only pairs that passed expectations in both. It shows per-case original and
optimized Rust times, JS times, and arithmetic mean/median of speedup ratios.

## Closure and next-step diagnosis

```bash
docker compose run --rm --workdir /workspace/src/jsonata-rust dev \
  cargo build --release --example benchmark_suite --example profile_chain
docker compose run --rm benchmark-js node benchmarks/chain.cjs before
# Apply the closure optimization and rebuild, then:
docker compose run --rm benchmark-js node benchmarks/chain.cjs after
docker compose run --rm --workdir /workspace/src/jsonata-rust dev \
  cargo run --quiet --release --example profile_chain
# Save profiler stdout as results/chain-allocations-before.json / after.json.
docker compose run --rm -e BENCHMARK_OUTPUT=benchmarks/results/closures benchmark-js
docker compose run --rm benchmark-js node benchmarks/chain-report.cjs
```

`chain-analysis.html` separates parsing, composition construction, invocation of
an already-built composition, evaluation with a prepared AST, and a 1000-step
reduce. `chain.cjs` uses 7 batches; allocation counts come from a separate
`profile_chain` executable and never instrument production timing. The worker's
`call` mode prepares the function outside the timer and invokes it with `args`.

Runtime function errors expose `position` and `token` separately from `message`,
including errors propagated through lambdas. Both the suite and benchmark now
check fixture error messages when supplied. Metadata normalization in JS is
performed only for the untimed correctness result. Custom callable errors can
use `JsonError::new(...).with_location(...)`; `JsonError` has optional public
`position`/`token` fields, so direct struct literals must initialize those fields.
No additional dependencies are required.
