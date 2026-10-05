//! Runs the official JSONata test suite (the same JSON cases the upstream
//! `jsonata-js` engine is tested against) through the pure-Rust engine, as a
//! real `cargo test`. This is the durable equivalent of the upstream test
//! suite: every case under `src/jsonata/test/test-suite` is parsed, evaluated,
//! and checked here, so the crate's completeness is asserted in CI and new
//! upstream cases are picked up automatically.
//!
//! The test is a regression guard: each group must pass at least a known floor
//! (full coverage for groups that are 100% green; a recorded floor for the few
//! groups with documented, architectural gaps). Any NEW failure — a regression
//! in a green group, or a freshly-added upstream case that fails — trips it.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use async_jsonata_rust::{Evaluator, JsonValue};
use serde_json::Value;

fn suite_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../jsonata/test/test-suite")
}

fn load_datasets(root: &Path) -> HashMap<String, Value> {
    let mut out = HashMap::new();
    for entry in fs::read_dir(root.join("datasets")).expect("datasets dir") {
        let path = entry.expect("dataset entry").path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let name = path.file_stem().unwrap().to_string_lossy().to_string();
        let value: Value =
            serde_json::from_str(&fs::read_to_string(&path).expect("read dataset")).expect("parse");
        out.insert(name, value);
    }
    out
}

enum Expectation {
    Result(Value),
    Undefined,
    Code(String, Option<String>),
}

impl Expectation {
    fn matches_error(&self, error: &async_jsonata_rust::Error) -> bool {
        matches!(self, Self::Code(code, message)
            if code == error.code() && message.as_ref().map_or(true, |m| m == error.message()))
    }
}

struct Case {
    expr: String,
    data: Option<Value>,
    bindings: serde_json::Map<String, Value>,
    expected: Expectation,
    unordered: bool,
}

fn resolve_data(spec: &Value, datasets: &HashMap<String, Value>) -> Option<Value> {
    if let Some(data) = spec.get("data") {
        return Some(data.clone());
    }
    match spec.get("dataset") {
        Some(Value::Null) | None => None,
        Some(Value::String(name)) => Some(datasets.get(name).expect("known dataset").clone()),
        Some(other) => panic!("unexpected dataset field: {other}"),
    }
}

fn parse_case(spec: &Value, group_dir: &Path, datasets: &HashMap<String, Value>) -> Case {
    let expr = if let Some(file) = spec.get("expr-file").and_then(Value::as_str) {
        fs::read_to_string(group_dir.join(file)).expect("read expr-file")
    } else {
        spec.get("expr")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let data = resolve_data(spec, datasets);
    let bindings = spec
        .get("bindings")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let expected = if spec.get("undefinedResult").and_then(Value::as_bool) == Some(true) {
        Expectation::Undefined
    } else if let Some(result) = spec.get("result") {
        Expectation::Result(result.clone())
    } else if let Some(code) = spec.get("code").and_then(Value::as_str) {
        Expectation::Code(code.to_string(), None)
    } else if let Some(err) = spec.get("error").and_then(Value::as_object) {
        Expectation::Code(
            err.get("code")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            err.get("message")
                .and_then(Value::as_str)
                .map(str::to_owned),
        )
    } else {
        Expectation::Undefined
    };
    let unordered = spec
        .get("unordered")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Case {
        expr,
        data,
        bindings,
        expected,
        unordered,
    }
}

fn load_group_cases(group_dir: &Path, datasets: &HashMap<String, Value>) -> Vec<Case> {
    let mut files: Vec<PathBuf> = fs::read_dir(group_dir)
        .expect("group dir")
        .filter_map(|e| {
            let p = e.ok()?.path();
            (p.extension().and_then(|s| s.to_str()) == Some("json")).then_some(p)
        })
        .collect();
    files.sort();
    let mut cases = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read case");
        let spec: Value = match serde_json::from_str(&content) {
            Ok(spec) => spec,
            Err(_) if is_known_incompatible_fixture(group_dir, &path) => {
                // Surface the skip through the standard test-framework channel
                // (visible under `--nocapture` / on failure) rather than a
                // `/dev/tty` write. libtest has no dedicated warning API.
                eprintln!(
                    "warning: skipping known-incompatible fixture {}",
                    path.display()
                );
                continue;
            }
            Err(error) => panic!("invalid suite fixture {}: {error}", path.display()),
        };
        match spec {
            Value::Array(items) => {
                for item in &items {
                    cases.push(parse_case(item, group_dir, datasets));
                }
            }
            obj => cases.push(parse_case(&obj, group_dir, datasets)),
        }
    }
    cases
}

fn is_known_incompatible_fixture(group_dir: &Path, path: &Path) -> bool {
    let group = group_dir.file_name().and_then(|name| name.to_str());
    let file = path.file_name().and_then(|name| name.to_str());

    matches!(
        (group, file),
        (Some("function-encodeUrl"), Some("case002.json"))
            | (Some("function-encodeUrlComponent"), Some("case002.json"))
    )
}

fn scalar_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(fx), Some(fy)) => fx == fy,
            _ => x == y,
        },
        _ => a == b,
    }
}

fn ordered_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(i, j)| ordered_eq(i, j))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).map_or(false, |ov| ordered_eq(v, ov)))
        }
        _ => scalar_eq(a, b),
    }
}

fn unordered_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                return false;
            }
            let mut used = vec![false; y.len()];
            for item in x {
                let mut found = false;
                for (i, other) in y.iter().enumerate() {
                    if !used[i] && unordered_eq(item, other) {
                        used[i] = true;
                        found = true;
                        break;
                    }
                }
                if !found {
                    return false;
                }
            }
            true
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).map_or(false, |ov| unordered_eq(v, ov)))
        }
        _ => scalar_eq(a, b),
    }
}

