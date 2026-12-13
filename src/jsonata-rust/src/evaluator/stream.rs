//! Consume a terminal map or filter in one pass. Never reorder callbacks across
//! stages: a later callback can observe the full previous array or raise errors.
use super::{callable, eval, path, Bindings, Functions};
use crate::error::Error;
use crate::execution::Value;
use crate::functions::{
    core::Transform,
    math::{self, Aggregate, NumericFold},
};
use crate::types::{JsonError, JsonFunction, JsonValue};
use futures::future::BoxFuture;

#[derive(Clone, Copy)]
enum Consumer {
    Count,
    Numeric(Aggregate),
}

impl Consumer {
    fn scalar(self, value: &JsonValue) -> Result<JsonValue, JsonError> {
        match self {
            Self::Count => Ok(math::count_value(value)),
            Self::Numeric(op) => math::aggregate(value, op),
        }
    }
}

struct Reduction {
    consumer: Consumer,
    count: usize,
    first: Option<JsonValue>,
    numeric: Option<Result<NumericFold, JsonError>>,
}

impl Reduction {
    fn new(consumer: Consumer) -> Self {
        let numeric = match consumer {
            Consumer::Count => None,
            Consumer::Numeric(op) => Some(Ok(NumericFold::new(op))),
        };
        Self {
            consumer,
            count: 0,
            first: None,
            numeric,
        }
    }

    fn push(&mut self, value: &JsonValue) {
        self.count += 1;
        // Sequence normalization unwraps a singleton, which can itself be an array.
        if self.count == 1 {
            self.first = Some(value.clone());
        }
        if self.count == 2 {
            self.first = None;
        }
        // Validation normally runs after all callbacks. A later producer failure
        // must still take precedence over an earlier invalid numeric element.
        if let Some(Ok(fold)) = &mut self.numeric {
            if let Err(err) = fold.push(value) {
                self.numeric = Some(Err(err));
            }
        }
    }

    fn finish(self, keep: bool) -> Result<JsonValue, JsonError> {
        if !keep {
            if let Some(value) = self.first {
                return self.consumer.scalar(&value);
            }
        }
        match self.numeric {
            Some(result) => result.map(NumericFold::finish),
            None => Ok(JsonValue::Number(self.count as f64)),
        }
    }
}

enum Source<'a> {
    Predicate {
        node: &'a Value,
        expr: &'a Value,
        deferred: usize,
    },
    Field {
        key: &'a str,
        expr: &'a Value,
    },
    Transform {
        kind: Transform,
        call: &'a Value,
        data: &'a Value,
        callback: &'a Value,
        function: &'a JsonFunction,
        procedure: &'a Value,
        signature: &'static super::Signature,
    },
}

fn builtin<'a>(
    call: &Value,
    functions: &'a Functions,
    bindings: &Bindings,
) -> Option<(&'static str, &'a JsonFunction)> {
    if call.get("type")?.as_str()? != "function" {
        return None;
    }
    let procedure = call.get("procedure")?;
    if procedure.get("type")?.as_str()? != "variable" {
        return None;
    }
    let name = procedure.get("value")?.as_str()?;
    let function = functions.get(name)?;
    let tag = crate::registry::stream_name(function)?;
    if tag != name || bindings.get(name).is_some() || bindings.get(&format!("${name}")).is_some() {
        return None;
    }
    Some((tag, function))
}

fn source<'a>(
    node: &'a Value,
    focus: &JsonValue,
    functions: &'a Functions,
    bindings: &Bindings,
    indexed: bool,
) -> Option<Source<'a>> {
    if node.get("group").is_some() {
        return None;
    }
    let deferred = 1 + usize::from(indexed);
    if let Some(predicates) = node.get("predicate") {
        if let Some(last) = predicates.as_array()?.iter().rev().nth(deferred - 1) {
            let expr = last.get("expr").unwrap_or(last);
            // Literal positions already use direct slot access.
            return (expr.get("type")?.as_str()? != "number").then_some(Source::Predicate {
                node,
                expr,
                deferred,
            });
        }
    }
    // A single name on an object has exactly one input context. Multi-step
    // paths and tuple streams have their own flattening and ancestry rules.
    if !indexed && node.get("type")?.as_str()? == "path" && matches!(focus, JsonValue::Object(_)) {
        let [step] = node.get("steps")?.as_array()?.as_slice() else {
            return None;
        };
        if step.get("type")?.as_str()? != "name"
            || ["tuple", "index", "predicate", "group", "focus"]
                .iter()
                .any(|key| step.get(key).is_some())
        {
            return None;
        }
        let [stage] = step.get("stages")?.as_array()?.as_slice() else {
            return None;
        };
        let expr = stage.get("expr")?;
        if stage.get("type")?.as_str()? != "filter" || expr.get("type")?.as_str()? == "number" {
            return None;
        }
        return Some(Source::Field {
            key: step.get("value")?.as_str()?,
            expr,
        });
    }
    let (call, left) = match node.get("type")?.as_str()? {
        "apply" => (node.get("rhs")?, Some(node.get("lhs")?)),
        "function" => (node, None),
        _ => return None,
    };
    let (name, function) = builtin(call, functions, bindings)?;
    let kind = match name {
        "map" => Transform::Map,
        "filter" => Transform::Filter,
        _ => return None,
    };
    let (data, callback) = match (left, call.get("arguments")?.as_array()?.as_slice()) {
        (Some(data), [callback]) | (None, [data, callback]) => (data, callback),
        _ => return None,
    };
    Some(Source::Transform {
        kind,
        call,
        data,
        callback,
        function,
        procedure: call.get("procedure")?,
        signature: callable::builtin_signature(name)?,
    })
}

