//! Executable AST values. Compilation products belong to their syntax nodes.
use std::sync::Arc;

use crate::error::Error;
use crate::evaluator::Signature;
use crate::parser::ParserError;
use crate::types::JsonFunction;

#[derive(Clone, Debug)]
#[allow(
    clippy::large_enum_variant,
    reason = "Keep AST objects inline to avoid an extra allocation per object"
)]
pub(crate) enum Value {
    Null,
    Bool(bool),
    Number(serde_json::Number),
    String(String),
    Array(Vec<Value>),
    Object(Object),
    Function(Arc<RegexLiteral>),
    Signature(Arc<LambdaSignature>),
    // Closures share executable code. Captured data belongs to each invocation.
    LambdaBody(Arc<Value>),
}

#[derive(Clone, Debug)]
pub(crate) struct Object {
    fields: Vec<(String, Value)>,
    numeric: Option<Arc<crate::predicate::Program>>,
    eval: Option<Result<Arc<Value>, ParserError>>,
    datetime: Option<(
        String,
        Arc<Result<crate::functions::datetime::PreparedDateTime, crate::types::JsonError>>,
    )>,
}

#[derive(Debug)]
pub(crate) struct RegexLiteral {
    pattern: String,
    flags: String,
    pub(crate) function: Result<JsonFunction, Error>,
}

impl RegexLiteral {
    pub(crate) fn pattern(&self) -> &str {
        &self.pattern
    }
    pub(crate) fn flags(&self) -> &str {
        &self.flags
    }
}

#[derive(Debug)]
pub(crate) struct LambdaSignature {
    source: String,
    pub(crate) parsed: Option<Arc<Signature>>,
}

impl Object {
    pub(crate) fn get(&self, key: &str) -> Option<&Value> {
        self.fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }
    pub(crate) fn iter(&self) -> impl Iterator<Item = &(String, Value)> {
        self.fields.iter()
    }
    pub(crate) fn values(&self) -> impl Iterator<Item = &Value> {
        self.fields.iter().map(|(_, value)| value)
    }
    pub(crate) fn len(&self) -> usize {
        self.fields.len()
    }
    pub(crate) fn remove(&mut self, key: &str) {
        if let Some(index) = self.fields.iter().position(|(name, _)| name == key) {
            self.fields.remove(index);
        }
    }
}

impl Value {
    pub(crate) fn compile(value: serde_json::Value) -> Self {
        match value {
            serde_json::Value::Null => Self::Null,
            serde_json::Value::Bool(value) => Self::Bool(value),
            serde_json::Value::Number(value) => Self::Number(value),
            serde_json::Value::String(value) => Self::String(value),
            serde_json::Value::Array(values) => {
                Self::Array(values.into_iter().map(Self::compile).collect())
            }
            serde_json::Value::Object(fields) => {
                let regex = fields.get("type").and_then(serde_json::Value::as_str) == Some("regex");
                let lambda =
                    fields.get("type").and_then(serde_json::Value::as_str) == Some("lambda");
                let prepared_eval = if fields.get("type").and_then(serde_json::Value::as_str)
                    == Some("function")
                    && fields
                        .get("procedure")
                        .and_then(|node| node.get("type"))
                        .and_then(serde_json::Value::as_str)
                        == Some("variable")
                    && fields
                        .get("procedure")
                        .and_then(|node| node.get("value"))
                        .and_then(serde_json::Value::as_str)
                        == Some("eval")
                {
                    fields
                        .get("arguments")
                        .and_then(serde_json::Value::as_array)
                        .and_then(|args| args.first())
                        .filter(|arg| {
                            arg.get("type").and_then(serde_json::Value::as_str) == Some("string")
                        })
                        .and_then(|arg| arg.get("value"))
                        .and_then(serde_json::Value::as_str)
                        .map(|source| {
                            crate::parser::parse_expression(source, false)
                                .map(|ast| Arc::new(Self::compile(ast)))
                        })
                } else {
                    None
                };
                // Preserve original field order in the public JSON projection.
                let fields = fields
                    .into_iter()
                    .map(|(name, value)| {
                        let prepared = match name.as_str() {
                            "value" if regex => {
                                let serde_json::Value::Object(mut payload) = value else {
                                    unreachable!("parsed regex payload")
                                };
                                let serde_json::Value::String(pattern) =
                                    payload.remove("pattern").expect("parsed regex pattern")
                                else {
                                    unreachable!("regex pattern is a string")
                                };
                                let serde_json::Value::String(flags) =
                                    payload.remove("flags").expect("parsed regex flags")
                                else {
                                    unreachable!("regex flags are a string")
                                };
                                let function = crate::evaluator::prepare_regex(&pattern, &flags);
                                Self::Function(Arc::new(RegexLiteral {
                                    pattern,
                                    flags,
                                    function,
                                }))
                            }
                            "body" if lambda => Self::LambdaBody(Arc::new(Self::compile(value))),
                            "signature" if lambda => {
                                let serde_json::Value::String(source) = value else {
                                    unreachable!("parsed signature is a string")
                                };
                                let parsed = Signature::parse(&source).map(Arc::new);
                                Self::Signature(Arc::new(LambdaSignature { source, parsed }))
                            }
                            _ => Self::compile(value),
                        };
                        (name, prepared)
                    })
                    .collect();
                let mut result = Self::Object(Object {
                    fields,
                    numeric: None,
                    eval: prepared_eval,
                    datetime: None,
                });
                result.prepare_numeric();
                result.prepare_datetime(1);
                if result.get("type").and_then(Self::as_str) == Some("apply") {
                    if let Some(object) = result.as_object_mut() {
                        if let Some((_, rhs)) =
                            object.fields.iter_mut().find(|(key, _)| key == "rhs")
                        {
                            rhs.prepare_datetime(0);
                        }
                    }
                }
                result
            }
        }
    }

