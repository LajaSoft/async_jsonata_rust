// Prepared evaluations on the same generated ranges. Optional first argument:
// the path to an older benchmark_suite executable for a three-way comparison.
const assert = require("node:assert/strict");
const path = require("node:path");
const { Worker, median } = require("./run.cjs");

const engines = {
  rust: new Worker(path.resolve("src/jsonata-rust/target/release/examples/benchmark_suite")),
  js: new Worker(process.execPath, [require.resolve("./run.cjs"), "--worker"]),
};
if (process.argv[2]) engines.baseline = new Worker(path.resolve(process.argv[2]));

const size = 100000;
const range = `[1..${size}]`;
const cases = [
  [`$count(${range}[$ % 2 = 0])`, size / 2],
  [`$sum($map(${range}, function($x){$x * 2}))`, size * (size + 1)],
  [`${range} ~> $filter(function($x){$x % 2 = 0}) ~> $count()`, size / 2],
  [`$count(${range}[$ > $threshold])`, size / 2],
];

async function main() {
  const config = { mode: "eval-sync", warmup: 2, samples: 5, iterations: 1 };
  const rows = [];
  const names = Object.keys(engines);
  for (const [index, [expr, expected]] of cases.entries()) {
    const results = {};
    for (let i = 0; i < names.length; i++) {
      const name = names[(index + i) % names.length];
      const { outcome, samples_us } = await engines[name].request(
        { ...config, expr, bindings: { threshold: size / 2 } },
        60000,
      );
      assert.deepEqual(outcome, { value: expected }, `${name}: ${expr}`);
      assert.equal(samples_us.length, config.samples);
      results[name] = { samples_us, median_us: median(samples_us) };
    }
    rows.push({ expr, expected, results, ratio: results.js.median_us / results.rust.median_us });
  }
  console.log(JSON.stringify({ config, size, rows }, null, 2));
}

main().finally(() => {
  for (const worker of Object.values(engines)) worker.close();
}).catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
