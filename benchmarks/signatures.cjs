// Compare the official signature fixtures and hot call sites using run.cjs workers.
// Optional arguments are the original and intermediate Rust worker paths.
const assert = require("node:assert/strict");
const path = require("node:path");
const { Worker, loadCases, passes, mean, median, measureCalibrated } = require("./run.cjs");

const workers = {
  rust: new Worker(path.resolve("src/jsonata-rust/target/release/examples/benchmark_suite")),
  js: new Worker(process.execPath, [require.resolve("./run.cjs"), "--worker"]),
};
if (process.argv[2]) workers.baseline = new Worker(path.resolve(process.argv[2]));
if (process.argv[3]) workers.masksOnly = new Worker(path.resolve(process.argv[3]));

const config = { warmup: 5, samples: 5, targetMs: 10, minIterations: 3, maxIterations: 100000 };
const controls = [
  ["typed-map", "$sum($map([1..10000],function($n)<n:n>{$n*2}))", 100010000],
  ["untyped-map", "$sum($map([1..10000],function($n){$n*2}))", 100010000],
  ["typed-range", "function($a)<a<n>:n>{$count($a)}([1..100000])", 100000],
  ["builtin", "$sum($map([1..10000],$abs))", 50005000],
];

async function main() {
  const cases = loadCases(path.resolve("src/jsonata/test/test-suite"))
    .filter((c) => c.group === "function-signatures");
  const names = Object.keys(workers);
  if (process.env.REVERSE_ORDER === "1") names.reverse();
  const rows = [];
  async function measure(id, request, spec, mode) {
    const results = {};
    for (let i = 0; i < names.length; i++) {
      const name = names[(i + rows.length) % names.length];
      const worker = workers[name];
      const pilot = await worker.request({ ...request, mode, warmup: config.warmup, iterations: 1, samples: 1 }, 20000);
      const measured = await measureCalibrated(worker, { ...request, mode }, config, pilot);
      const { outcome, samples_us } = measured;
      const success = mode === "parse" && outcome.undefined === true;
      assert(success || passes(spec, outcome), `${id} ${name} ${mode}: ${JSON.stringify(outcome)}`);
      assert.equal(samples_us.length, config.samples);
      results[name] = { ...measured, mean_us: mean(samples_us) };
    }
    for (const name of names.filter((n) => n !== "js")) {
      assert.deepEqual(results.rust.outcome, results[name].outcome, id);
    }
    rows.push({ id, mode, expr: request.expr, results });
    return names.every((name) => results[name].outcome.undefined === true);
  }
  for (const { id, request, spec } of cases) {
    if (await measure(id, request, spec, "parse")) await measure(id, request, spec, "eval-sync");
  }
  const summary = {};
  for (const mode of ["parse", "eval-sync"]) {
    const group = rows.filter((r) => r.mode === mode);
    summary[mode] = { cases: group.length };
    for (const name of names.filter((n) => n !== "js")) {
      const ratios = group.map(({ results }) => results.js.mean_us / results[name].mean_us);
      summary[mode][name] = { wins: ratios.filter((x) => x > 1).length, median: median(ratios) };
    }
  }
  for (const [id, expr, result] of controls) {
    await measure(id, { expr, bindings: {} }, { result }, "eval-sync");
  }
  console.log(JSON.stringify({ config, names, summary, rows }, null, 2));
}

main().finally(() => {
  for (const worker of Object.values(workers)) worker.close();
}).catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