    fn prepare_numeric(&mut self) {
        let Some(parent) = self.as_object_mut() else {
            return;
        };
        let (field, variable) = match parent.get("type").and_then(Self::as_str) {
            Some("filter") => ("expr", ""),
            Some("lambda") => {
                let Some([arg]) = parent
                    .get("arguments")
                    .and_then(Self::as_array)
                    .map(Vec::as_slice)
                else {
                    return;
                };
                let Some(name) = arg.get("value").and_then(Self::as_str) else {
                    return;
                };
                if name.is_empty() || name.starts_with('$') {
                    return;
                }
                ("body", name)
            }
            _ => return,
        };
        let Some(program) = parent
            .get(field)
            .and_then(|node| crate::predicate::Program::compile(node, variable))
        else {
            return;
        };
        if let Some(node) = parent
            .fields
            .iter_mut()
            .find(|(key, _)| key == field)
            .and_then(|(_, value)| value.as_object_mut())
        {
            node.numeric = Some(Arc::new(program));
        }
    }

    pub(crate) fn numeric(&self) -> Option<&crate::predicate::Program> {
        self.as_object()?.numeric.as_deref()
    }

    pub(crate) fn to_json(&self) -> serde_json::Value {
        match self {
            Self::Null => serde_json::Value::Null,
            Self::Bool(value) => serde_json::Value::Bool(*value),
            Self::Number(value) => serde_json::Value::Number(value.clone()),
            Self::String(value) => serde_json::Value::String(value.clone()),
            Self::Array(values) => {
                serde_json::Value::Array(values.iter().map(Self::to_json).collect())
            }
            Self::Object(object) => serde_json::Value::Object(
                object
                    .fields
                    .iter()
                    .map(|(key, value)| (key.clone(), value.to_json()))
                    .collect(),
            ),
            Self::Function(regex) => {
                serde_json::json!({"pattern": regex.pattern, "flags": regex.flags})
            }
            Self::LambdaBody(body) => body.to_json(),
            Self::Signature(signature) => serde_json::Value::String(signature.source.clone()),
        }
    }

    pub(crate) fn get(&self, key: &str) -> Option<&Self> {
        self.as_object()?.get(key)
    }
    fn prepare_datetime(&mut self, index: usize) {
        if self.get("type").and_then(Self::as_str) != Some("function")
            || self
                .get("procedure")
                .and_then(|p| p.get("type"))
                .and_then(Self::as_str)
                != Some("variable")
            || self
                .get("procedure")
                .and_then(|p| p.get("value"))
                .and_then(Self::as_str)
                != Some("toMillis")
        {
            return;
        }
        let Some(arg) = self
            .get("arguments")
            .and_then(Self::as_array)
            .and_then(|a| a.get(index))
        else {
            return;
        };
        if arg.get("type").and_then(Self::as_str) != Some("string") {
            return;
        }
        let Some(picture) = arg.get("value").and_then(Self::as_str) else {
            return;
        };
        let picture = picture.to_owned();
        let prepared = Arc::new(crate::functions::datetime::PreparedDateTime::new(&picture));
        self.as_object_mut().unwrap().datetime = Some((picture, prepared));
    }

