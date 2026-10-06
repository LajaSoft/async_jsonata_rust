use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use async_jsonata_rust::types::{FunctionContext, JsonCallable, JsonError, JsonFunction};
use async_jsonata_rust::{Evaluator, JsonValue};
use futures::future::BoxFuture;

struct Probe;
impl JsonCallable for Probe {
    fn call(
        &self,
        _: FunctionContext,
        _: Vec<JsonValue>,
    ) -> BoxFuture<'static, Result<JsonValue, JsonError>> {
        Box::pin(async { Ok(JsonValue::Undefined) })
    }
    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

fn tracked_bindings() -> (HashMap<String, JsonValue>, Weak<Probe>) {
    let probe = Arc::new(Probe);
    let weak = Arc::downgrade(&probe);
    (
        HashMap::from([(
            "probe".into(),
            JsonValue::Function(JsonFunction::new(probe)),
        )]),
        weak,
    )
}

#[test]
fn completed_and_failed_evaluations_release_captured_values() {
    let evaluator = Evaluator::with_builtins();
    for source in [
        "($f:=function($x){$x+1}; $f(1))",
        "($f:=function($x){$x+1}; $error('stop'))",
    ] {
        let expression = evaluator.parse(source).unwrap();
        let (bindings, weak) = tracked_bindings();
        for _ in 0..100 {
            drop(evaluator.evaluate_with_bindings(&expression, &JsonValue::Undefined, &bindings));
        }
        drop(bindings);
        assert!(weak.upgrade().is_none(), "{source}");
    }
}

#[test]
fn escaped_mutually_recursive_functions_keep_and_release_their_capture() {
    let evaluator = Evaluator::with_builtins();
    let expression = evaluator.parse("($even:=function($n){$n=0 ? true : $odd($n-1)}; $odd:=function($n){$n=0 ? false : $even($n-1)}; $even)").unwrap();
    let (bindings, weak) = tracked_bindings();
    let JsonValue::Function(function) = evaluator
        .evaluate_with_bindings(&expression, &JsonValue::Undefined, &bindings)
        .unwrap()
    else {
        panic!("expected function")
    };
    drop(bindings);
    drop(expression);
    drop(evaluator);
    assert!(weak.upgrade().is_some());
    for n in [10, 11, 12] {
        let value = futures::executor::block_on(
            function.call_forced(FunctionContext::empty(), vec![JsonValue::Number(n as f64)]),
        )
        .unwrap();
        assert_eq!(value.to_serde_json(), Some(serde_json::json!(n % 2 == 0)));
    }
    let cloned = function.clone();
    drop(function);
    assert!(weak.upgrade().is_some());
    drop(cloned);
    assert!(weak.upgrade().is_none());
}

struct Factory(Arc<Mutex<Vec<Weak<Probe>>>>);

#[test]
fn escaped_tail_recursion_keeps_one_call_owner() {
    let evaluator = Evaluator::with_builtins();
    let expression = evaluator
        .parse("($f:=function($n,$a){$n=0 ? $a : $f($n-1,$a+1)}; $f)")
        .unwrap();
    let (bindings, weak) = tracked_bindings();
    let JsonValue::Function(function) = evaluator
        .evaluate_with_bindings(&expression, &JsonValue::Undefined, &bindings)
        .unwrap()
    else {
        panic!("expected function")
    };
    drop(bindings);
    let value = futures::executor::block_on(function.call_forced(
        FunctionContext::empty(),
        vec![JsonValue::Number(20000.0), JsonValue::Number(0.0)],
    ))
    .unwrap();
    assert_eq!(value.to_serde_json(), Some(serde_json::json!(20000)));
    drop(function);
    assert!(weak.upgrade().is_none());
}
impl JsonCallable for Factory {
    fn call(
        &self,
        _: FunctionContext,
        _: Vec<JsonValue>,
    ) -> BoxFuture<'static, Result<JsonValue, JsonError>> {
        let probe = Arc::new(Probe);
        self.0.lock().unwrap().push(Arc::downgrade(&probe));
        Box::pin(async move { Ok(JsonValue::Function(JsonFunction::new(probe))) })
    }
    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

#[test]
fn repeated_calls_to_an_escaped_function_release_call_local_frames() {
    let evaluator = Evaluator::with_builtins();
    let probes = Arc::new(Mutex::new(Vec::new()));
    let bindings = HashMap::from([(
        "factory".into(),
        JsonValue::Function(JsonFunction::new(Arc::new(Factory(probes.clone())))),
    )]);
    for source in [
        "($f:=function(){($marker:=$factory(); $g:=function($x){$x+1}; $g(1))}; $f)",
        "function(){($marker:=$factory(); $g:=function($x){$x+1}; $g(1))}",
    ] {
        let expression = evaluator.parse(source).unwrap();
        let JsonValue::Function(function) = evaluator
            .evaluate_with_bindings(&expression, &JsonValue::Undefined, &bindings)
            .unwrap()
        else {
            panic!("expected function")
        };
        for _ in 0..50 {
            let value =
                futures::executor::block_on(function.call_forced(FunctionContext::empty(), vec![]))
                    .unwrap();
            assert_eq!(value.to_serde_json(), Some(serde_json::json!(2)));
            assert!(probes
                .lock()
                .unwrap()
                .iter()
                .all(|probe| probe.upgrade().is_none()));
        }
    }
}

#[test]
fn functions_in_returned_containers_preserve_identity_and_scope() {
    let evaluator = Evaluator::with_builtins();
    let expression = evaluator
        .parse("($f:=function($x){$x+1}; [$f, {'fn':$f}])")
        .unwrap();
    let JsonValue::Array(array) = evaluator
        .evaluate(&expression, &JsonValue::Undefined)
        .unwrap()
    else {
        panic!("expected array")
    };
    let JsonValue::Function(first) = &array.elements[0] else {
        panic!("expected function")
    };
    let JsonValue::Object(object) = &array.elements[1] else {
        panic!("expected object")
    };
    let JsonValue::Function(second) = &object.0[0].1 else {
        panic!("expected function")
    };
    assert!(first.ptr_eq(second));
    let result = futures::executor::block_on(
        second.call_forced(FunctionContext::empty(), vec![JsonValue::Number(2.0)]),
    )
    .unwrap();
    assert_eq!(result.to_serde_json(), Some(serde_json::json!(3)));
}

struct Pending;
impl JsonCallable for Pending {
    fn call(
        &self,
        _: FunctionContext,
        _: Vec<JsonValue>,
    ) -> BoxFuture<'static, Result<JsonValue, JsonError>> {
        Box::pin(futures::future::pending())
    }
    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

#[test]
fn cancelled_async_evaluation_releases_recursive_frames() {
    use std::future::Future;
    let evaluator = Evaluator::with_builtins();
    let expression = evaluator.parse("($f:=function(){1}; $pending())").unwrap();
    let (mut bindings, weak) = tracked_bindings();
    bindings.insert(
        "pending".into(),
        JsonValue::Function(JsonFunction::new(Arc::new(Pending))),
    );
    let input = JsonValue::Undefined;
    let mut future =
        Box::pin(evaluator.evaluate_with_bindings_async(&expression, &input, &bindings));
    let waker = futures::task::noop_waker();
    let mut context = std::task::Context::from_waker(&waker);
    assert!(future.as_mut().poll(&mut context).is_pending());
    drop(future);
    drop(bindings);
    assert!(weak.upgrade().is_none());
}
