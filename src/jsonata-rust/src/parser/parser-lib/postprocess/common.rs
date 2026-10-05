use serde_json::Value;

use super::super::super::error::ParserError;

/// Builds an AST object by moving its children, without serializing them again.
pub(super) fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

pub(super) fn take_field(value: &mut Value, key: &str) -> Option<Value> {
    value.as_object_mut()?.remove(key)
}

pub(super) fn into_array(value: Value) -> Option<Vec<Value>> {
    match value {
        Value::Array(items) => Some(items),
        _ => None,
    }
}

pub(super) fn into_pair(value: Value, position: usize) -> Result<[Value; 2], ParserError> {
    into_array(value)
        .and_then(|items| items.try_into().ok())
        .ok_or_else(|| ParserError::new("S0206", position))
}

pub(super) fn map_position(map: &serde_json::Map<String, Value>) -> usize {
    map.get("position").and_then(Value::as_u64).unwrap_or(0) as usize
}

pub(super) fn is_type(value: &Value, expected: &str) -> bool {
    value
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|typ| typ == expected)
}

pub(super) fn ensure_array_field<'a>(
    map: &'a mut serde_json::Map<String, Value>,
    name: &str,
    position: usize,
) -> Result<&'a mut Vec<Value>, ParserError> {
    let entry = map
        .entry(name.to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    entry
        .as_array_mut()
        .ok_or_else(|| ParserError::new("S0206", position))
}

pub(super) fn last_path_step_mut(
    path: &mut Value,
    position: usize,
) -> Result<&mut Value, ParserError> {
    let path_map = path
        .as_object_mut()
        .ok_or_else(|| ParserError::new("S0206", position))?;
    let steps = path_map
        .get_mut("steps")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| ParserError::new("S0206", position))?;
    steps
        .last_mut()
        .ok_or_else(|| ParserError::new("S0206", position))
}

pub(crate) fn expr_position(expr: &Value) -> usize {
    expr.get("position").and_then(Value::as_u64).unwrap_or(0) as usize
}

pub(super) fn step_position(step: &Value) -> usize {
    step.get("position").and_then(Value::as_u64).unwrap_or(0) as usize
}
