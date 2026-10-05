const fs = require("node:fs");
const assert = require("node:assert/strict");
const root = "benchmarks/results";
const read = (p) => JSON.parse(fs.readFileSync(`${root}/${p}`));
const before = read("chain-before.json");
const after = read("chain-after.json");
const allocBefore = read("chain-allocations-before.json");
const allocAfter = read("chain-allocations-after.json");
const suite = read("closures/results.json");
const oldSuite = read("optimized/results.json");
const original = oldSuite.rows.find(
  (r) => r.id === "function-applications/case014.json",
);
const example = suite.rows.find(
  (r) => r.id === "function-applications/case014.json",
);
const error = suite.rows.find((r) => r.id === "function-assert/case000.json");
assert.deepEqual(error.rust.outcome, error.js.outcome);
assert.equal(error.rust.outcome.message, "Too Expensive");
assert.equal(example.rust.outcome.value, "225");
assert.equal(example.js.outcome.value, "225");
const escape = (v) =>
  String(v).replace(
    /[&<>"']/g,
    (c) =>
      ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[
        c
      ],
  );
const fmt = (n) => (Number.isFinite(n) ? n.toFixed(3) : "—");
const table = (headers, rows) =>
  `<table><thead><tr>${headers.map((h) => `<th>${escape(h)}</th>`).join("")}</tr></thead><tbody>${rows.map((row) => `<tr>${row.map((v) => `<td>${escape(v)}</td>`).join("")}</tr>`).join("")}</tbody></table>`;
const timings = before.rows.map((old) => {
  const row = after.rows.find((r) => r.id === old.id);
  assert(row);
  return [
    old.id,
    fmt(old.mean_us),
    fmt(row.mean_us),
    fmt(old.mean_us / row.mean_us),
    JSON.stringify(old.samples_us.map((n) => Number(n.toFixed(3)))),
    JSON.stringify(row.samples_us.map((n) => Number(n.toFixed(3)))),
  ];
});
const allocations = allocBefore.map((old) => {
  const row = allocAfter.find((r) => r.stage === old.stage);
  assert(row);
  return [
    old.stage,
    old.allocations_per_op,
    row.allocations_per_op,
    old.allocated_bytes_per_op,
    row.allocated_bytes_per_op,
  ];
});
const result = {
  timings: before.rows.map((old) => ({
    stage: old.id,
    before_us: old.mean_us,
    after_us: after.rows.find((r) => r.id === old.id).mean_us,
    speedup: old.mean_us / after.rows.find((r) => r.id === old.id).mean_us,
  })),
  allocations: allocBefore.map((old) => ({
    stage: old.stage,
    before: old,
    after: allocAfter.find((r) => r.stage === old.stage),
  })),
  full_case: {
    before_rust_us: original.rust_us,
    after_rust_us: example.rust_us,
    after_js_us: example.js_us,
  },
  error: error.rust.outcome,
};
const html = `<!doctype html><html lang="ru"><meta charset="utf-8"><title>JSONata: стоимость шагов и замыканий</title><style>body{font:15px system-ui;margin:30px;background:#101827;color:#e4eaf4}h1,h2,a{color:#70d8cc}table{border-collapse:collapse;width:100%;font-size:13px;margin:20px 0}td,th{padding:9px;border-bottom:1px solid #33445c;text-align:left}th{background:#213148}p{max-width:1100px}pre{white-space:pre-wrap;background:#213148;padding:18px;border-radius:10px}td{overflow-wrap:anywhere}</style><h1>Цена создания следующего шага</h1><pre>${escape(example.expr)}</pre><p>Результат обеих реализаций: "225". В этом выражении reduce выполняет два шага сборки композиции; затем вызывается готовая цепочка. Мы отдельно измерили parse, сборку, вызов, evaluation с готовым AST и полный parse + evaluate. Сборка требует копий лямбд и окружений; одно await само по себе не требует переключения OS-потока, если future готов.</p><h2>Что изменено</h2><p>Неизменяемые AST тела, имена аргументов, сигнатуры и захваченные данные лямбды разделяются через Arc при перепривязке и вызовах. Реестр функций разделяется между всеми лямбдами; изменение копии реестра использует copy-on-write. Контекст trampoline и композиции клонирует Arc вместо копирования документа. Reduce перемещает аккумулятор и элементы в следующий вызов; полный массив сохраняется только для callback с четвёртым аргументом. Локальная таблица параметров и boxed futures ещё создаются на каждом шаге.</p><h2>Время по стадиям, микросекунды</h2>${table(["Стадия", "Среднее до µs", "Среднее после µs", "До / после ×", "Все серии до", "Все серии после"], timings)}<p>Измерения выполнялись отдельным release-worker без счётчика аллокаций. 10 warmup, 7 серий с целью 20 мс; 3–2000 повторов. В invoke-chain композиция создаётся вне таймера, в evaluation AST разобран вне таймера. Подготовка входа и сериализация вне таймера. Разные стадии и прогоны могут иметь разную нагрузку и частоту CPU; среднее полного цикла не обязано точно равняться сумме средних отдельных стадий. Parser не изменялся в этой оптимизации: число его аллокаций осталось тем же.</p><h2>Аллокации на операцию</h2>${table(["Стадия", "Аллокаций до", "Аллокаций после", "Запрошено байт до", "Запрошено байт после"], allocations)}<p>Отдельная программа со счётчиком GlobalAlloc: 5 warmup и 50 повторов. Считаются alloc/realloc и суммарно запрошенные байты; это не пиковая память и не объём оставшейся живой памяти. Времена этой программы не используются для сравнительного бенчмарка.</p><h2>Полный официальный тест</h2><p>Rust до: ${fmt(original.rust_us)} µs; Rust после: ${fmt(example.rust_us)} µs; JS после: ${fmt(example.js_us)} µs. Основной оставшийся участок — parse: он делает 4286 аллокаций, запрашивая 268897 байт для этого выражения. При повторной обработке данных готовый Expression позволяет измерять и использовать только evaluation.</p><p>Полный прогон: ${suite.rows.length} кейсов, ${suite.summary.comparable} сравнимых; медиана JS/Rust ${fmt(suite.summary.ratio.median)}×, среднее отношений ${fmt(suite.summary.ratio.mean)}×. <a href="closures/report.html">Все тесты и новые полные ошибки</a></p><h2>Исправленная ошибка assert</h2><pre>${escape(JSON.stringify(error.rust.outcome, null, 2))}</pre><p>Rust и JS возвращают одинаковые code, message, position и token. Метаданные больше не дописываются в message; исходная позиция сохраняется через вложенные лямбды. Официальный harness и бенчмарк проверяют ожидаемый message, если он указан в fixture. Новых зависимостей нет.</p></html>`;
fs.writeFileSync(`${root}/chain-analysis.html`, html);
fs.writeFileSync(`${root}/chain-summary.json`, JSON.stringify(result, null, 2));
console.log(JSON.stringify(result, null, 2));
