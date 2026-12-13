use async_jsonata_rust::types::FunctionContext;
use async_jsonata_rust::{
    ArrayElements, Evaluator, FunctionRegistry, JsonArray, JsonCallable, JsonError, JsonFunction,
    JsonValue,
};
use futures::future::BoxFuture;
use serde_json::json;
use std::{
    any::Any,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

fn run(
    ev: &Evaluator,
    source: &str,
    input: &JsonValue,
) -> Result<JsonValue, Box<async_jsonata_rust::Error>> {
    ev.evaluate(&ev.parse(source).unwrap(), input)
        .map_err(Box::new)
}

#[test]
fn reductions_match_materialized_sequences() {
    let ev = Evaluator::with_builtins();
    let input = JsonValue::from_serde_json(&json!({"items":[-1,0,1,2,3]}));
    for producer in [
        "[1..9][$%2=0]",
        "[1..5][[0,0,-1]]",
        "[1..9][$>3][$<8]",
        "items[$>1]",
        "items[$>100]",
        "items[$=2]",
        "$map([1..5],function($x){$x%2=0 ? $x})",
        "$map([1],function($x){[$x,2,3]})",
        "$map([1],function($x){[$x,2,3]})[]",
        "$map([1..4],function($v,$i,$a){$v+$i+$count($a)})",
        "$map([], $string)",
        "$map(missing, $string)",
        "$filter([1..9],function($v){$v>1})",
        "[1..3] ~> $map(function($x){$x+1})",
        "[1..3] ~> $filter(function($x){false})",
        "$map([1..3],function($x){$string($x)})",
        "$filter([[1,2,3]],function($x){true})",
        "$map(2,function($n){$n*2})",
    ] {
        for op in ["count", "sum", "average", "min", "max"] {
            let expected = run(&ev, &format!("($a:={producer}; ${op}($a))"), &input);
            for expr in [
                format!("${op}({producer})"),
                format!("{producer} ~> ${op}()"),
            ] {
                let actual = run(&ev, &expr, &input);
                match (&actual, &expected) {
                    (Ok(a), Ok(b)) => assert_eq!(a, b, "{expr}"),
                    (Err(a), Err(b)) => {
                        assert_eq!((a.code(), a.message()), (b.code(), b.message()), "{expr}")
                    }
                    _ => panic!("{expr}: {actual:?} vs {expected:?}"),
                }
            }
        }
    }
}

#[test]
fn callbacks_keep_indices_and_input_across_holes() {
    let mut slots = ArrayElements::sparse(1_000_000);
    assert!(slots.set_slot(3, Some(JsonValue::Number(7.0))));
    assert!(slots.set_slot(900_000, Some(JsonValue::Number(11.0))));
    let input = JsonValue::Array(JsonArray::from_elements(slots, false, false));
    let ev = Evaluator::with_builtins();
    for (expr, expected) in [
        ("$sum($map($,function($v,$i,$a){$i+$count($a)}))", 2900003.0),
        ("$count($filter($,function($v,$i){$i>5}))", 1.0),
        ("$sum($[$>7])", 11.0),
        ("$map($,function($v,$i){$i})[-1]", 900000.0),
    ] {
        assert_eq!(
            run(&ev, expr, &input).unwrap(),
            JsonValue::Number(expected),
            "{expr}"
        );
    }
}

#[test]
fn index_selection_and_callback_errors() {
    let ev = Evaluator::with_builtins();
    for (expr, expected) in [
        ("[1..10][$%2=0][1]", json!(4)),
        ("[1..10][$%2=0][-1]", json!(10)),
        ("$map([1..4],function($v){[$v,0]})[0]", json!([1, 0])),
        ("$filter([1..9],function($n){$n>4})[-1]", json!(9)),
        ("$map([1..5],function($n){$n>3?$n})[0]", json!(4)),
    ] {
        assert_eq!(
            run(&ev, expr, &JsonValue::Null).unwrap().to_serde_json(),
            Some(expected),
            "{expr}"
        );
    }
    assert!(run(&ev, "[1..5][$>2][9]", &JsonValue::Null)
        .unwrap()
        .is_undefined());
    for expr in [
        "$map([1..3],function($n){$n=3?$error('late'):$n})[0]",
        "$sum($map([1..3],function($n){$n=3?$error('late'):'bad'}))",
        "$count($filter([1..3],function($n){$n=3?$error('late'):true}))",
    ] {
        let err = run(&ev, expr, &JsonValue::Null).unwrap_err();
        assert_eq!(err.code(), "D3137", "{expr}: {err:?}");
        assert!(err.message().contains("late"));
    }
    let err = run(&ev, "$sum($map([1..2], $string))", &JsonValue::Null).unwrap_err();
    assert_eq!(err.code(), "T0412");
    assert_eq!(err.token(), Some(&json!("sum")));
    assert_eq!(err.position(), Some(5));
}

#[test]
fn registry_and_lexical_overrides_are_observed() {
    let mut registry = FunctionRegistry::with_builtins();
    registry.insert("count", registry.get("sum").unwrap().clone());
    let ev = Evaluator::new(registry);
    for (expr, expected) in [
        ("$count([2..6][$>3])", 15.0),
        ("[2..6][$>3] ~> $count()", 15.0),
        ("($count:=function($a){99}; $count([2..6][$>3]))", 99.0),
        (
            "($map:=function($a,$f){[20,30]}; $sum($map([1..5],$string)))",
            50.0,
        ),
        (
            "($filter:=function($a,$f){[20,30]}; $filter([1..5],$string)[0])",
            20.0,
        ),
    ] {
        assert_eq!(
            run(&ev, expr, &JsonValue::Null).unwrap(),
            JsonValue::Number(expected),
            "{expr}"
        );
    }
}

// Each callback returns another reference to the same token. Collecting the
// mapped array would keep N references alive simultaneously.
struct Probe {
    token: Arc<ProbeToken>,
    peak: Arc<AtomicUsize>,
}

struct ProbeToken;
impl JsonCallable for ProbeToken {
    fn call(
        &self,
        _: FunctionContext,
        _: Vec<JsonValue>,
    ) -> BoxFuture<'static, Result<JsonValue, JsonError>> {
        panic!("token should never be called")
    }
    fn as_any(&self) -> &(dyn Any + Send + Sync) {
        self
    }
}

