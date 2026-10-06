use std::any::Any;
use std::sync::Arc;

use async_jsonata_rust::types::{
    FunctionContext, JsonCallable, JsonError, JsonFunction, JsonObject,
};
use async_jsonata_rust::{Evaluator, JsonValue};
use futures::future::BoxFuture;

struct FocusThunk;

impl JsonCallable for FocusThunk {
    fn call(
        &self,
        ctx: FunctionContext,
        _: Vec<JsonValue>,
    ) -> BoxFuture<'static, Result<JsonValue, JsonError>> {
        let present = ctx.focus().is_some();
        Box::pin(async move { Ok(JsonValue::Bool(present)) })
    }

    fn is_thunk(&self) -> bool {
        true
    }

    fn as_any(&self) -> &(dyn Any + Send + Sync) {
        self
    }
}

#[test]
fn builtins_returning_thunks_preserve_focus_for_the_trampoline() {
    let evaluator = Evaluator::with_builtins();
    let input = JsonValue::Object(JsonObject(vec![(
        "callback".into(),
        JsonValue::Function(JsonFunction::new(Arc::new(FocusThunk))),
    )]));
    for source in [
        "$lookup($, 'callback')",
        "$append(missing, callback)",
        "$distinct(callback)",
    ] {
        let expression = evaluator.parse(source).unwrap();
        assert!(
            matches!(
                evaluator.evaluate(&expression, &input).unwrap(),
                JsonValue::Bool(true)
            ),
            "{source}"
        );
    }
}