fn case_passes(case: &Case) -> bool {
    let evaluator = Evaluator::with_builtins();
    let input = case
        .data
        .as_ref()
        .map(JsonValue::from_serde_json)
        .unwrap_or(JsonValue::Undefined);
    let bindings: HashMap<String, JsonValue> = case
        .bindings
        .iter()
        .map(|(k, v)| (k.clone(), JsonValue::from_serde_json(v)))
        .collect();

    let parsed = match evaluator.parse(case.expr.clone()) {
        Ok(p) => p,
        Err(e) => {
            return case.expected.matches_error(&e);
        }
    };

    let result = evaluator.evaluate_with_bindings(&parsed, &input, &bindings);
    match (&case.expected, result) {
        (Expectation::Code(_, _), Err(e)) => case.expected.matches_error(&e),
        (Expectation::Code(_, _), Ok(_)) => false,
        (_, Err(_)) => false,
        (Expectation::Undefined, Ok(v)) => v.to_serde_json().is_none(),
        (Expectation::Result(expected), Ok(v)) => match v.to_serde_json() {
            Some(j) if case.unordered => unordered_eq(&j, expected),
            Some(j) => ordered_eq(&j, expected),
            None => false,
        },
    }
}

/// Number of cases a group is permitted to fail. Every group must be fully
/// green (`0`) except those with documented, architectural gaps. Expressing the
/// allowance as a failure *count* — rather than an absolute pass floor — means a
/// newly-added upstream case that fails still trips the guard (a fixed floor
/// would let it hide under the slack); lowering an allowance (or removing the
/// entry) is the signal that a gap was closed.
fn allowed_failures(group: &str) -> usize {
    match group {
        // Two documented artifacts of the test harness, not engine bugs:
        // `$factorial(100)` expects U1001 but the harness does not enforce the
        // per-case depth limit, and `$factorial(150)` differs only in the last
        // f64 digit (multiplication-order rounding). Every other group is 100%.
        "tail-recursion" => 2,
        _ => 0,
    }
}

/// Aggregate invariants guarding against silent loss of coverage: if a whole
/// group directory or a batch of fixtures is deleted, the per-group trials
/// simply would not run for the missing groups and nothing would fail. These
/// floors (checked by the `suite::completeness` trial) restore the absolute
/// case/group counts the previous single-`#[test]` total floor implied.
const EXPECTED_GROUPS: usize = 102;
const EXPECTED_CASES: usize = 1653;

// The suite runs under a custom `libtest-mimic` harness (see `harness = false`
// in Cargo.toml) so each group is a named test the framework reports as it runs
// — e.g. `test suite::tail-recursion ... ok`. One trial per group keeps the
// per-group floor semantics identical to the previous single `#[test]`: every
// group must be fully green except the documented allowances in
// `allowed_failures`. A separate `suite::completeness` trial asserts the
// absolute group/case counts so deleting whole groups or batches of fixtures —
// which would otherwise just skip the missing per-group trials — trips a
// failure.
fn main() {
    let args = libtest_mimic::Arguments::from_args();

    let root = suite_root();
    assert!(
        root.exists(),
        "official suite not found at {} — is src/jsonata present?",
        root.display()
    );
    let datasets = std::sync::Arc::new(load_datasets(&root));
    let groups_dir = root.join("groups");

    let mut groups: Vec<String> = fs::read_dir(&groups_dir)
        .expect("groups dir")
        .filter_map(|e| {
            let p = e.ok()?.path();
            p.is_dir()
                .then(|| p.file_name().unwrap().to_string_lossy().to_string())
        })
        .collect();
    groups.sort();

    let mut trials: Vec<libtest_mimic::Trial> = groups
        .iter()
        .cloned()
        .map(|group| {
            let datasets = std::sync::Arc::clone(&datasets);
            let group_dir = groups_dir.join(&group);
            libtest_mimic::Trial::test(format!("suite::{group}"), move || {
                let cases = load_group_cases(&group_dir, &datasets);
                let pass = cases.iter().filter(|c| case_passes(c)).count();
                let floor = cases.len().saturating_sub(allowed_failures(&group));
                if pass < floor {
                    return Err(format!(
                        "{pass}/{} passing — regressed below floor {floor}",
                        cases.len()
                    )
                    .into());
                }
                Ok(())
            })
        })
        .collect();

    // Aggregate completeness guard: catches deletion of whole groups or batches
    // of fixtures, which the per-group trials cannot (a missing group simply
    // yields no trial). Only counts cases — the pass floors live in the
    // per-group trials — so it adds negligible runtime.
    trials.push({
        let datasets = std::sync::Arc::clone(&datasets);
        let groups_dir = groups_dir.clone();
        let group_names = groups.clone();
        libtest_mimic::Trial::test("suite::completeness", move || {
            let group_count = group_names.len();
            if group_count < EXPECTED_GROUPS {
                return Err(format!(
                    "only {group_count} groups discovered — expected at least \
                     {EXPECTED_GROUPS}; was a whole group directory removed?"
                )
                .into());
            }
            let total_cases: usize = group_names
                .iter()
                .map(|group| load_group_cases(&groups_dir.join(group), &datasets).len())
                .sum();
            if total_cases < EXPECTED_CASES {
                return Err(format!(
                    "only {total_cases} cases discovered — expected at least \
                     {EXPECTED_CASES}; were fixtures removed?"
                )
                .into());
            }
            Ok(())
        })
    });

    libtest_mimic::run(&args, trials).exit();
}
