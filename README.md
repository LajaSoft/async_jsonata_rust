# async_jsonata_rs

A pure-Rust, async-first reimplementation of the [JSONata](https://jsonata.org/)
query and transformation language. The engine parses and evaluates JSONata
expressions entirely in Rust — no JavaScript runtime involved — and is published
on crates.io as [`async_jsonata_rust`](https://crates.io/crates/async_jsonata_rust).

## Status

- **Official JSONata test suite: 1651 / 1653 passing.** Two additional URL encoding fixtures are skipped because they contain unpaired UTF-16 surrogates. The two remaining cases
  are test-harness artifacts (a per-case depth/timebox limit the harness doesn't
  enforce, and a last-digit floating-point rounding difference), not engine bugs.
- **Genuinely async.** The evaluator is async end-to-end (`evaluate_async`
  returns a future); user-defined functions can be async and are awaited
  cooperatively — it runs under tokio/async-std or any executor. A synchronous
  `evaluate` facade is also provided.

## What's new in 0.6

Ranges, repeated values and sparse arrays can stay virtual during indexing
and aggregation. Supported map and filter pipelines stream results directly
into aggregates. The evaluator also reuses compiled numeric predicates and
parses English number words in a single pass.

**Upgrading from 0.5** — `JsonArray.elements` now uses `ArrayElements`.
Dense constructors still accept vectors. Use `into_vec()` when you need an
owned dense vector. The minimum Rust version remains 1.88.

## Changes in 0.5

Parse once and reuse the same `Expression` across inputs. The executable AST
stores compiled regex literals, lambda signatures and prepared date/time formats.
Path evaluation borrows the input where possible to avoid copying JSON values.

**Upgrading from 0.4** requires Rust 1.88 or newer. If you construct `JsonError`
directly, use `JsonError::new(code, message)` or supply the new `position` and
`token` fields. Use `.with_location(position, token)` to attach source details.

## Using the crate

```toml
[dependencies]
async_jsonata_rust = "0.6"
```

```rust
use async_jsonata_rust::{Evaluator, JsonValue};
use serde_json::json;

let evaluator = Evaluator::with_builtins();
let expr = evaluator.parse("$sum(items.(price * qty))")?;

let input = JsonValue::from_serde_json(&json!({
    "items": [{"price": 10, "qty": 2}, {"price": 5, "qty": 3}]
}));

// Async API (await it on your runtime); a sync `evaluate` exists too.
let out = futures::executor::block_on(evaluator.evaluate_async(&expr, &input))?;
assert_eq!(out.to_serde_json(), Some(json!(35)));
# Ok::<(), async_jsonata_rust::Error>(())
```

You can register custom (including async) functions via `FunctionRegistry`. See
`examples-app/` for a fuller demo: a single complex expression building a report
over an orders document, using aggregation, sorting, higher-order functions,
lambdas, and a user-registered async `$discount` function.

## Repository layout

- `src/jsonata-rust/` — the `async_jsonata_rust` crate (parser, async evaluator,
  function registry, public API).
- `src/jsonata/` — upstream JSONata `LICENSE` + `test/test-suite/` only (the
  JSON test cases used as the behavioural oracle).
- `examples-app/` — a standalone crate that depends on the **published** crate
  from crates.io and runs the demo.
- `Dockerfile` / `compose.yml` — a minimal Rust dev container.

## Development

Planned work is tracked in [TODO.md](TODO.md).

The dev container ships the Rust toolchain (the host toolchain is not used).

```bash
# Build the dev image
docker compose build dev

# Run all tests (lib + integration + doc; includes the full official suite)
docker compose run --rm --workdir /workspace/src/jsonata-rust dev \
  bash -lc 'export PATH=/workspace/.cargo/bin:/opt/rust/bin:$PATH && cargo test'

# Run the official suite with a per-group summary (optionally pass a group name)
docker compose run --rm --workdir /workspace/src/jsonata-rust dev \
  bash -lc 'export PATH=/workspace/.cargo/bin:/opt/rust/bin:$PATH && cargo run --quiet --example run_suite'

# Run the crates.io demo app (pulls the published crate, not the local sources)
docker compose run --rm examples-app
```

The official suite is also wired as a regular `cargo test`
(`tests/official_suite.rs`), so completeness is checked in CI and new upstream
cases are picked up automatically.

## License

MIT. The bundled JSONata test suite under `src/jsonata/test/test-suite` retains
its original license (`src/jsonata/LICENSE`).

## Acknowledgements

- [JSONata](https://jsonata.org/) — the original language, specification, and
  test suite, maintained by JSONata Limited.

## Rust vs JavaScript benchmark

```bash
./benchmarks/run.sh
```

Runs the complete bundled official suite against the local Rust release build
and the official npm `jsonata` implementation, entirely in Docker Compose.
The script builds both container images. The HTML report is written to
`benchmarks/results/report.html`; raw measurements and environment versions are
in `benchmarks/results/results.json`.

Each measurement includes parsing and evaluation, with prepared input/bindings,
5 warmup iterations and 5 timed batches. Batch size adapts to a 10 ms target
using the slower engine (3–10,000 repetitions). Every comparable test receives
equal weight in the arithmetic mean and median of per-test JS/Rust ratios,
absolute differences, and percentage improvements. Expected errors are checked
by code and by message when supplied. Failed expectations, worker timeouts and unsupported lone UTF-16
surrogates remain visible in the report but do not affect aggregate statistics.
Fixture `depth`/`timelimit` controls are not enforced; requests have external
process timeouts. The report includes a searchable, sortable row for every case.

Benchmark dependencies: Node 26, official `jsonata` 2.2.2 pinned in `package-lock.json`,
and the existing Rust crate dependencies from `Cargo.lock`. Actual versions are
recorded in each report. JSONata is only a benchmark reference, not a runtime
fallback.
