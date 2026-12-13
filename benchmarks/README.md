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

Each fixture has separate **parse** and **eval** rows for both engines.
Parse measures expression preparation, including compiled regexes and constant
date masks. Eval repeatedly evaluates a prepared expression; its preparation
is outside the timer. Expected parse errors are included in parse statistics;
eval is unavailable when parsing fails. Runtime errors are checked in eval.
Input conversion, evaluator construction, JSON serialization, process startup
and IPC are outside Rust timing. JS prepares input/bindings before timing and
awaits the official async implementation. Rust calls the public synchronous
facade over the async evaluator. No custom function is registered.

Each engine and stage is calibrated independently, targeting 10 ms per batch,
clamped to 3–100,000 iterations. Calibration is repeated when its measured batch
is shorter than 80% of the target. The expression used for the final measurement
receives 5 warmup iterations before its 5 measured batches. Raw iteration counts
and batch durations are recorded separately for each engine.
Long cases may exceed the target. Per-test time is the arithmetic mean of batch
microseconds per iteration. Engines run sequentially; their order alternates by
case. The result is a local measurement, not a claim about every deployment.

For comparable cases:

```text
ratio    = mean_js / mean_rust
(delta)  = mean_js - mean_rust                 [microseconds]
percent  = (mean_js - mean_rust) / mean_js * 100
```

The English report shows separate parse/eval arithmetic means and medians across these per-test
metrics. Each case has equal weight, independent of its iteration count.
Positive difference/percentage and a ratio above 1 favor Rust. Stage filtering,
case search, sortable columns, and raw samples are available in the HTML.

Correctness is checked against fixture values, undefined results or expected
error codes and messages when supplied. Arrays are compared as multisets only when the fixture requests
`unordered`. Numbers are compared exactly; last-bit floating-point differences
are visible and excluded from aggregates. Failures stay in the report.
Two lone-surrogate fixtures cannot be sent through serde_json; they are still
measured with JS and shown as unsupported for Rust. The fixture-specific
`depth` and `timelimit` controls are not applied. Worker requests have a process
timeout (at least 20 seconds, adjusted for slow batches); a worker is restarted
after a timeout or crash. The benchmark never substitutes JS for Rust.
A `noop` control records timer/loop overhead for both workers. It does not parse
or evaluate inside the timer, and its time is never subtracted from results.
JavaScript parse timing uses a synchronous loop; eval awaits the engine directly.
Outcome wrappers and error serialization are outside measured loops.

Verification covers:

- Odd/even median and arithmetic mean.
- Expected errors, undefined vs null and ordered/unordered arrays, including
  duplicate elements.
- HTML escaping and aggregate statistics from known sample data.
- All Rust library, integration, official-suite and documentation tests.
- Full benchmark traversal and report coverage, with each fixture represented.

## Investigating a selected case

One current Rust/JS suite report is kept in `results/report.html`, with raw
samples in `results/results.json`. Every run overwrites it. There are no
historical reports or comparisons against previous Rust implementations.

After rebuilding the release worker, inspect an exact fixture ID:

```bash
docker compose run --rm benchmark-js node benchmarks/diagnose.cjs \
  'comparison-operators/deep-equals.json#17'
```

This overwrites `results/diagnostics.json`: seven batches per stage, 20 warmups,
a 20 ms target, and correctness checks. It separates Rust parsing, evaluation
with a prepared AST (sync/async), and full Rust/JS execution. For expressions
with one spaced equality operator, it also measures each operand and equality
of prepared values separately. The equality stage includes binding preparation
inside evaluation; it is not an isolated comparator microbenchmark. JS resolves
operand reference values outside timing, only in this diagnostic tool.

The synchronous facade polls on the caller and moves only suspended futures to
a worker. Async evaluation uses `futures::executor::block_on`; Tokio is not used.
Input conversion, IPC and serialization remain outside timing.

Function errors expose `position` and `token` separately from `message`, including
errors propagated through lambdas. Both the suite and benchmark check fixture
error messages when supplied. `JsonError::new(...).with_location(...)` constructs
custom errors; direct struct literals must initialize the optional location
fields. No additional Rust dependencies are required.

## Executable AST

Each `Expression` owns an executable AST. Regex literal nodes contain a prepared
`JsonFunction`, lambda nodes contain parsed signatures, and `$eval('literal')`
calls contain a prepared nested program. These products live with the node and
are shared by expression/closure clones through `Arc`; no compilation cache is
looked up during evaluation. Dynamic `$eval($source)` parses its current source
at runtime. Applied calls use their actual prepended source argument.

`Expression::ast()` and `into_ast()` retain the original JSON projection for
inspection. Regex source/flags are retained as diagnostic and custom-engine
metadata. Custom `RegexEngine` factories still run per literal evaluation and
can override patterns unsupported by the native engine. Native compilation
errors remain deferred until the affected node is evaluated.

Matcher input/offset, bindings, focus, results and execution budgets are created
for each call. Full benchmark timing includes parsing and preparing the outer
AST on every iteration; evaluation-only diagnosis reuses its prepared program.
Generated date regexes, integer/date picture analysis and dynamically supplied
matcher descriptions remain runtime work and are separate optimization targets.
No additional dependency or public API change is required.

## Numeric predicates

Build the release worker in the dev container and run the focused comparison:

```bash
docker compose run --rm --no-deps --workdir /workspace/src/jsonata-rust dev cargo build --release --locked --example benchmark_suite
docker compose run --rm --no-deps benchmark-js node benchmarks/predicates.cjs
```

Pass the path to a previous release worker as the first script argument to
include a Rust baseline. The path must be accessible in the container.
The script checks results on 100,000 numbers, rotates engine order, and
reports the median and raw microseconds for five prepared evaluations after
two warmups. The last case uses a dynamic threshold as an interpreter control.
These timings are separate from the official suite.

Simple numeric filters and single-parameter lambda bodies share a prepared
instruction sequence across expression clones. Each call uses a local operand
stack. The general evaluator handles expressions with external bindings or
calls, operands of other types, and non-finite intermediate results.

## Function signatures

Build the release worker as above. To compare the current worker with JS on
all official `function-signatures` cases, run:

```bash
docker compose run --rm --no-deps -T benchmark-js node benchmarks/signatures.cjs
```

Pass up to two additional executable paths inside the container to include a
baseline and a build with type masks alone. Use `-e REVERSE_ORDER=1` before
`benchmark-js` to reverse the initial worker order. The script rotates the
starting engine, checks fixture expectations and compares Rust outcomes with
each other, including error messages and locations. The summary uses the
same calibrated batches and JS/Rust ratios as the full suite. Two expected
parse errors have no evaluation timing.

The last four rows are separate controls for typed and untyped callbacks,
a typed virtual range, and a built-in call. They do not enter the summary.
