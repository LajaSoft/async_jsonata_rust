//! Compile JSONata signatures to type masks and argument cardinalities.
use std::collections::HashSet;

use crate::types::{JsonArray, JsonError, JsonValue};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Arity {
    One,
    Optional,
    Repeated,
}

#[derive(Clone, Debug)]
struct Param {
    accepted: u8,
    arity: Arity,
    context: bool,
    array: bool,
    subtype: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Signature {
    params: Vec<Param>,
    repeated: bool,
}

fn symbol(value: &JsonValue) -> char {
    match value {
        JsonValue::Function(_) => 'f',
        JsonValue::String(_) => 's',
        JsonValue::Number(_) => 'n',
        JsonValue::Bool(_) => 'b',
        JsonValue::Null => 'l',
        JsonValue::Array(_) => 'a',
        JsonValue::Object(_) => 'o',
        JsonValue::Undefined => 'm',
    }
}

const fn bit(symbol: char) -> u8 {
    match symbol {
        'f' => 1,
        's' => 2,
        'n' => 4,
        'b' => 8,
        'l' => 16,
        'a' => 32,
        'o' => 64,
        'm' => 128,
        _ => 0,
    }
}

impl Param {
    fn accepts(&self, value: &JsonValue) -> bool {
        self.accepted & bit(symbol(value)) != 0
    }

    fn coerce(
        &self,
        value: &mut JsonValue,
        index: usize,
        group: &[char],
        offset: usize,
    ) -> Result<(), JsonError> {
        let captured = group[offset];
        if captured == 'm' {
            *value = JsonValue::Undefined;
            return Ok(());
        }
        if let Some(subtype) = &self.subtype {
            let valid = match (captured, &*value) {
                ('a', JsonValue::Array(array)) => {
                    let expected = subtype.chars().next().unwrap_or_default();
                    if array.elements.range_bounds().is_some() {
                        expected == 'n'
                    } else {
                        array
                            .elements
                            .values()
                            .all(|item| symbol(&item) == expected)
                    }
                }
                ('a', _) => true,
                // Scalar coercion compares the entire captured group, including
                // repeated parameters, with the requested element type.
                _ => group.iter().copied().eq(subtype.chars()),
            };
            if !valid {
                return Err(JsonError::new(
                    "T0412",
                    format!(
                        "Argument {} of function must be an array of {}",
                        index + 1,
                        subtype
                    ),
                ));
            }
        }
        if captured != 'a' {
            let scalar = std::mem::replace(value, JsonValue::Undefined);
            *value = JsonValue::Array(JsonArray::new(vec![scalar], false, false));
        }
        Ok(())
    }
}

fn enclosed(chars: &mut std::str::Chars<'_>, open: char, close: char) -> Option<String> {
    let mut depth = 1;
    let mut text = String::new();
    for ch in chars {
        if ch == open {
            depth += 1;
        }
        if ch == close {
            depth -= 1;
            if depth == 0 {
                return Some(text);
            }
        }
        text.push(ch);
    }
    None
}

impl Signature {
    pub(crate) fn parse(signature: &str) -> Option<Self> {
        let mut chars = signature.strip_prefix('<')?.chars();
        let mut params: Vec<Param> = Vec::new();
        let mut repeated = false;
        while let Some(ch) = chars.next() {
            let accepted = match ch {
                ':' | '>' => break,
                's' | 'n' | 'b' | 'l' | 'o' => bit(ch) | bit('m'),
                'f' => bit('f'),
                'j' => !bit('f'),
                'a' | 'x' => u8::MAX,
                '(' => {
                    let choice = enclosed(&mut chars, '(', ')')?;
                    if choice.contains('<') {
                        return None;
                    }
                    choice.chars().fold(bit('m'), |mask, c| mask | bit(c))
                }
                '-' | '?' | '+' => {
                    let param = params.last_mut()?;
                    param.context |= ch == '-';
                    param.arity = match ch {
                        '+' => {
                            repeated = true;
                            Arity::Repeated
                        }
                        _ => Arity::Optional,
                    };
                    continue;
                }
                '<' => {
                    let subtype = enclosed(&mut chars, '<', '>')?;
                    let param = params.last_mut()?;
                    if param.array {
                        param.subtype = Some(subtype);
                    }
                    continue;
                }
                _ => continue,
            };
            params.push(Param {
                accepted,
                arity: Arity::One,
                context: false,
                array: ch == 'a',
                subtype: None,
            });
        }
        Some(Self { params, repeated })
    }

    pub(super) fn validate(
        &self,
        mut args: Vec<JsonValue>,
        context: &JsonValue,
    ) -> Result<Vec<JsonValue>, JsonError> {
        // When every parameter has one argument, validate in place. Check all
        // types before coercion so a signature mismatch takes precedence.
        if !self.repeated
            && args.len() == self.params.len()
            && self.params.iter().zip(&args).all(|(p, v)| p.accepts(v))
        {
            for (i, (param, value)) in self.params.iter().zip(&mut args).enumerate() {
                if param.array {
                    param.coerce(value, i, &[symbol(value)], 0)?;
                }
            }
            return Ok(args);
        }

        let widths = self.match_widths(&args)?;
        let symbols: Vec<_> = if self.params.iter().any(|p| p.array) {
            args.iter().map(symbol).collect()
        } else {
            Vec::new()
        };
        let mut output = Vec::with_capacity(args.len().max(self.params.len()));
        let mut args = args.into_iter();
        let mut index = 0;
        let mut start = 0;
        for (param, width) in self.params.iter().zip(widths) {
            if width == 0 && param.context {
                if !param.accepts(context) {
                    return Err(JsonError::new(
                        "T0411",
                        format!(
                            "Context value is not a compatible type with argument {} of function",
                            index + 1
                        ),
                    ));
                }
                output.push(context.clone());
                continue;
            }
            let end = start + width;
            // Missing optional parameters occupy an argument slot. Keep the
            // capture offsets separate from the reference's argument cursor.
            for offset in 0..width.max(1) {
                let mut value = args.next().unwrap_or(JsonValue::Undefined);
                if param.array && width != 0 {
                    let group = &symbols[start..end];
                    param.coerce(&mut value, index, group, offset)?;
                }
                output.push(value);
                index += 1;
            }
            start = end;
        }
        Ok(output)
    }

