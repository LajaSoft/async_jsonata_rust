const fs = require("node:fs");
const path = require("node:path");
const assert = require("node:assert/strict");
const { Worker, mean, median, loadCases, passes } = require("./run.cjs");

async function main() {
  const phase = process.argv[2];
  assert(
    ["before", "executor", "after"].includes(phase),
    "Use: diagnose.cjs before|executor|after",
  );
  const reference = JSON.parse(
    fs.readFileSync("benchmarks/results/results.json"),
  );
  const groups = [
    "numeric-operators",
    "comparison-operators",
    "variables",
    "predicates",
    "function-sum",
    "function-sort",
    "object-constructor",
    "joins",
  ];
  const comparable = new Set(
    reference.rows.filter((r) => r.comparable).map((r) => r.id),
  );
  const suite = loadCases("src/jsonata/test/test-suite");
  for (const group of groups)
    assert(
      suite.some((c) => c.group === group),
      `Missing diagnostic group ${group}`,
    );
  const cases = groups.flatMap((group) =>
    suite.filter((c) => c.group === group && comparable.has(c.id)).slice(0, 2),
  );
  cases.unshift({
    id: "diagnostic/literal",
    spec: { result: 1 },
    request: { expr: "1", bindings: {} },
  });
  cases.unshift({
    id: "diagnostic/arithmetic",
    spec: { result: 43 },
    request: { expr: "$x + 1", bindings: { x: 42 } },
  });
  const worker = new Worker(
    path.resolve("src/jsonata-rust/target/release/examples/benchmark_suite"),
  );
  const config = {
    samples: 7,
    warmup: 20,
    targetMs: 20,
    minIterations: 5,
    maxIterations: 10000,
  };
  const result = { phase, date: new Date().toISOString(), config, rows: [] };
  try {
    for (const [index, c] of cases.entries()) {
      const modes = [
        "parse",
        "eval-sync",
        "eval-async",
        "full-sync",
        "full-async",
      ];
      if (index % 2) modes.reverse();
      const times = {};
      for (const mode of modes) {
        const pilot = await worker.request(
          {
            ...c.request,
            mode,
            warmup: config.warmup,
            iterations: 3,
            samples: 1,
          },
          20000,
        );
        assert(
          !pilot.outcome.failure,
          `${c.id}/${mode}: ${JSON.stringify(pilot.outcome)}`,
        );
        const iterations = Math.min(
          config.maxIterations,
          Math.max(
            config.minIterations,
            Math.ceil((config.targetMs * 1000) / mean(pilot.samples_us)),
          ),
        );
        const measured = await worker.request(
          {
            ...c.request,
            mode,
            warmup: 0,
            iterations,
            samples: config.samples,
          },
          20000,
        );
        assert(
          mode === "parse"
            ? measured.outcome.undefined
            : passes(c.spec, measured.outcome),
          `${c.id}/${mode}: ${JSON.stringify(measured.outcome)}`,
        );
        times[mode] = {
          ...measured,
          iterations,
          mean_us: mean(measured.samples_us),
        };
      }
      result.rows.push({ id: c.id, expr: c.request.expr, times });
      console.log(
        `${c.id}: parse ${times.parse.mean_us.toFixed(2)} µs; eval sync ${times["eval-sync"].mean_us.toFixed(2)} µs; eval async ${times["eval-async"].mean_us.toFixed(2)} µs`,
      );
    }
  } finally {
    worker.close();
  }
  result.summary = {
    median_worker_overhead_us: median(
      result.rows.map(
        (r) => r.times["eval-sync"].mean_us - r.times["eval-async"].mean_us,
      ),
    ),
    median_sync_vs_async: median(
      result.rows.map(
        (r) => r.times["full-sync"].mean_us / r.times["full-async"].mean_us,
      ),
    ),
  };
  fs.writeFileSync(
    `benchmarks/results/diagnostics-${phase}.json`,
    JSON.stringify(result, null, 2),
  );
  console.log(result.summary);
}
main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
