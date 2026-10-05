const fs = require("node:fs");
const path = require("node:path");
const assert = require("node:assert/strict");
const { Worker, mean, loadCases } = require("./run.cjs");
async function main() {
  const phase = process.argv[2];
  assert(["before", "after"].includes(phase));
  const original = loadCases("src/jsonata/test/test-suite").find(
    (c) => c.id === "function-applications/case014.json",
  );
  assert(original);
  const prefix = original.request.expr.split(";[1..5]")[0];
  const builder = `${prefix};$sumsq)`;
  const stages = [
    {
      id: "parse",
      request: { expr: original.request.expr, bindings: {}, mode: "parse" },
    },
    {
      id: "build-chain",
      request: { expr: builder, bindings: {}, mode: "eval-sync" },
    },
    {
      id: "invoke-chain",
      request: {
        expr: builder,
        bindings: {},
        mode: "call",
        args: [[1, 2, 3, 4, 5]],
      },
    },
    {
      id: "evaluate-full",
      request: { expr: original.request.expr, bindings: {}, mode: "eval-sync" },
    },
    {
      id: "parse-and-evaluate",
      request: { expr: original.request.expr, bindings: {}, mode: "full-sync" },
    },
    {
      id: "reduce-1000",
      request: {
        expr: "($add:=function($a,$b){$a+$b};$reduce([1..1000],$add,0))",
        bindings: {},
        mode: "eval-sync",
      },
    },
  ];
  const worker = new Worker(
    path.resolve("src/jsonata-rust/target/release/examples/benchmark_suite"),
  );
  const rows = [];
  try {
    for (const stage of stages) {
      const pilot = await worker.request(
        { ...stage.request, warmup: 10, iterations: 3, samples: 1 },
        20000,
      );
      assert(
        pilot.samples_us.length &&
          !pilot.outcome.code &&
          !pilot.outcome.failure,
        JSON.stringify(pilot),
      );
      const iterations = Math.max(
        3,
        Math.min(2000, Math.ceil(20000 / mean(pilot.samples_us))),
      );
      const result = await worker.request(
        { ...stage.request, warmup: 0, iterations, samples: 7 },
        30000,
      );
      assert(
        result.samples_us.length === 7 &&
          !result.outcome.code &&
          !result.outcome.failure,
        JSON.stringify(result),
      );
      const expected = {
        "invoke-chain": "225",
        "evaluate-full": "225",
        "parse-and-evaluate": "225",
        "reduce-1000": 500500,
      }[stage.id];
      if (expected !== undefined) assert.equal(result.outcome.value, expected);
      rows.push({
        id: stage.id,
        iterations,
        ...result,
        mean_us: mean(result.samples_us),
      });
      console.log(`${stage.id}: ${mean(result.samples_us).toFixed(3)} µs`);
    }
  } finally {
    worker.close();
  }
  fs.writeFileSync(
    `benchmarks/results/chain-${phase}.json`,
    JSON.stringify({ phase, rows }, null, 2),
  );
}
main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
