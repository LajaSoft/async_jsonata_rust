use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_jsonata_rust::types::FunctionContext;
use async_jsonata_rust::{Evaluator, JsonCallable, JsonError, JsonFunction, JsonValue};
use futures::future::BoxFuture;
use serde_json::json;

#[test]
fn regex_flags_and_match_offsets_remain_independent() {
    let evaluator = Evaluator::with_builtins();
    let flags = evaluator.parse(r#"[$contains('Hat', /hat/i), $contains('Hat', /hat/), $contains('x\nHat', /^hat/im), $contains('x\nHat', /^hat/i)]"#).unwrap();
    let matches = evaluator.parse("$match('hat hat', /hat/).index").unwrap();
    for _ in 0..3 {
        assert_eq!(
            evaluator
                .evaluate(&flags, &JsonValue::Undefined)
                .unwrap()
                .to_serde_json(),
            Some(json!([true, false, true, false]))
        );
        assert_eq!(
            evaluator
                .evaluate(&matches, &JsonValue::Undefined)
                .unwrap()
                .to_serde_json(),
            Some(json!([0, 4]))
        );
    }
}

struct Factory {
    calls: Arc<AtomicUsize>,
    matcher: JsonFunction,
    expected: Vec<JsonValue>,
}
impl JsonCallable for Factory {
    fn call(
        &self,
        _: FunctionContext,
        args: Vec<JsonValue>,
    ) -> BoxFuture<'static, Result<JsonValue, JsonError>> {
        assert_eq!(args, self.expected);
        self.calls.fetch_add(1, Ordering::SeqCst);
        let matcher = self.matcher.clone();
        Box::pin(async move { Ok(JsonValue::Function(matcher)) })
    }
    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

#[test]
fn custom_regex_factory_overrides_prepared_native_function() {
    let evaluator = Evaluator::with_builtins();
    let literal = evaluator.parse("/hat/i").unwrap();
    let JsonValue::Function(matcher) = evaluator.evaluate(&literal, &JsonValue::Undefined).unwrap()
    else {
        panic!("regex callable")
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let bindings = HashMap::from([(
        "__jsonata_regex_engine_factory".to_owned(),
        JsonValue::Function(JsonFunction::new(Arc::new(Factory {
            calls: Arc::clone(&calls),
            matcher,
            expected: vec![
                JsonValue::String("hat".into()),
                JsonValue::String("ig".into()),
            ],
        }))),
    )]);
    let expression = evaluator
        .parse(r#"['hat','cat','HAT'][$ ~> /hat/i]"#)
        .unwrap();
    for _ in 0..2 {
        assert_eq!(
            evaluator
                .evaluate_with_bindings(&expression, &JsonValue::Undefined, &bindings)
                .unwrap()
                .to_serde_json(),
            Some(json!(["hat", "HAT"]))
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 6);
}

#[test]
fn dynamic_eval_uses_current_bindings_input_and_source() {
    let evaluator = Evaluator::with_builtins();
    let expression = evaluator.parse("$eval($source)").unwrap();
    for (source, x, value, result) in [
        ("$x + value", 1, 2, 3),
        ("$x + value", 10, 4, 14),
        ("$x - value", 10, 4, 6),
    ] {
        let bindings = HashMap::from([
            ("source".into(), JsonValue::String(source.into())),
            ("x".into(), JsonValue::Number(x as f64)),
        ]);
        let input = JsonValue::from_serde_json(&json!({"value": value}));
        assert_eq!(
            evaluator
                .evaluate_with_bindings(&expression, &input, &bindings)
                .unwrap()
                .to_serde_json(),
            Some(json!(result))
        );
    }
    for _ in 0..2 {
        let bindings = HashMap::from([("source".into(), JsonValue::String("1+".into()))]);
        assert_eq!(
            evaluator
                .evaluate_with_bindings(&expression, &JsonValue::Undefined, &bindings)
                .unwrap_err()
                .code(),
            "D3120"
        );
    }
    let bindings = HashMap::from([(
        "source".into(),
        JsonValue::String("$error('current error')".into()),
    )]);
    let error = evaluator
        .evaluate_with_bindings(&expression, &JsonValue::Undefined, &bindings)
        .unwrap_err();
    assert_eq!(error.code(), "D3121");
    assert_eq!(error.message(), "current error");
}

#[test]
fn shared_lambda_signature_still_validates_each_call() {
    let evaluator = Evaluator::with_builtins();
    let expression = evaluator
        .parse("($f := function($x)<n:n>{$x * 2}; $f($input))")
        .unwrap();
    for value in [
        JsonValue::Number(3.0),
        JsonValue::String("bad".into()),
        JsonValue::Number(4.0),
    ] {
        let bindings = HashMap::from([("input".into(), value.clone())]);
        let result =
            evaluator.evaluate_with_bindings(&expression, &JsonValue::Undefined, &bindings);
        match value {
            JsonValue::Number(n) => assert_eq!(result.unwrap(), JsonValue::Number(n * 2.0)),
            _ => assert_eq!(result.unwrap_err().code(), "T0410"),
        }
    }
}

#[test]
fn regex_function_belongs_to_expression_and_is_shared_with_its_clone() {
    let evaluator = Evaluator::with_builtins();
    let expression = evaluator.parse("/hat/i").unwrap();
    let cloned = expression.clone();
    let independent = evaluator.parse("/hat/i").unwrap();
    let function = |expression: &async_jsonata_rust::Expression| {
        let JsonValue::Function(function) = evaluator
            .evaluate(expression, &JsonValue::Undefined)
            .unwrap()
        else {
            panic!("regex function")
        };
        function
    };
    let first = function(&expression);
    assert!(std::ptr::eq(
        first.as_callable(),
        function(&expression).as_callable()
    ));
    assert!(std::ptr::eq(
        first.as_callable(),
        function(&cloned).as_callable()
    ));
    assert!(!std::ptr::eq(
        first.as_callable(),
        function(&independent).as_callable()
    ));
}

#[test]
fn executable_ast_preserves_public_json_projection() {
    for source in [
        "$contains('hat', /hat/i)",
        "($f := function($x)<n:n>{$x * 2}; $f(3))",
        "$eval('1+2')",
    ] {
        let expected = async_jsonata_rust::parse_expression(source, false).unwrap();
        let expression = async_jsonata_rust::Parser::new().parse(source).unwrap();
        assert_eq!(expression.ast(), &expected);
        assert_eq!(expression.into_ast(), expected);
    }
}

#[test]
fn literal_eval_is_prepared_but_uses_current_context_and_defers_errors() {
    let evaluator = Evaluator::with_builtins();
    let expression = evaluator.parse("$eval('$x + value')").unwrap();
    for (x, value, expected) in [(1, 2, 3), (10, 4, 14)] {
        let bindings = HashMap::from([("x".into(), JsonValue::Number(x as f64))]);
        let input = JsonValue::from_serde_json(&json!({"value": value}));
        assert_eq!(
            evaluator
                .evaluate_with_bindings(&expression, &input, &bindings)
                .unwrap()
                .to_serde_json(),
            Some(json!(expected))
        );
    }
    let invalid = evaluator
        .parse("$eval('1+')")
        .expect("outer expression is valid");
    assert_eq!(
        evaluator
            .evaluate(&invalid, &JsonValue::Undefined)
            .unwrap_err()
            .code(),
        "D3120"
    );
    let uncalled = evaluator.parse("true ? 'ok' : $eval('1+')").unwrap();
    assert_eq!(
        evaluator
            .evaluate(&uncalled, &JsonValue::Undefined)
            .unwrap(),
        JsonValue::String("ok".into())
    );
    let applied = evaluator.parse("'1+2' ~> $eval('1+')").unwrap();
    assert_eq!(
        evaluator.evaluate(&applied, &JsonValue::Undefined).unwrap(),
        JsonValue::Number(3.0)
    );
}

#[test]
fn unsupported_native_regex_is_reported_only_when_evaluated() {
    let evaluator = Evaluator::with_builtins();
    let expression = evaluator
        .parse("/(?=hat)/")
        .expect("valid JSONata regex syntax");
    assert_eq!(
        evaluator
            .evaluate(&expression, &JsonValue::Undefined)
            .unwrap_err()
            .code(),
        "D1004"
    );
    let uncalled = evaluator.parse("true ? 'ok' : /(?=hat)/").unwrap();
    assert_eq!(
        evaluator
            .evaluate(&uncalled, &JsonValue::Undefined)
            .unwrap(),
        JsonValue::String("ok".into())
    );
    let native = evaluator.parse("/hat/i").unwrap();
    let JsonValue::Function(matcher) = evaluator.evaluate(&native, &JsonValue::Undefined).unwrap()
    else {
        panic!("regex function")
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let bindings = HashMap::from([(
        "__jsonata_regex_engine_factory".into(),
        JsonValue::Function(JsonFunction::new(Arc::new(Factory {
            calls: Arc::clone(&calls),
            matcher,
            expected: vec![
                JsonValue::String("(?=hat)".into()),
                JsonValue::String("g".into()),
            ],
        }))),
    )]);
    assert!(matches!(
        evaluator
            .evaluate_with_bindings(&expression, &JsonValue::Undefined, &bindings)
            .unwrap(),
        JsonValue::Function(_)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        evaluator
            .evaluate(&expression, &JsonValue::Undefined)
            .unwrap_err()
            .code(),
        "D1004"
    );
}

#[test]
fn concurrent_regex_evaluations_use_independent_inputs_and_match_offsets() {
    let evaluator = Evaluator::with_builtins();
    let expression = evaluator.parse("$match($text, /hat/i).index").unwrap();
    std::thread::scope(|scope| {
        for index in 0..8 {
            let evaluator = &evaluator;
            let expression = &expression;
            scope.spawn(move || {
                let (text, expected) = match index % 2 {
                    0 => ("hat hat", json!([0, 4])),
                    _ => ("x hat hat", json!([2, 6])),
                };
                let bindings = HashMap::from([("text".into(), JsonValue::String(text.into()))]);
                for _ in 0..10 {
                    assert_eq!(
                        evaluator
                            .evaluate_with_bindings(expression, &JsonValue::Undefined, &bindings)
                            .unwrap()
                            .to_serde_json(),
                        Some(expected.clone())
                    );
                }
            });
        }
    });
}
