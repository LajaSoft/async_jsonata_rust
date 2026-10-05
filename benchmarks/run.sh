#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p benchmarks/results
docker compose build dev
docker compose run --rm --workdir /workspace/src/jsonata-rust dev bash -c 'cargo test && rustfmt --edition 2021 --check examples/benchmark_suite.rs && cargo build --release --example benchmark_suite && rustc --version > /workspace/benchmarks/results/rust-version.txt'
docker compose build benchmark-js
docker compose run --rm benchmark-js node benchmarks/run.cjs --self-test
docker compose run --rm benchmark-js
