const fs = require("node:fs");
const path = require("node:path");
const assert = require("node:assert/strict");
const jsonata = require("jsonata");
const { Worker, mean, loadCases, passes } = require("./run.cjs");
async function main() {
  const id = process.argv[2];
  const selected = loadCases("src/jsonata/test/test-suite").find(
    (c) => c.id === id,
  );
  assert(
    selected,
    "Supply an exact fixture ID, including #index for array fixtures",
  );
  const rust = new Worker(
    path.resolve("src/jsonata-rust/target/release/examples/benchmark_suite"),
  );
  const js = new Worker(process.execPath, [
    path.resolve("benchmarks/run.cjs"),
    "--worker",
  ]);
  const rows = [];
  const stages = [
    ["Rust", "parse", rust],
    ["Rust", "eval-sync", rust],
    ["Rust", "eval-async", rust],
    ["Rust", "full-sync", rust],
    ["JS", "full", js],
  ].map(([engine, mode, worker]) => ({
    engine,
    mode,
    worker,
    request: { ...selected.request, mode },
    spec: selected.spec,
    stage: mode,
  }));
  try {
    const operands = selected.request.expr.split(" = ");
    if (operands.length === 2) {
      const values = await Promise.all(
        operands.map((expr) =>
          jsonata(expr).evaluate(
            selected.request.data,
            selected.request.bindings,
          ),
        ),
      );
      if (values.every((value) => value !== undefined)) {
        operands.forEach((expr, i) =>
          stages.push({
            engine: "Rust",
            mode: "eval-sync",
            worker: rust,
            stage: i === 0 ? "left-path" : "right-path",
            request: { ...selected.request, expr, mode: "eval-sync" },
            spec: { result: values[i] },
          }),
        );
        stages.push({
          engine: "Rust",
          mode: "eval-sync",
          worker: rust,
          stage: "equality-only",
          request: {
            expr: "$left = $right",
            bindings: { left: values[0], right: values[1] },
            mode: "eval-sync",
          },
          spec: selected.spec,
        });
      }
    }
    for (const { engine, mode, worker, request, spec, stage } of stages) {
      const pilot = await worker.request(
        { ...request, warmup: 20, iterations: 3, samples: 1 },
        20000,
      );
      assert(
        pilot.samples_us.length && !pilot.outcome.failure,
        JSON.stringify(pilot),
      );
      const iterations = Math.max(
        3,
        Math.min(10000, Math.ceil(20000 / mean(pilot.samples_us))),
      );
      const measured = await worker.request(
        { ...request, warmup: 0, iterations, samples: 7 },
        30000,
      );
      assert(
        mode === "parse"
          ? measured.outcome.undefined
          : passes(spec, measured.outcome),
        JSON.stringify(measured),
      );
      rows.push({
        engine,
        stage,
        mode,
        iterations,
        ...measured,
        mean_us: mean(measured.samples_us),
      });
    }
  } finally {
    rust.close();
    js.close();
  }
  const result = {
    date: new Date().toISOString(),
    id,
    expr: selected.request.expr,
    rows,
  };
  fs.writeFileSync(
    "benchmarks/results/diagnostics.json",
    JSON.stringify(result, null, 2),
  );
  console.log(JSON.stringify(result, null, 2));
}
main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