    /// Match greedy captures in order. Revisit a shorter optional/repeated
    /// capture only when the remaining parameters cannot match. The first
    /// visit to each prefix gives the reference error position for T0410.
    fn match_widths(&self, args: &[JsonValue]) -> Result<Vec<usize>, JsonError> {
        let mut widths = Vec::with_capacity(self.params.len());
        let mut seen = HashSet::new();
        let mut position = 0;
        let mut longest = 0;
        let mut good_to = 0;
        'search: loop {
            if widths.len() == self.params.len() && position == args.len() {
                return Ok(widths);
            }
            if let Some(param) = self.params.get(widths.len()) {
                let available = &args[position..];
                let count = match param.arity {
                    Arity::Repeated => available.iter().take_while(|v| param.accepts(v)).count(),
                    _ => usize::from(available.first().is_some_and(|v| param.accepts(v))),
                };
                if count > 0 || param.arity == Arity::Optional {
                    widths.push(count);
                    position += count;
                    if widths.len() > longest {
                        longest = widths.len();
                        good_to = position;
                    }
                    continue;
                }
            }
            loop {
                let Some(count) = widths.pop() else {
                    return Err(JsonError::new(
                        "T0410",
                        format!(
                            "Argument {} of function does not match function signature",
                            good_to + 1
                        ),
                    ));
                };
                let param = &self.params[widths.len()];
                let start = position - count;
                let minimum = start + usize::from(param.arity != Arity::Optional);
                while position > minimum {
                    position -= 1;
                    if seen.insert((widths.len(), position)) {
                        widths.push(position - start);
                        continue 'search;
                    }
                }
                position = start;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ArrayElements;
    use JsonValue::{Bool, Number, Undefined};

    #[test]
    fn greedy_groups_can_release_values_for_required_arguments() {
        let args = vec![Number(1.0), Number(2.0), Number(3.0), Number(4.0)];
        for (source, expected) in [
            ("<n+n+n>", vec![2, 1, 1]),
            ("<n?n+n+n>", vec![1, 1, 1, 1]),
            ("<n-n+n+n+n>", vec![0, 1, 1, 1, 1]),
            ("<n+x?x+n>", vec![2, 0, 1, 1]),
        ] {
            let sig = Signature::parse(source).unwrap();
            assert_eq!(sig.match_widths(&args).unwrap(), expected, "{source}");
        }
    }

    #[test]
    fn omitted_context_and_explicit_undefined_are_distinct() {
        let sig = Signature::parse("<n-n>").unwrap();
        assert_eq!(
            sig.validate(vec![Number(2.0)], &Number(1.0)).unwrap(),
            vec![Number(1.0), Number(2.0)]
        );
        let args = vec![Undefined, Number(2.0)];
        assert_eq!(sig.validate(args.clone(), &Bool(true)).unwrap(), args);
        let error = sig.validate(vec![Number(2.0)], &Bool(true)).unwrap_err();
        assert_eq!(error.code, "T0411");
    }

    #[test]
    fn errors_follow_matching_order_and_capture_offsets() {
        for (source, args, code, index) in [
            ("<a<n>n>", vec![Bool(true), Bool(true)], "T0410", 2),
            ("<b?a<n>>", vec![Bool(true), Bool(false)], "T0412", 2),
            ("<n?a<n>+>", vec![Bool(true)], "T0412", 2),
            (
                "<nn+>",
                vec![Number(1.0), Number(2.0), Bool(true)],
                "T0410",
                3,
            ),
        ] {
            let error = Signature::parse(source)
                .unwrap()
                .validate(args, &Undefined)
                .unwrap_err();
            assert_eq!(error.code, code, "{source}");
            assert!(
                error.message.starts_with(&format!("Argument {index} ")),
                "{source}: {error:?}"
            );
        }
    }

    #[test]
    fn typed_arrays_check_elements_without_expanding_ranges() {
        let sig = Signature::parse("<a<n>>").unwrap();
        let array = JsonArray::from_elements(ArrayElements::range(1, 10_000_000), false, false);
        let args = sig
            .validate(vec![JsonValue::Array(array)], &Undefined)
            .unwrap();
        let JsonValue::Array(result) = &args[0] else {
            panic!("expected range")
        };
        assert!(!result.elements.is_materialized());
        assert_eq!(result.elements.len(), 10_000_000);
        let mut edited = result.clone();
        assert!(edited.elements.set_slot(2, Some(Bool(false))));
        let error = sig
            .validate(vec![JsonValue::Array(edited)], &Undefined)
            .unwrap_err();
        assert_eq!(error.code, "T0412");
        let wrapped = sig.validate(vec![Number(7.0)], &Undefined).unwrap();
        assert_eq!(wrapped[0].to_serde_json(), Some(serde_json::json!([7])));
    }
}
