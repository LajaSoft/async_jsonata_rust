const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const { spawn } = require("node:child_process");
const readline = require("node:readline");
const assert = require("node:assert/strict");
const jsonata = require("jsonata");
const mean = (values) => values.reduce((a, b) => a + b, 0) / values.length;
const median = (values) => {
  const s = [...values].sort((a, b) => a - b);
  const n = s.length;
  return n % 2 ? s[n >> 1] : (s[n / 2 - 1] + s[n / 2]) / 2;
};
const escape = (value) =>
  String(value)
    .replace(
      /[&<>"']/g,
      (c) =>
        ({
          "&": "&amp;",
          "<": "&lt;",
          ">": "&gt;",
          '"': "&quot;",
          "'": "&#39;",
        })[c],
    )
    .replace(/[ \t]+$/gm, whitespace =>
      Array.from(whitespace, c => c === " " ? "&#32;" : "&#9;").join(""),
    )
    .replace(/\t/g, "&#9;");
function equal(a, b, unordered = false) {
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  if (Array.isArray(a) && Array.isArray(b) && unordered) {
    const remaining = [...b];
    return (
      a.length === b.length &&
      a.every((item) => {
        const i = remaining.findIndex((other) => equal(item, other, true));
        if (i < 0) return false;
        remaining.splice(i, 1);
        return true;
      })
    );
  }
  if (a && b && typeof a === "object" && typeof b === "object") {
    return (
      Object.keys(a).length === Object.keys(b).length &&
      Object.keys(a).every(
        (k) => Object.hasOwn(b, k) && equal(a[k], b[k], unordered),
      )
    );
  }
  return a === b;
}
function hasLoneSurrogate(value) {
  if (typeof value === "string") return /[\uD800-\uDFFF]/u.test(value);
  if (value && typeof value === "object") {
    return Object.entries(value).some(
      ([key, item]) => hasLoneSurrogate(key) || hasLoneSurrogate(item),
    );
  }
  return false;
}
function passes(spec, outcome) {
  const code = spec.code ?? spec.error?.code;
  if (code)
    return (
      outcome.code === code &&
      (spec.error?.message === undefined ||
        outcome.message === spec.error.message)
    );
  if (outcome.code || outcome.failure) return false;
  if (spec.undefinedResult || !Object.hasOwn(spec, "result"))
    return outcome.undefined === true;
  return (
    Object.hasOwn(outcome, "value") &&
    equal(spec.result, outcome.value, spec.unordered)
  );
}
async function jsWorker() {
  for await (const line of readline.createInterface({ input: process.stdin })) {
    const r = JSON.parse(line);
    const mode = r.mode ?? "full";
    let prepared, preparationError;
    if (mode === "eval-sync") {
      try { prepared = jsonata(r.expr); }
      catch (error) { preparationError = error; }
    }
    const invoke = () => {
      if (preparationError) throw preparationError;
      if (mode === "noop") return undefined;
      if (mode === "parse") return jsonata(r.expr);
      return (prepared ?? jsonata(r.expr)).evaluate(r.data, r.bindings);
    };
    const run = async (captureMetadata = false) => {
      try {
        const value = await invoke();
        const v = mode === "parse" ? undefined : value;
        return v === undefined ? { undefined: true } : { value: v };
      } catch (error) {
        if (!error.code) throw error;
        if (!captureMetadata)
          return { code: error.code, message: error.message };
        return {
          code: error.code,
          message: error.message,
          ...(error.position === undefined ? {} : { position: error.position }),
          ...(error.token === undefined ? {} : { token: error.token }),
        };
      }
    };
    const outcome = await run(true);
    for (let i = 0; i < r.warmup; i++) await run();
    const samples_us = [];
    for (let s = 0; s < r.samples; s++) {
      const start = process.hrtime.bigint();
      if (mode === "parse" || mode === "noop") {
        for (let i = 0; i < r.iterations; i++) {
          try { invoke(); }
          catch (error) { if (!error.code || error.code !== outcome.code) throw error; }
        }
      } else {
        for (let i = 0; i < r.iterations; i++) {
          try { await invoke(); }
          catch (error) { if (!error.code || error.code !== outcome.code) throw error; }
        }
      }
      samples_us.push(
        Number(process.hrtime.bigint() - start) / 1000 / r.iterations,
      );
    }
    process.stdout.write(JSON.stringify({ outcome, samples_us }) + "\n");
  }
}
class Worker {
  constructor(command, args = []) {
    this.command = command;
    this.args = args;
  }
  async request(request, timeout) {
    if (!this.child) {
      this.child = spawn(this.command, this.args, {
        stdio: ["pipe", "pipe", "inherit"],
      });
      this.lines = readline.createInterface({ input: this.child.stdout });
    }
    const child = this.child;
    return new Promise((resolve, reject) => {
      const cleanup = () => {
        clearTimeout(timer);
        this.lines.removeListener("line", onLine);
        child.removeListener("exit", onExit);
        child.removeListener("error", onError);
      };
      const onLine = (line) => {
        cleanup();
        try {
          resolve(JSON.parse(line));
        } catch (error) {
          reject(error);
        }
      };
      const onExit = (code, signal) => {
        cleanup();
        this.child = null;
        resolve({
          outcome: { failure: `worker exit ${code ?? signal}` },
          samples_us: [],
        });
      };
      const onError = (error) => {
        cleanup();
        reject(error);
      };
      const timer = setTimeout(() => {
        cleanup();
        child.kill("SIGKILL");
        this.child = null;
        resolve({
          outcome: { failure: `timeout ${timeout} ms` },
          samples_us: [],
        });
      }, timeout);
      this.lines.once("line", onLine);
      child.once("exit", onExit);
      child.once("error", onError);
      child.stdin.write(JSON.stringify(request) + "\n");
    });
  }
  close() {
    this.child?.kill();
  }
}
async function measureCalibrated(worker, request, config, pilot) {
  if (pilot.outcome.failure) return pilot;
  let estimate = mean(pilot.samples_us);
  let iterations = config.minIterations;
  const targetUs = config.targetMs * 1000;
  for (let attempt = 0; attempt < 3; attempt++) {
    iterations = Number.isFinite(estimate) && estimate > 0
      ? Math.min(config.maxIterations, Math.max(config.minIterations, Math.ceil(targetUs / estimate)))
      : config.minIterations;
    const probe = await worker.request({...request, warmup: config.warmup, iterations, samples: 1},
      Math.max(20000, iterations * (estimate || 1) / 1000 * 5));
    if (probe.outcome.failure) return probe;
    estimate = mean(probe.samples_us);
    if (estimate * iterations >= targetUs * 0.8 || iterations === config.maxIterations) break;
  }
  const measured = await worker.request({...request, warmup: config.warmup, iterations, samples: config.samples},
    Math.max(20000, iterations * estimate * config.samples / 1000 * 5));
  return {...measured, iterations, batches_ms: measured.samples_us.map(us => us * iterations / 1000)};
}

function loadCases(root) {
  const datasets = Object.fromEntries(
    fs
      .readdirSync(path.join(root, "datasets"))
      .filter((f) => f.endsWith(".json"))
      .map((f) => [
        f.slice(0, -5),
        JSON.parse(fs.readFileSync(path.join(root, "datasets", f), "utf8")),
      ]),
  );
  const cases = [];
  for (const group of fs.readdirSync(path.join(root, "groups")).sort()) {
    const dir = path.join(root, "groups", group);
    for (const file of fs
      .readdirSync(dir)
      .filter((f) => f.endsWith(".json"))
      .sort()) {
      const raw = JSON.parse(fs.readFileSync(path.join(dir, file), "utf8"));
      const specs = Array.isArray(raw) ? raw : [raw];
      specs.forEach((spec, i) => {
        const expr = spec["expr-file"]
          ? fs.readFileSync(path.join(dir, spec["expr-file"]), "utf8")
          : spec.expr;
        const data = Object.hasOwn(spec, "data")
          ? { data: spec.data }
          : typeof spec.dataset === "string"
            ? { data: datasets[spec.dataset] }
            : {};
        if (
          typeof spec.dataset === "string" &&
          !Object.hasOwn(datasets, spec.dataset)
        )
          throw Error(`Unknown dataset ${spec.dataset}`);
        cases.push({
          id: `${group}/${file}${Array.isArray(raw) ? `#${i}` : ""}`,
          group,
          spec,
          request: { expr, bindings: spec.bindings ?? {}, ...data },
        });
      });
    }
  }
  return cases;
}
function report(result) {
  for (const row of result.rows) {
    if (row.stage !== "eval") continue;
    const unavailable = engine => engine.outcome.failure === "Evaluation unavailable: expression did not parse";
    if (unavailable(row.rust) || unavailable(row.js)) {
      const label = (engine, passed) => unavailable(engine) ? "N/A (parse failed)" : passed ? "OK" : "FAIL";
      row.status = `Rust: ${label(row.rust, row.rustPass)}; JS: ${label(row.js, row.jsPass)}`;
    }
  }
  const fmt = n => Number.isFinite(n) ? n.toFixed(3) : "—";
  const stages = ["parse", "eval"];
  result.summary = {
    total: new Set(result.rows.map(r => r.id)).size,
    stages: Object.fromEntries(stages.map(stage => {
      const rows = result.rows.filter(r => r.stage === stage && r.comparable);
      const stats = key => ({mean: mean(rows.map(r => r[key])), median: median(rows.map(r => r[key]))});
      return [stage, {comparable: rows.length, ratio: stats("ratio"), delta_us: stats("delta_us"), percent: stats("percent")}];
    })),
  };
  const cards = stages.map(stage => {
    const s = result.summary.stages[stage];
    return `<p><b>${stage === "parse" ? "Parse" : "Evaluate"}</b><br>Comparable cases: ${s.comparable} / ${result.summary.total}<br>JS / Rust: median ${fmt(s.ratio.median)}×, mean ${fmt(s.ratio.mean)}×<br>JS − Rust: median ${fmt(s.delta_us.median)} µs, mean ${fmt(s.delta_us.mean)} µs<br>Rust speedup: median ${fmt(s.percent.median)}%, mean ${fmt(s.percent.mean)}%</p>`;
  }).join("");
  const control = result.harness
    ? `<p><b>Harness control (noop)</b><br>Rust ${fmt(result.harness.rust.mean_us)} µs<br>JS ${fmt(result.harness.js.mean_us)} µs<br>Included in raw timings; never subtracted.</p>`
    : "";
  const rows = result.rows.map(r => `<tr><td>${escape(r.id)}</td><td>${escape(r.stage)}</td><td>${escape(r.status)}</td><td>${fmt(r.rust_us)}</td><td>${fmt(r.js_us)}</td><td>${fmt(r.delta_us)}</td><td>${fmt(r.percent)}</td><td>${fmt(r.ratio)}</td><td>${r.iterations.rust ?? r.iterations} / ${r.iterations.js ?? r.iterations}</td><td><details><summary>Expression / outcomes / samples</summary><pre>${escape(r.expr)}\nRust: ${escape(JSON.stringify(r.rust))}\nJS: ${escape(JSON.stringify(r.js))}</pre></details></td></tr>`).join("");
  return `<!doctype html><html lang="en"><meta charset="utf-8"><title>JSONata Rust / JS benchmark</title><style>body{font:15px system-ui;margin:30px;background:#101827;color:#e4eaf4}h1{color:#70d8cc}.cards{display:flex;gap:24px;flex-wrap:wrap}.cards p{background:#213148;padding:20px;border-radius:12px}table{border-collapse:collapse;width:100%;font-size:13px}th,td{padding:9px;border-bottom:1px solid #33445c;text-align:left}th{position:sticky;top:0;background:#213148;cursor:pointer}pre{white-space:pre-wrap;max-width:600px}input,select{padding:12px;margin:20px 8px 20px 0}input{width:400px}</style><h1>JSONata: Rust vs JavaScript</h1><p>${escape(result.date)} · Rust ${escape(result.rustVersion)} · Node ${escape(result.nodeVersion)} · JSONata ${escape(result.jsonataVersion)}</p><p>${escape(result.cpu)} · ${escape(result.platform)} · Rust release</p><div class="cards">${cards}${control}</div><p>Parse measures expression preparation, including compiled regexes and constant date masks. Evaluate measures a prepared expression; preparation is outside the timer. Input and bindings are prepared in advance. Warmup: ${result.config.warmup}. ${result.config.samples} batches target ${result.config.targetMs} ms per engine and stage, using ${result.config.minIterations}–${result.config.maxIterations} iterations. Test times are arithmetic means of batch times. Each engine is calibrated independently; the measured expression is warmed before timing. Raw batch durations are included in Details. Engines run sequentially, alternating order by case. Rust uses its synchronous facade; JavaScript awaits evaluation. Serialization, IPC, and process startup are excluded. Each comparable case has equal weight within its stage. A JS / Rust ratio above 1 favors Rust. Expected parse errors are included in parse statistics; evaluation is unavailable when parsing fails. Evaluation outcomes are checked against fixture results or expected errors. Numbers are compared exactly; float differences, unsupported UTF-16 surrogates, mismatches, and worker failures are excluded from the respective stage statistics. Fixture depth/timelimit controls are not applied; worker requests have external timeouts. Local results depend on machine load.</p><input id="filter" placeholder="Search case or status"><select id="stage"><option value="">All stages</option><option value="parse">Parse</option><option value="eval">Evaluate</option></select><table><thead><tr>${["Case", "Stage", "Status", "Rust µs", "JS µs", "JS − Rust µs", "Rust speedup %", "JS / Rust ×", "Iterations Rust / JS", "Details"].map((x,i) => `<th data-numeric="${i >= 3 && i <= 7}">${x}</th>`).join("")}</tr></thead><tbody>${rows}</tbody></table><script>const body=document.querySelector('tbody'),filter=document.querySelector('#filter'),stage=document.querySelector('#stage');function refresh(){for(const r of body.rows)r.hidden=!(r.textContent.toLowerCase().includes(filter.value.toLowerCase())&&(!stage.value||r.cells[1].textContent===stage.value))}filter.oninput=refresh;stage.onchange=refresh;document.querySelectorAll('th').forEach((h,i)=>{let asc=true;h.onclick=()=>{const rs=[...body.rows];rs.sort((a,b)=>{const x=a.cells[i].textContent,y=b.cells[i].textContent;if(h.dataset.numeric!=='true')return x.localeCompare(y)*(asc?1:-1);const nx=parseFloat(x),ny=parseFloat(y);if(!Number.isFinite(nx))return Number.isFinite(ny)?1:0;if(!Number.isFinite(ny))return -1;return (nx-ny)*(asc?1:-1)});rs.forEach(r=>body.append(r));asc=!asc}})</script></html>`;
}

async function main() {
  if (process.argv.includes("--self-test")) {
    assert.equal(mean([1, 2, 9]), 4);
    assert.equal(median([9, 1, 2]), 2);
    assert.equal(median([4, 1, 3, 2]), 2.5);
    assert(passes({ code: "X" }, { code: "X" }));
    assert(
      passes(
        { error: { code: "X", message: "text" } },
        { code: "X", message: "text" },
      ),
    );
    assert(
      !passes(
        { error: { code: "X", message: "text" } },
        { code: "X", message: "text;position:8" },
      ),
    );
    assert(passes({ undefinedResult: true }, { undefined: true }));
    assert(!passes({ result: null }, { undefined: true }));
    assert(equal([1, 2], [2, 1], true));
    assert(!equal([1, 1], [1, 2], true));
    assert(!equal([1, 2], [2, 1]));
    assert(!equal([1], { 0: 1 }));
    assert.equal(escape("<script>"), "&lt;script&gt;");
    assert(hasLoneSurrogate({ value: "\uD800" }));
    assert(!hasLoneSurrogate({ value: "\uD834\uDD1E" }));
    assert(!hasLoneSurrogate({ expr: '$length("\\uD834\\uDD1E")' }));
    const r = {
      rows: [
        {
          comparable: true,
          stage: "parse",
          ratio: 2,
          delta_us: 5,
          percent: 50,
          id: "<test>",
          status: "ok",
          iterations: 10,
          expr: "<x>",
          rust: { outcome: {} },
          js: { outcome: {} },
        },
      ],
      config: {},
    };
    assert(report(r).includes("&lt;test&gt;"));
    assert.equal(r.summary.stages.parse.ratio.mean, 2);
    const calibrationConfig = {warmup: 5, samples: 5, targetMs: 10, minIterations: 3, maxIterations: 100000};
    const fakeWorker = us => ({request: async request => {
      assert.equal(request.warmup, 5);
      return {outcome: {undefined: true}, samples_us: Array(request.samples).fill(us)};
    }});
    const fast = await measureCalibrated(fakeWorker(1), {}, calibrationConfig, {outcome: {undefined: true}, samples_us: [1000]});
    const slow = await measureCalibrated(fakeWorker(100), {}, calibrationConfig, {outcome: {undefined: true}, samples_us: [1000]});
    assert.equal(fast.iterations, 10000);
    assert.equal(slow.iterations, 100);
    assert.deepEqual(fast.batches_ms, [10, 10, 10, 10, 10]);
    r.rows.push({...r.rows[0], stage: "eval", ratio: 4});
    const html = report(r);
    assert.equal(r.summary.stages.eval.ratio.mean, 4);
    assert.equal(r.summary.stages.parse.ratio.mean, 2);
    assert(html.includes('lang="en"'));
    assert(!/[А-Яа-яЁё]/u.test(html));
    new (require("node:vm").Script)(html.match(/<script>([\s\S]*?)<\/script>/)[1]);
    const worker = new Worker(process.execPath, [__filename, "--worker"]);
    try {
      const request = {expr: "1 + 2", bindings: {}, warmup: 1, iterations: 2, samples: 2};
      const parse = await worker.request({...request, mode: "parse"}, 20000);
      const evaluate = await worker.request({...request, mode: "eval-sync"}, 20000);
      assert.deepEqual(parse.outcome, {undefined: true});
      assert.deepEqual(evaluate.outcome, {value: 3});
      assert.equal(parse.samples_us.length, 2);
      assert.equal(evaluate.samples_us.length, 2);
      const runtimeError = await worker.request({...request, expr: '$error("test")', mode: "parse"}, 20000);
      assert.deepEqual(runtimeError.outcome, {undefined: true});
      const invalid = await worker.request({...request, expr: "(", mode: "parse"}, 20000);
      assert(invalid.outcome.code);
      const runtimeFailure = await worker.request({...request, expr: '$error("test")', mode: "eval-sync"}, 20000);
      assert.equal(runtimeFailure.outcome.code, "D3137");
      const noop = await worker.request({...request, mode: "noop"}, 20000);
      assert.deepEqual(noop.outcome, {undefined: true});
    } finally {worker.close();}
    console.log("Benchmark self-tests passed");
    return;
  }
  const config = {
    warmup: 5,
    samples: 5,
    targetMs: 10,
    minIterations: 3,
    maxIterations: 100000,
  };
  const root = path.resolve("src/jsonata/test/test-suite");
  const cases = loadCases(root);
  const rust = new Worker(
    path.resolve("src/jsonata-rust/target/release/examples/benchmark_suite"),
  );
  const js = new Worker(process.execPath, [__filename, "--worker"]);
  const output = path.resolve("benchmarks/results");
  fs.mkdirSync(output, { recursive: true });
  const result = {
    date: new Date().toISOString(),
    rustVersion: fs
      .readFileSync("benchmarks/results/rust-version.txt", "utf8")
      .trim(),
    nodeVersion: process.version,
    jsonataVersion: require("jsonata/package.json").version,
    cpu: os.cpus()[0].model,
    platform: `${os.platform()} ${os.arch()}`,
    config,
    rows: [],
  };
  try {
    result.harness = {};
    for (const [name, worker] of [["rust", rust], ["js", js]]) {
      const control = await worker.request({expr: "1", bindings: {}, mode: "noop", warmup: 100, iterations: 100000, samples: config.samples}, 20000);
      result.harness[name] = {...control, mean_us: mean(control.samples_us)};
    }
    for (const [index, c] of cases.entries()) {
      // serde_json cannot represent lone UTF-16 surrogates. Never silently repair fixtures.
      const incompatible = hasLoneSurrogate(c.request);
      const parseAvailable = new Map();
      for (const stage of ["parse", "eval"]) {
        const mode = stage === "parse" ? "parse" : "eval-sync";
        let r, j;
        {
          const skipped = {
            outcome: {
              failure: "lone UTF-16 surrogate unsupported by Rust JSON",
            },
            samples_us: [],
          };
          const workers = incompatible
            ? [js]
            : index % 2
              ? [js, rust]
              : [rust, js];
          const pilot = new Map();
          for (const w of workers) {
            if (stage === "eval" && parseAvailable.get(w) === false) {
              pilot.set(w, {outcome: {failure: "Evaluation unavailable: expression did not parse"}, samples_us: []});
              continue;
            }
            pilot.set(
              w,
              await w.request(
                {
                  ...c.request,
                  mode,
                  warmup: config.warmup,
                  iterations: 1,
                  samples: 1,
                },
                20000,
              ),
            );
            if (stage === "parse") parseAvailable.set(w, pilot.get(w).outcome.undefined === true);
          }
          const measured = new Map();
          for (const w of workers) {
            measured.set(w, await measureCalibrated(w, {...c.request, mode}, config, pilot.get(w)));
          }
          r = incompatible ? skipped : measured.get(rust);
          j = measured.get(js);
        }
        const stagePasses = outcome => stage === "parse"
          ? outcome.undefined === true || (Boolean(outcome.code) && passes(c.spec, outcome))
          : passes(c.spec, outcome);
        const rustPass = stagePasses(r.outcome),
          jsPass = stagePasses(j.outcome);
        const comparable =
          rustPass &&
          jsPass &&
          r.samples_us.length > 0 &&
          j.samples_us.length > 0;
        const rust_us = r.samples_us.length ? mean(r.samples_us) : null,
          js_us = j.samples_us.length ? mean(j.samples_us) : null;
        result.rows.push({
          id: c.id,
          stage,
          expr: c.request.expr,
          iterations: {rust: r.iterations ?? 0, js: j.iterations ?? 0},
          rust: r,
          js: j,
          rustPass,
          jsPass,
          comparable,
          status: comparable
            ? "OK"
            : `Rust: ${rustPass ? "OK" : "FAIL"}; JS: ${jsPass ? "OK" : "FAIL"}`,
          rust_us,
          js_us,
          delta_us: comparable ? js_us - rust_us : null,
          ratio: comparable ? js_us / rust_us : null,
          percent: comparable ? ((js_us - rust_us) / js_us) * 100 : null,
        });
      }
      if ((index + 1) % 100 === 0)
        console.log(`${index + 1}/${cases.length} ${c.id}`);
      fs.writeFileSync(
        path.join(output, "progress.json"),
        JSON.stringify({
          completed: index + 1,
          total: cases.length,
          last: c.id,
        }),
      );
    }
  } finally {
    rust.close();
    js.close();
  }
  fs.writeFileSync(path.join(output, "report.html"), report(result));
  fs.writeFileSync(
    path.join(output, "results.json"),
    JSON.stringify(result, null, 2),
  );
  console.log(JSON.stringify(result.summary, null, 2));
}
module.exports = {
  measureCalibrated,
  Worker,
  loadCases,
  passes,
  mean,
  median,
  report,
  hasLoneSurrogate,
};
if (require.main === module) {
  (process.argv.includes("--worker") ? jsWorker() : main()).catch((error) => {
    console.error(error);
    process.exitCode = 1;
  });
}