    pub(crate) fn prepared_datetime(
        &self,
    ) -> Option<(
        &str,
        &Result<crate::functions::datetime::PreparedDateTime, crate::types::JsonError>,
    )> {
        let (picture, prepared) = self.as_object()?.datetime.as_ref()?;
        Some((picture, prepared.as_ref()))
    }
    pub(crate) fn as_object(&self) -> Option<&Object> {
        match self {
            Self::Object(value) => Some(value),
            Self::LambdaBody(body) => body.as_object(),
            _ => None,
        }
    }
    pub(crate) fn as_object_mut(&mut self) -> Option<&mut Object> {
        match self {
            Self::Object(value) => Some(value),
            Self::LambdaBody(body) => Arc::make_mut(body).as_object_mut(),
            _ => None,
        }
    }
    pub(crate) fn as_array(&self) -> Option<&Vec<Self>> {
        match self {
            Self::Array(value) => Some(value),
            _ => None,
        }
    }
    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            Self::Signature(value) => Some(&value.source),
            _ => None,
        }
    }
    pub(crate) fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }
    pub(crate) fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(value) => value.as_f64(),
            _ => None,
        }
    }
    pub(crate) fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Number(value) => value.as_i64(),
            _ => None,
        }
    }
    pub(crate) fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Number(value) => value.as_u64(),
            _ => None,
        }
    }
    pub(crate) fn as_regex(&self) -> Option<&RegexLiteral> {
        match self {
            Self::Function(value) => Some(value),
            _ => None,
        }
    }
    pub(crate) fn as_signature(&self) -> Option<&LambdaSignature> {
        match self {
            Self::Signature(value) => Some(value),
            _ => None,
        }
    }
    pub(crate) fn prepared_eval(&self) -> Option<&Result<Arc<Self>, ParserError>> {
        self.as_object()?.eval.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_lambda_clones_share_code_and_preserve_the_public_ast() {
        let source = "function($x)<n:n>{$x*2}";
        let public = crate::parser::parse_expression(source, false).unwrap();
        let compiled = Value::compile(public.clone());
        let cloned = compiled.clone();
        assert_eq!(cloned.to_json(), public);
        let (Some(Value::LambdaBody(a)), Some(Value::LambdaBody(b))) =
            (compiled.get("body"), cloned.get("body"))
        else {
            panic!("missing lambda bodies")
        };
        assert!(Arc::ptr_eq(a, b));
        assert!(a.numeric().is_some());
    }

    #[test]
    fn date_masks_are_shared_by_ast_clones_without_changing_public_ast() {
        for source in [
            "$toMillis('2017-08-21', '[Y0001]-[M01]-[D01]')",
            "'2017-08-21' ~> $toMillis('[Y0001]-[M01]-[D01]')",
        ] {
            let public = crate::parser::parse_expression(source, false).unwrap();
            let value = Value::compile(public.clone());
            assert_eq!(value.to_json(), public);
            let call = value.get("rhs").unwrap_or(&value);
            let cloned = call.clone();
            let prepared = &call.as_object().unwrap().datetime.as_ref().unwrap().1;
            let shared = &cloned.as_object().unwrap().datetime.as_ref().unwrap().1;
            assert!(Arc::ptr_eq(prepared, shared));
        }
        let dynamic = Value::compile(
            crate::parser::parse_expression("$toMillis($timestamp, $picture)", false).unwrap(),
        );
        assert!(dynamic.prepared_datetime().is_none());
    }

    #[test]
    fn literal_eval_owns_prepared_program_dynamic_eval_does_not() {
        let literal =
            Value::compile(crate::parser::parse_expression("$eval('1 + 2')", false).unwrap());
        let prepared = literal
            .prepared_eval()
            .expect("literal program")
            .as_ref()
            .unwrap();
        assert_eq!(prepared.get("type").and_then(Value::as_str), Some("binary"));
        let cloned = literal.clone();
        assert!(Arc::ptr_eq(
            prepared,
            cloned.prepared_eval().unwrap().as_ref().unwrap()
        ));
        let dynamic =
            Value::compile(crate::parser::parse_expression("$eval($source)", false).unwrap());
        assert!(dynamic.prepared_eval().is_none());
    }
}
