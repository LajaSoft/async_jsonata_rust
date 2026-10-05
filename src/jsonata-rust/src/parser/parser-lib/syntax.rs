use serde_json::{json, Value};

use super::super::tokenizer::TokenValue;

pub(crate) fn token_value_to_json(value: &TokenValue) -> Value {
    match value {
        TokenValue::None | TokenValue::Null => Value::Null,
        TokenValue::Undefined => json!({"__jsonata_undefined__": true}),
        TokenValue::Number(n) => json!(n),
        TokenValue::String(s) => Value::String(s.clone()),
        TokenValue::Regex { pattern, flags } => json!({ "pattern": pattern, "flags": flags }),
        TokenValue::Boolean(b) => Value::Bool(*b),
    }
}

/// Fixed language precedence needs neither allocation nor per-parser state.
pub(crate) fn operator_binding_power(id: &str) -> u32 {
    match id {
        "." => 75,
        "[" | "(" | "@" | "#" => 80,
        "{" => 70,
        "?" => 20,
        "+" | "-" | "&" => 50,
        "*" | "/" | "%" | "**" => 60,
        "=" | "<" | ">" | "^" | "!=" | "<=" | ">=" | "~>" | "?:" | "??" | "in" => 40,
        ":=" => 10,
        "and" => 30,
        "or" => 25,
        _ => 0,
    }
}
