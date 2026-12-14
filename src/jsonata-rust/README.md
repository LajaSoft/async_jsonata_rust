# async_jsonata_rust

Async-first JSONata library for Rust: parser, runtime primitives, async custom functions, and stable product-facing API.

```toml
[dependencies]
async_jsonata_rust = "0.6"
```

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

## Crate contract

### Scope
- `parser`: JSONata expression parsing into AST JSON (`serde_json::Value`), including recover mode.
- `evaluator`: full async expression evaluation (`evaluate_async`), covering paths/predicates/sort, blocks, `bind`, lambdas (incl. recursion), `apply` (`~>`), partial application, transforms, grouping, and the full built-in set.
- `async custom functions`: supported through `JsonCallable`/`JsonataCallable`; user functions can be async and are awaited cooperatively by the evaluator.
- `compatibility level`: 1651/1653 of the official JSONata test suite (see Compatibility below).

### Stable entry points
- `Parser`
- `Expression`
- `Evaluator` (`evaluate` and `evaluate_async`)
- `FunctionRegistry`
- `Error`

## Quick start (parse)

```rust
use async_jsonata_rust::Parser;

let parser = Parser::new();
let expr = parser.parse("Account.Order[0].Product")?;
println!("AST kind: {}", expr.ast()["type"]);
# Ok::<(), async_jsonata_rust::Error>(())
```

## Evaluation example

```rust
use async_jsonata_rust::{Evaluator, JsonValue, JsonObject};

let evaluator = Evaluator::with_builtins();
let expr = evaluator.parse(
    "(
      $norm := function($o){$sum($o.items.(price * qty))};
      $map(orders, function($o){{\"id\": $o.id, \"total\": $norm($o)}})
    )"
)?;

let input = JsonValue::Object(JsonObject(vec![(
    "orders".to_string(),
    JsonValue::Array(async_jsonata_rust::JsonArray::new(
        vec![
            JsonValue::Object(JsonObject(vec![
                ("id".to_string(), JsonValue::String("A1".to_string())),
                ("items".to_string(), JsonValue::Array(async_jsonata_rust::JsonArray::new(
                    vec![
                        JsonValue::Object(JsonObject(vec![
                            ("price".to_string(), JsonValue::Number(10.0)),
                            ("qty".to_string(), JsonValue::Number(2.0)),
                        ])),
                        JsonValue::Object(JsonObject(vec![
                            ("price".to_string(), JsonValue::Number(5.0)),
                            ("qty".to_string(), JsonValue::Number(2.0)),
                        ])),
                    ],
                    false,
                    false,
                ))),
            ])),
        ],
        false,
        false,
    )),
)]));

let out = evaluator.evaluate(&expr, &input)?;
println!("{out:?}");
# Ok::<(), async_jsonata_rust::Error>(())
```

Runnable examples:
- `examples/basic_eval.rs`
- `examples/evaluator_end_to_end.rs`
- `examples/evaluator_bind_lambda.rs`
- `examples/async_function.rs`
- `examples/custom_registry.rs`
- `examples/error_handling.rs`
- `examples/registry_usage.rs`

## Virtual arrays (unreleased)

Dense arrays share their backing storage until mutation.
JSONata ranges such as `[1..10000000]` store their bounds. The existing limit of
10 million values per range still applies. Literal indices, `$count`, `$reverse`,
and `$append` can operate on ranges without allocating every value. Numeric
aggregates stream present entries. Unedited ranges use their endpoints for
min/max and the arithmetic progression formula for sum/average when the running
integer sums are exactly representable.

Rust callers can supply sparse arrays and repeated values directly:

```rust
use async_jsonata_rust::{ArrayElements, JsonArray, JsonValue};

let mut slots = ArrayElements::sparse(10_000_000);
assert!(slots.set_slot(42, Some(JsonValue::Number(7.0))));
assert!(slots.slot(0).is_none());
assert_eq!(slots.entries().count(), 1);
let input = JsonValue::Array(JsonArray::from_elements(slots, false, false));
```