impl Source<'_> {
    async fn visit(
        self,
        input: &JsonValue,
        focus: &JsonValue,
        functions: &Functions,
        bindings: &Bindings,
        mut emit: impl FnMut(&JsonValue),
    ) -> Result<(), Error> {
        match self {
            Source::Predicate {
                node,
                expr,
                deferred,
            } => {
                let current =
                    super::eval_inner(node, input, focus, functions, bindings, deferred).await?;
                path::visit_matches(expr, input, &current, functions, bindings, emit).await
            }
            Source::Field { key, expr } => {
                let current = crate::functions::core::lookup(focus, key);
                path::visit_matches(expr, input, &current, functions, bindings, emit).await
            }
            Source::Transform {
                kind,
                call,
                data,
                callback,
                function,
                procedure,
                signature,
            } => {
                let array = eval(data, input, focus, functions, bindings).await?;
                let callback = eval(callback, input, focus, functions, bindings).await?;
                let decorate = |err| callable::decorate_call_error(err, call, procedure);
                let args = signature
                    .validate(vec![array, callback], focus)
                    .map_err(decorate)?;
                let ctx = callable::call_context(function, focus, bindings);
                kind.visit(ctx, &args[0], &args[1], |value| emit(&value))
                    .await
                    .map_err(decorate)
            }
        }
    }
}

/// Even after finding the selected item, continue invoking callbacks so that
/// subsequent errors and side effects stay observable.
pub(super) fn indexed<'a>(
    node: &'a Value,
    input: &'a JsonValue,
    focus: &'a JsonValue,
    functions: &'a Functions,
    bindings: &'a Bindings,
) -> Option<BoxFuture<'a, Result<JsonValue, Error>>> {
    if node.get("keepArray").is_some() {
        return None;
    }
    let last = node.get("predicate")?.as_array()?.last()?;
    let expr = last.get("expr").unwrap_or(last);
    if expr.get("type")?.as_str()? != "number" {
        return None;
    }
    let target = expr.get("value")?.as_f64()?.floor() as i64;
    if target < -1 {
        return None;
    }
    let producer = source(node, focus, functions, bindings, true)?;
    Some(Box::pin(async move {
        let mut selected = JsonValue::Undefined;
        let mut position = 0usize;
        producer
            .visit(input, focus, functions, bindings, |value| {
                if target == -1 || position == target as usize {
                    selected = value.clone();
                }
                position += 1;
            })
            .await?;
        Ok(super::ops::normalize_sequence(selected))
    }))
}

pub(super) fn plan<'a>(
    call: &'a Value,
    node: &'a Value,
    input: &'a JsonValue,
    focus: &'a JsonValue,
    functions: &'a Functions,
    bindings: &'a Bindings,
) -> Option<BoxFuture<'a, Result<JsonValue, Error>>> {
    let (name, _) = builtin(call, functions, bindings)?;
    let consumer = match name {
        "count" => Consumer::Count,
        "sum" => Consumer::Numeric(Aggregate::Sum),
        "average" => Consumer::Numeric(Aggregate::Average),
        "min" => Consumer::Numeric(Aggregate::Min),
        "max" => Consumer::Numeric(Aggregate::Max),
        _ => return None,
    };
    let producer = source(node, focus, functions, bindings, false)?;
    let procedure = call.get("procedure")?;
    Some(Box::pin(async move {
        let mut result = Reduction::new(consumer);
        producer
            .visit(input, focus, functions, bindings, |value| {
                result.push(value)
            })
            .await?;
        let keep = node
            .get("keepArray")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        result
            .finish(keep)
            .map_err(|error| callable::decorate_call_error(error, call, procedure))
    }))
}