impl JsonCallable for Probe {
    fn call(
        &self,
        _: FunctionContext,
        _: Vec<JsonValue>,
    ) -> BoxFuture<'static, Result<JsonValue, JsonError>> {
        self.peak
            .fetch_max(Arc::strong_count(&self.token), Ordering::Relaxed);
        let value = JsonValue::Function(JsonFunction::new(self.token.clone()));
        Box::pin(async move { Ok(value) })
    }
    fn as_any(&self) -> &(dyn Any + Send + Sync) {
        self
    }
}

#[test]
fn mapped_values_are_released_as_the_consumer_advances() {
    let peak = Arc::new(AtomicUsize::new(0));
    let mut registry = FunctionRegistry::with_builtins();
    registry.insert(
        "probe",
        JsonFunction::new(Arc::new(Probe {
            token: Arc::new(ProbeToken),
            peak: peak.clone(),
        })),
    );
    let ev = Evaluator::new(registry);
    let input = JsonValue::Null;
    let value = run(&ev, "$count($map([1..1000],$probe))", &input).unwrap();
    assert_eq!(value, JsonValue::Number(1000.0));
    assert!(peak.load(Ordering::Relaxed) <= 3);
    run(&ev, "$map([1..1000],$probe)[0]", &input).unwrap();
    assert!(peak.load(Ordering::Relaxed) <= 3);
    run(&ev, "$map([1..1000],$probe)", &input).unwrap();
    assert!(peak.load(Ordering::Relaxed) >= 1000);
}

#[test]
fn numeric_predicates_preserve_duplicate_positions_and_mixed_array_truthiness() {
    let ev = Evaluator::with_builtins();
    for (expr, expected) in [
        ("$count([1..3][[-3..2]])", 6.0),
        ("$sum([1..3][[0,0,-1]])", 5.0),
        ("$count([1..3][[0,0,true]])", 3.0),
        ("$count([1..3][[0..9999999]])", 3.0),
    ] {
        assert_eq!(
            run(&ev, expr, &JsonValue::Null).unwrap(),
            JsonValue::Number(expected),
            "{expr}"
        );
    }
}
