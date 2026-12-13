//! Lifetime ownership for recursive closure groups. Captures only hold weak
//! references to this owner, so it can break frame/function cycles on release.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock, Weak};

use futures::future::BoxFuture;

use crate::types::{FunctionContext, JsonCallable, JsonError, JsonFunction, JsonValue};

pub(super) type SharedFrame = Arc<RwLock<HashMap<String, JsonValue>>>;

#[derive(Default)]
pub(crate) struct FrameScope {
    frames: Mutex<Vec<Weak<RwLock<HashMap<String, JsonValue>>>>>,
    dependencies: Mutex<HashMap<usize, Arc<FrameScope>>>,
}

impl FrameScope {
    pub(super) fn register(&self, frame: &SharedFrame) {
        self.frames.lock().unwrap().push(Arc::downgrade(frame));
    }

    fn retain(self: &Arc<Self>, other: &Arc<Self>) {
        if Arc::ptr_eq(self, other) {
            return;
        }
        self.dependencies
            .lock()
            .unwrap()
            .entry(Arc::as_ptr(other) as usize)
            .or_insert_with(|| Arc::clone(other));
    }

    pub(super) fn own_result(self: &Arc<Self>, mut value: JsonValue) -> JsonValue {
        if self.frames.lock().unwrap().is_empty() && self.dependencies.lock().unwrap().is_empty() {
            return value;
        }
        self.wrap(&mut value, &mut HashMap::new());
        value
    }

    fn wrap(self: &Arc<Self>, value: &mut JsonValue, functions: &mut HashMap<usize, JsonFunction>) {
        match value {
            JsonValue::Function(function) => {
                let key = function.as_callable() as *const dyn JsonCallable as *const () as usize;
                *function = functions
                    .entry(key)
                    .or_insert_with(|| {
                        JsonFunction::new(Arc::new(OwnedCallable {
                            function: function.clone(),
                            scope: Arc::clone(self),
                        }))
                    })
                    .clone();
            }
            JsonValue::Array(array) => {
                array
                    .elements
                    .visit_stored_mut(|item| self.wrap(item, functions));
            }
            JsonValue::Object(object) => {
                for (_, item) in &mut object.0 {
                    self.wrap(item, functions);
                }
            }
            _ => {}
        }
    }
}

impl Drop for FrameScope {
    fn drop(&mut self) {
        // Release cycles even when cleanup follows an evaluator panic.
        for frame in self
            .frames
            .get_mut()
            .unwrap_or_else(|poison| poison.into_inner())
        {
            if let Some(frame) = frame.upgrade() {
                let values = {
                    let mut guard = frame.write().unwrap_or_else(|poison| poison.into_inner());
                    std::mem::take(&mut *guard)
                };
                drop(values);
            }
        }
    }
}

struct OwnedCallable {
    function: JsonFunction,
    scope: Arc<FrameScope>,
}

impl JsonCallable for OwnedCallable {
    fn call(
        &self,
        ctx: FunctionContext,
        args: Vec<JsonValue>,
    ) -> BoxFuture<'static, Result<JsonValue, JsonError>> {
        if let Some(scope) = ctx.frames.as_ref().and_then(Weak::upgrade) {
            scope.retain(&self.scope);
            return self.function.call(ctx, args);
        }
        // Tail thunks belong to the same external call. Reusing its owner keeps
        // the trampoline from building a dependency chain for every tail step.
        let scope = if self.function.as_callable().is_thunk() {
            Arc::clone(&self.scope)
        } else {
            let scope = Arc::new(FrameScope::default());
            scope.retain(&self.scope);
            scope
        };
        let future = self
            .function
            .call(ctx.with_frames(Arc::downgrade(&scope)), args);
        Box::pin(async move { future.await.map(|value| scope.own_result(value)) })
    }
    fn arity(&self) -> Option<usize> {
        self.function.arity()
    }
    fn is_thunk(&self) -> bool {
        self.function.as_callable().is_thunk()
    }
    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

pub(super) fn raw_callable(function: &JsonFunction) -> &dyn JsonCallable {
    match function
        .as_callable()
        .as_any()
        .downcast_ref::<OwnedCallable>()
    {
        Some(owned) => raw_callable(&owned.function),
        None => function.as_callable(),
    }
}

pub(super) fn preserve_owner(original: &JsonFunction, rebound: JsonFunction) -> JsonFunction {
    match original
        .as_callable()
        .as_any()
        .downcast_ref::<OwnedCallable>()
    {
        Some(owned) => JsonFunction::new(Arc::new(OwnedCallable {
            function: rebound,
            scope: Arc::clone(&owned.scope),
        })),
        None => rebound,
    }
}
