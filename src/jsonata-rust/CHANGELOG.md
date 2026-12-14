# Changelog

All notable changes to this crate will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.6.0] - 2026-12-14

### Changed
- **Breaking:** `JsonArray.elements` now uses `ArrayElements`. Dense constructors
  still accept vectors. See the README for migration and sparse slot semantics.
- Keep ranges, repeats, sparse slots and concatenated segments virtual during
  counting, indexing, reversal and supported aggregations.
- Stream terminal maps, filters and predicates into built-in aggregates and
  selected literal indices. Preserve callback order and singleton semantics.
- Compile pure numeric predicates and single-parameter arithmetic lambdas once per expression.
- Validate function signatures using type masks and greedy parameter matching.
- Parse number words with a shared prefix tree and accumulate values in one pass.
  Reuse the same tree for date and time pictures.
- Share compiled lambda bodies across calls while keeping each closure's capture
  environment separate.

### Fixed
- Handle short ordinal inputs and invalid non-ASCII digits without panicking in `$parseInteger`.
- Return D2014 for oversized ranges whose length overflows signed 64-bit arithmetic.

## [0.5.0] - 2026-12-13
### Changed
- Reuse compiled regex literals, lambda signatures and date/time formats across evaluations.
- Borrow path inputs where possible and avoid unnecessary focus copies in built-in calls.
- Raise the minimum Rust version to 1.88 to match the locked time dependency.
- Add position and token fields to JsonError. Use JsonError::new for location-free errors.

## Earlier changes
### Added
- Stable product-facing API surface: `Parser`, `Expression`, `Evaluator`, `FunctionRegistry`, `Error`.
- Unified error type with JSONata code and structured context.
- Crate-level docs and runnable examples for parse/async/registry/error scenarios.
- Compatibility matrix and known deviations documentation.
- Golden, regression, and differential testing skeleton.
- Contributor/release/security governance docs.

### Changed
- README rewritten around crate contract, MSRV policy, SemVer policy, and roadmap.
- Cargo package metadata aligned for crates.io/docs.rs publication.

## [0.1.0] - 2026-02-08
### Added
- Initial parser and runtime building blocks.
