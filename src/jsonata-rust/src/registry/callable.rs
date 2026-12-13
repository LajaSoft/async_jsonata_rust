use futures::future::BoxFuture;

use crate::types::{FunctionContext, JsonCallable, JsonError, JsonValue};

#[derive(Clone)]
pub(super) struct BuiltinCallable {
    pub(super) stream_name: Option<&'static str>,
    call_focus: bool,
    arity: Option<usize>,
    pub(super) handler: fn(&[JsonValue]) -> Result<JsonValue, JsonError>,
    async_handler: Option<
        fn(FunctionContext, &[JsonValue]) -> BoxFuture<'static, Result<JsonValue, JsonError>>,
    >,
}

impl BuiltinCallable {
    pub(super) fn streamable(mut self, name: &'static str) -> Self {
        self.stream_name = Some(name);
        self
    }

    pub(super) fn needs_call_focus(&self) -> bool {
        self.call_focus
    }

    pub(super) fn sync_fn(
        arity: Option<usize>,
        handler: fn(&[JsonValue]) -> Result<JsonValue, JsonError>,
    ) -> Self {
        Self {
            stream_name: None,
            call_focus: true,
            arity,
            handler,
            async_handler: None,
        }
    }

    /// For handlers whose results cannot be callable thunks. Other handlers keep
    /// the focus available for both invocation and the tail-call trampoline.
    pub(super) fn sync_fn_without_focus(
        arity: Option<usize>,
        handler: fn(&[JsonValue]) -> Result<JsonValue, JsonError>,
    ) -> Self {
        Self {
            call_focus: false,
            ..Self::sync_fn(arity, handler)
        }
    }

    pub(super) fn async_fn(
        arity: Option<usize>,
        handler: fn(
            FunctionContext,
            &[JsonValue],
        ) -> BoxFuture<'static, Result<JsonValue, JsonError>>,
    ) -> Self {
        Self {
            stream_name: None,
            call_focus: true,
            arity,
            handler: |_| Ok(JsonValue::Undefined),
            async_handler: Some(handler),
        }
    }
}

impl JsonCallable for BuiltinCallable {
    fn call(
        &self,
        ctx: FunctionContext,
        args: Vec<JsonValue>,
    ) -> BoxFuture<'static, Result<JsonValue, JsonError>> {
        if let Some(async_handler) = self.async_handler {
            return async_handler(ctx, &args);
        }

        let handler = self.handler;
        let result = handler(&args);
        Box::pin(async move { result })
    }

    fn arity(&self) -> Option<usize> {
        self.arity
    }

    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}
