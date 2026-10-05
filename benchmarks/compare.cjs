const fs = require("node:fs");
const assert = require("node:assert/strict");
const { mean, median } = require("./run.cjs");
const root = "benchmarks/results";
const read = (file) => JSON.parse(fs.readFileSync(`${root}/${file}`));
const before = read("results.json");
const after = read("optimized/results.json");
const baseline = read("diagnostics-before.json");
const executor = read("diagnostics-executor.json");
const final = read("diagnostics-after.json");
assert.deepEqual(
  before.rows.map((r) => r.id),
  after.rows.map((r) => r.id),
);
const oldRows = new Map(before.rows.map((r) => [r.id, r]));
const pairs = after.rows.filter(
  (r) => r.comparable && oldRows.get(r.id).comparable,
);
const speedups = pairs.map((r) => oldRows.get(r.id).rust_us / r.rust_us);
const metrics = {
  total: after.rows.length,
  paired: pairs.length,
  baseline_js_rust: before.summary.ratio,
  optimized_js_rust: after.summary.ratio,
  rust_speedup: { mean: mean(speedups), median: median(speedups) },
  baseline_worker_overhead_us: baseline.summary.median_worker_overhead_us,
  optimized_worker_overhead_us: executor.summary.median_worker_overhead_us,
};
const escape = (v) =>
  String(v).replace(
    /[&<>"']/g,
    (c) =>
      ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[
        c
      ],
  );
const fmt = (v) => (Number.isFinite(v) ? v.toFixed(3) : "—");
const table = (headers, rows) =>
  `<table><thead><tr>${headers.map((h) => `<th>${escape(h)}</th>`).join("")}</tr></thead><tbody>${rows.map((row) => `<tr>${row.map((v) => `<td>${escape(v)}</td>`).join("")}</tr>`).join("")}</tbody></table>`;
const diagnosticRows = baseline.rows.map((old) => {
  const current = final.rows.find((r) => r.id === old.id);
  assert(current, `Missing diagnostic ${old.id}`);
  return [
    old.id,
    fmt(old.times.parse.mean_us),
    fmt(current.times.parse.mean_us),
    fmt(old.times["eval-sync"].mean_us),
    fmt(current.times["eval-sync"].mean_us),
    fmt(old.times["eval-async"].mean_us),
    fmt(current.times["eval-async"].mean_us),
  ];
});
const allRows = after.rows.map((r) => {
  const old = oldRows.get(r.id);
  return [
    r.id,
    fmt(old.rust_us),
    fmt(r.rust_us),
    fmt(r.js_us),
    fmt(old.comparable && r.comparable ? old.rust_us / r.rust_us : null),
    fmt(r.ratio),
    r.status,
  ];
});
const html = `<!doctype html><html lang="ru"><meta charset="utf-8"><title>JSONata: причины и оптимизация</title><style>body{font:15px system-ui;background:#101827;color:#e4eaf4;margin:30px}h1,h2,a{color:#70d8cc}table{border-collapse:collapse;width:100%;font-size:13px;margin:20px 0}td,th{padding:8px;border-bottom:1px solid #33445c;text-align:left}th{background:#213148;cursor:pointer}input{padding:12px;width:400px}code{color:#aadbd5}p{max-width:1100px}</style><h1>JSONata: почему Rust был медленнее</h1><p>В исходном sync-фасаде каждый evaluate создавал и завершал OS-поток. Tokio в этом пути отсутствует. Диагностическая медиана разницы sync/async evaluation: <b>${fmt(metrics.baseline_worker_overhead_us)} µs</b>. После ready-first пути: <b>${fmt(metrics.optimized_worker_overhead_us)} µs</b>. Сравнение выполнено на 18 выражениях, 7 серий; парсинг и evaluate измерялись отдельно.</p><p>Теперь первый poll выполняется на вызывающем потоке. Готовый future возвращает результат сразу. Pending продолжает тот же future на worker; один forwarding waker сохраняет уведомления. Это также работает для завершающейся рекурсии — отдельный дублирующий синхронный интерпретатор не требуется. Дополнительно убрана новая HashMap приоритетов операторов из каждого parse; приоритеты определяются статически. Новых зависимостей нет.</p><h2>Полный набор: до / после</h2><p>Всего ${metrics.total} кейсов; ${metrics.paired} сравнимых пар. Медианный выигрыш Rust относительно исходного Rust: <b>${fmt(metrics.rust_speedup.median)}×</b>; среднее отношений: <b>${fmt(metrics.rust_speedup.mean)}×</b>. Отношение JS/Rust: медиана <b>${fmt(metrics.baseline_js_rust.median)} → ${fmt(metrics.optimized_js_rust.median)}×</b>, среднее <b>${fmt(metrics.baseline_js_rust.mean)} → ${fmt(metrics.optimized_js_rust.mean)}×</b>. JS/Rust &gt; 1 означает, что Rust быстрее.</p><p>Измеряется parse + evaluate; 5 серий с адаптивными повторами. Каждый сравнимый кейс имеет одинаковый вес. До и после — последовательные локальные прогоны, не одновременно на одном и том же CPU. Строгие числовые расхождения, неподдерживаемые суррогаты и незавершающиеся запросы видны в таблице, но исключены из агрегатов. <a href="report.html">Исходный отчёт</a> · <a href="optimized/report.html">Новый отчёт с результатами и выражениями</a></p><h2>Диагностика: микросекунды на вызов</h2>${table(["Кейс", "Parse до", "Parse после", "Sync eval до", "Sync eval после", "Async eval до", "Async eval после"], diagnosticRows)}<h2>Все тесты</h2><input id="filter" placeholder="Поиск теста или статуса">${table(["Кейс", "Rust до µs", "Rust после µs", "JS после µs", "Rust до / после ×", "JS / Rust после ×", "Статус"], allRows)}<script>const tables=[...document.querySelectorAll('table')];const all=tables.at(-1).querySelector('tbody');document.querySelector('#filter').oninput=e=>{for(const row of all.rows)row.hidden=!row.textContent.toLowerCase().includes(e.target.value.toLowerCase())};for(const table of tables){const body=table.querySelector('tbody');for(const [i,header] of [...table.querySelectorAll('th')].entries()){let ascending=true;header.onclick=()=>{const rows=[...body.rows];rows.sort((a,b)=>{const x=a.cells[i].textContent,y=b.cells[i].textContent,nx=Number(x),ny=Number(y);return (Number.isFinite(nx)&&Number.isFinite(ny)?nx-ny:x.localeCompare(y))*(ascending?1:-1)});rows.forEach(r=>body.append(r));ascending=!ascending}}}</script></html>`;
fs.writeFileSync(`${root}/optimization.html`, html);
fs.writeFileSync(
  `${root}/optimization-summary.json`,
  JSON.stringify(metrics, null, 2),
);
console.log(JSON.stringify(metrics, null, 2));
