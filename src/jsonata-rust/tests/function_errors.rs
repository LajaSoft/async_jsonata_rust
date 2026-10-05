//! Callable metadata must stay separate from user messages, including across lambdas.
use async_jsonata_rust::{Evaluator, FunctionRegistry, JsonValue};
use serde_json::json;

#[test]
fn assert_preserves_message_and_structured_call_location() {
    let evaluator = Evaluator::with_builtins();
    let expr = evaluator.parse("$assert(false, 'Too Expensive')").unwrap();
    let error = evaluator
        .evaluate(&expr, &JsonValue::Undefined)
        .unwrap_err();
    assert_eq!(error.code(), "D3141");
    assert_eq!(error.message(), "Too Expensive");
    assert_eq!(error.position(), Some(8));
    assert_eq!(error.token(), Some(&json!("assert")));
}

#[test]
fn lambda_preserves_inner_error_location_and_message() {
    let evaluator = Evaluator::with_builtins();
    let source = "($f := function(){ $assert(false, 'Too Expensive') }; $f())";
    let expr = evaluator.parse(source).unwrap();
    let error = evaluator
        .evaluate(&expr, &JsonValue::Undefined)
        .unwrap_err();
    assert_eq!(error.message(), "Too Expensive");
    assert_eq!(
        error.position(),
        Some(source.find("$assert(").unwrap() + "$assert(".len())
    );
    assert_eq!(error.token(), Some(&json!("assert")));
}

#[test]
fn error_preserves_semicolons_in_user_message() {
    let evaluator = Evaluator::with_builtins();
    let expr = evaluator
        .parse("$error('message;position:99;token:user')")
        .unwrap();
    let error = evaluator
        .evaluate(&expr, &JsonValue::Undefined)
        .unwrap_err();
    assert_eq!(error.code(), "D3137");
    assert_eq!(error.message(), "message;position:99;token:user");
    assert_eq!(error.position(), Some(7));
    assert_eq!(error.token(), Some(&json!("error")));
}

#[test]
fn signature_errors_have_structured_location() {
    let evaluator = Evaluator::with_builtins();
    let expr = evaluator.parse("$assert(1)").unwrap();
    let error = evaluator
        .evaluate(&expr, &JsonValue::Undefined)
        .unwrap_err();
    assert_eq!(error.code(), "T0410");
    assert!(!error.message().contains(";position:"));
    assert!(!error.message().contains(";token:"));
    assert_eq!(error.position(), Some(8));
    assert_eq!(error.token(), Some(&json!("assert")));
}

#[test]
fn shared_registry_clones_are_isolated_when_modified() {
    let original = FunctionRegistry::with_builtins();
    let mut changed = original.clone();
    changed.insert("custom", original.get("sum").unwrap().clone());
    assert!(!original.contains("custom"));
    assert!(changed.contains("custom"));
    let map = changed.into_inner();
    assert!(map.contains_key("custom"));
    assert!(!original.contains("custom"));
}