- `set_slot(i, None)` leaves a hole. `Some(JsonValue::Undefined)` and
  `Some(JsonValue::Null)` are present values. Length includes holes.
- `entries()`, predicates, numeric aggregates, `$map`, `$filter`, and `$reduce`
  skip holes and keep the original indices. `values()` projects holes to undefined.
  `to_serde_json()` emits null for holes and keeps the existing omission of
  explicit undefined values. JSON cannot round-trip holes.
- `ArrayElements::repeat(value, len)` stores one value. `slice(start..end)`
  preserves virtual segments and copies included dense data and edits.
- **Migration:** `JsonArray::new(vec, ...)` is unchanged. For struct literals use
  `elements: vec.into()`. Use `slot(i)` for lazy reads. Slice access, including
  `elements[i]`, `.iter()`, and operations requiring contiguous input, can
  materialize the entire array. Use `into_vec()` for an owned dense vector.

### Streaming map and filter

The evaluator can pass values directly from the final `$map`, `$filter`, or
predicate to `$count`, `$sum`, `$average`, `$min`, and `$max`. This also works
with the `~>` operator and simple filtered object fields. For example,

```jsonata
$count([1..10000000][$ % 2 = 0])
$sum($map([1..10000000], function($x){ $x * 2 }))
[1..10000000] ~> $filter(function($x){ $x % 2 = 0 }) ~> $count()
```

Each line is a separate expression. The consumer keeps bounded state. A single
result is retained until the second item arrives because JSONata unwraps a
singleton sequence, and its value may itself be an array. A nonnegative literal
index or `[-1]` directly following a map, filter or predicate can also select
one result without collecting the sequence. Callbacks still run in order, even
after an index has matched, so later errors and side effects remain observable.

Returning an array, reusing an intermediate binding, or passing a sequence
to another callback stage can still require materialization. Only the final
eligible stage is streamed. Overridden built-ins use normal function calls.

## Docs and links
- Published on crates.io: <https://crates.io/crates/async_jsonata_rust>
  (API docs on <https://docs.rs/async_jsonata_rust>).
- A standalone usage demo (pulling the crate from crates.io) lives in
  `examples-app/` at the repo root.

JSONata references:
- <https://docs.jsonata.org/overview>
- <https://docs.jsonata.org/path-operators>
- <https://docs.jsonata.org/programming>

## Compatibility with JSONata

Reference: the official JSONata test suite (`jsonata-js` 2.x cases), bundled
under `src/jsonata/test/test-suite` and run against this engine by
`tests/official_suite.rs`.

Two URL encoding fixtures contain unpaired UTF-16 surrogates and are skipped before counting cases.

**Result: 1651 / 1653 cases passing.** The two misses are test-harness
artifacts, not engine differences:
- `tail-recursion` `$factorial(100)` expects a `U1001` depth error that the
  upstream runner produces via a per-case timebox; this harness does not enforce
  that limit.
- `tail-recursion` `$factorial(150)` differs only in the last floating-point
  digit (multiplication-order rounding).

Detailed matrix: `docs/compatibility.md`.

## Run examples

```bash
cargo run --example basic_parse
cargo run --example basic_eval
cargo run --example evaluator_end_to_end
cargo run --example evaluator_bind_lambda
cargo run --example async_function
```

## MSRV
- `rust-version = 1.88`.
- MSRV bumps are done only in minor/major releases and logged in `CHANGELOG.md`.

## QA gates
- `cargo fmt --all --check`
- `cargo clippy --all-targets --all-features -- -D warnings`
- `cargo test --all-targets --all-features`
- `cargo test --doc --all-features`

## Roadmap

### Implemented
- Parser with recover mode.
- Async evaluator end-to-end (`evaluate_async`), no internal `block_on`.
- Async callable model and higher-order operators.
- Built-in function registry wiring (math, core, strings, regex, datetime, errors).
- Stable public API facade and unified error type.
- Full official test-suite run as a `cargo test` (`tests/official_suite.rs`),
  1651/1653 passing.

### Planned
- Close the remaining recursion/timebox edge cases.
- WASM build target.

## License
MIT
