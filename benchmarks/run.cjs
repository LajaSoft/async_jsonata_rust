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
    .replace(/[ \t]+$/gm, (whitespace) =>
      Array.from(whitespace, (c) => (c === " " ? "&#32;" : "&#9;")).join(""),
    )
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
    );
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
    const run = async (captureMetadata = false) => {
      try {
        const v = await jsonata(r.expr).evaluate(r.data, r.bindings);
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
      for (let i = 0; i < r.iterations; i++) await run();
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
  const valid = result.rows.filter((r) => r.comparable);
  const stats = (key) => ({
    mean: mean(valid.map((r) => r[key])),
    median: median(valid.map((r) => r[key])),
  });
  result.summary = {
    total: result.rows.length,
    comparable: valid.length,
    ratio: stats("ratio"),
    delta_us: stats("delta_us"),
    percent: stats("percent"),
  };
  const fmt = (n) => (Number.isFinite(n) ? n.toFixed(3) : "—");
  const rows = result.rows
    .map(
      (r) =>
        `<tr><td>${escape(r.id)}</td><td>${escape(r.status)}</td><td>${fmt(r.rust_us)}</td><td>${fmt(r.js_us)}</td><td>${fmt(r.delta_us)}</td><td>${fmt(r.percent)}</td><td>${fmt(r.ratio)}</td><td>${r.iterations}</td><td><details><summary>Expression / outcomes</summary><pre>${escape(r.expr)}\nRust: ${escape(JSON.stringify(r.rust.outcome))}\nJS: ${escape(JSON.stringify(r.js.outcome))}</pre></details></td></tr>`,
    )
    .join("");
  return `<!doctype html><html lang="ru"><meta charset="utf-8"><title>JSONata Rust / JS benchmark</title><style>body{font:15px system-ui;margin:30px;background:#101827;color:#e4eaf4}h1{color:#70d8cc}.cards{display:flex;gap:24px;flex-wrap:wrap}.cards p{background:#213148;padding:20px;border-radius:12px}table{border-collapse:collapse;width:100%;font-size:13px}th,td{padding:9px;border-bottom:1px solid #33445c;text-align:left}th{position:sticky;top:0;background:#213148;cursor:pointer}pre{white-space:pre-wrap;max-width:600px}input{padding:12px;width:400px;margin:20px 0}small{color:#bac8dc}</style><h1>JSONata: Rust vs JavaScript</h1><p>${escape(result.date)} · Rust ${escape(result.rustVersion)} · Node ${escape(result.nodeVersion)} · JSONata ${escape(result.jsonataVersion)}</p><p>${escape(result.cpu)} · ${escape(result.platform)} · Rust release</p><div class="cards"><p>Сравнимые тесты<br><b>${valid.length} / ${result.rows.length}</b></p><p>JS / Rust, медиана<br><b>${fmt(result.summary.ratio.median)}×</b></p><p>JS / Rust, среднее<br><b>${fmt(result.summary.ratio.mean)}×</b></p><p>Разница JS − Rust<br>медиана ${fmt(result.summary.delta_us.median)} µs<br>среднее ${fmt(result.summary.delta_us.mean)} µs</p><p>Ускорение Rust: (JS − Rust) / JS<br>медиана ${fmt(result.summary.percent.median)}%<br>среднее ${fmt(result.summary.percent.mean)}%</p></div><p>Полный цикл: parse + evaluate; вход и bindings подготовлены заранее. Прогрев: ${result.config.warmup}. ${result.config.samples} серий с целевой длительностью ${result.config.targetMs} мс на движок (адаптивно, ${result.config.minIterations}–${result.config.maxIterations} повторов). Среднее время теста = среднее времён серий. Отношение &gt; 1 означает, что Rust быстрее. Каждый корректный тест имеет одинаковый вес в общей статистике; ожидаемые ошибки включены. Несовпадения, таймауты, неподдерживаемые UTF-16-суррогаты показаны ниже и исключены из агрегатов. Числа сравниваются точно; различия в последних разрядах float тоже исключены. depth/timelimit из fixtures не применяются; внешний лимит запроса защищает от зависаний. Rust использует синхронный фасад async evaluator, JS await. Время сериализации, IPC и запуска процессов исключено. Последовательные измерения, чередование порядка движков по тестам. Это локальный прогон, результаты зависят от нагрузки машины.</p><input id="filter" placeholder="Поиск теста или статуса"><table><thead><tr>${["Тест", "Статус", "Rust µs", "JS µs", "JS − Rust µs", "Rust быстрее %", "JS / Rust ×", "Повторов / серия", "Подробности"].map((x) => `<th>${x}</th>`).join("")}</tr></thead><tbody>${rows}</tbody></table><script>const body=document.querySelector('tbody');document.querySelector('#filter').oninput=e=>{for(const r of body.rows)r.hidden=!r.textContent.toLowerCase().includes(e.target.value.toLowerCase())};document.querySelectorAll('th').forEach((h,i)=>{let asc=true;h.onclick=()=>{const rs=[...body.rows];rs.sort((a,b)=>{const x=a.cells[i].textContent,y=b.cells[i].textContent;return (i>1&&i<8?parseFloat(x)-parseFloat(y):x.localeCompare(y))*(asc?1:-1)});rs.forEach(r=>body.append(r));asc=!asc}})</script></html>`;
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
    assert.equal(r.summary.ratio.mean, 2);
    console.log("Benchmark self-tests passed");
    return;
  }
  const config = {
    warmup: 5,
    samples: 5,
    targetMs: 10,
    minIterations: 3,
    maxIterations: 10000,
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
    for (const [index, c] of cases.entries()) {
      // serde_json cannot represent lone UTF-16 surrogates. Never silently repair fixtures.
      const incompatible = hasLoneSurrogate(c.request);
      let iterations = 0,
        r,
        j;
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
        for (const w of workers)
          pilot.set(
            w,
            await w.request(
              {
                ...c.request,
                warmup: config.warmup,
                iterations: 1,
                samples: 1,
              },
              20000,
            ),
          );
        const slowest = Math.max(
          ...[...pilot.values()].flatMap((v) => v.samples_us),
        );
        iterations =
          Number.isFinite(slowest) && slowest > 0
            ? Math.min(
                config.maxIterations,
                Math.max(
                  config.minIterations,
                  Math.ceil((config.targetMs * 1000) / slowest),
                ),
              )
            : config.minIterations;
        const measured = new Map();
        for (const w of workers) {
          const p = pilot.get(w);
          measured.set(
            w,
            p.outcome.failure
              ? p
              : await w.request(
                  {
                    ...c.request,
                    warmup: 0,
                    iterations,
                    samples: config.samples,
                  },
                  Math.max(
                    20000,
                    ((iterations * slowest * config.samples) / 1000) * 5,
                  ),
                ),
          );
        }
        r = incompatible ? skipped : measured.get(rust);
        j = measured.get(js);
      }
      const rustPass = passes(c.spec, r.outcome),
        jsPass = passes(c.spec, j.outcome);
      const comparable =
        rustPass &&
        jsPass &&
        r.samples_us.length > 0 &&
        j.samples_us.length > 0;
      const rust_us = r.samples_us.length ? mean(r.samples_us) : null,
        js_us = j.samples_us.length ? mean(j.samples_us) : null;
      result.rows.push({
        id: c.id,
        expr: c.request.expr,
        iterations,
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
