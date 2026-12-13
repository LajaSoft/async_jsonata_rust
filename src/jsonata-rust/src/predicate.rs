//! Straight-line numeric expressions with a single input. Only pure subtrees
//! are eligible, so an exceptional operand can safely use normal evaluation
//! for the original error code, location and non-finite number semantics.
use crate::{execution::Value, types::JsonValue};

const SLOTS: usize = 8;

#[derive(Debug)]
enum Op {
    Input,
    Constant(f64),
    Negate,
    Arithmetic(fn(f64, f64) -> f64),
}

#[derive(Debug)]
pub(crate) struct Program {
    code: Vec<Op>,
    compare: Option<fn(f64, f64) -> bool>,
}

impl Program {
    pub(crate) fn compile(node: &Value, variable: &str) -> Option<Self> {
        let mut program = Self {
            code: Vec::new(),
            compare: None,
        };
        program.emit(node, variable, 0, true)?;
        program
            .code
            .iter()
            .any(|op| matches!(op, Op::Input))
            .then_some(program)
    }

    fn emit(&mut self, node: &Value, variable: &str, slot: usize, root: bool) -> Option<()> {
        if slot >= SLOTS || node.get("predicate").is_some() || node.get("group").is_some() {
            return None;
        }
        let op = match node.get("type")?.as_str()? {
            "variable" if node.get("value")?.as_str()? == variable => Op::Input,
            "number" => Op::Constant(node.get("value")?.as_f64()?),
            "block" => {
                let [expr] = node.get("expressions")?.as_array()?.as_slice() else {
                    return None;
                };
                return self.emit(expr, variable, slot, root);
            }
            "unary" if node.get("value")?.as_str()? == "-" => {
                self.emit(node.get("expression")?, variable, slot, false)?;
                Op::Negate
            }
            "binary" => {
                self.emit(node.get("lhs")?, variable, slot, false)?;
                self.emit(node.get("rhs")?, variable, slot + 1, false)?;
                match node.get("value")?.as_str()? {
                    "+" => Op::Arithmetic(|a, b| a + b),
                    "-" => Op::Arithmetic(|a, b| a - b),
                    "*" => Op::Arithmetic(|a, b| a * b),
                    "/" => Op::Arithmetic(|a, b| a / b),
                    "%" => Op::Arithmetic(|a, b| a % b),
                    token if root => {
                        self.compare = Some(match token {
                            "=" => |a, b| a == b,
                            "!=" => |a, b| a != b,
                            "<" => |a, b| a < b,
                            "<=" => |a, b| a <= b,
                            ">" => |a, b| a > b,
                            ">=" => |a, b| a >= b,
                            _ => return None,
                        });
                        return Some(());
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        self.code.push(op);
        Some(())
    }

    pub(crate) fn run(&self, input: &JsonValue) -> Option<JsonValue> {
        let JsonValue::Number(n) = input else {
            return None;
        };
        if !n.is_finite() {
            return None;
        }
        let mut stack = [0.0; SLOTS];
        let mut top = 0;
        for op in &self.code {
            let value = match op {
                Op::Input => *n,
                Op::Constant(value) => *value,
                Op::Negate => {
                    top -= 1;
                    -stack[top]
                }
                Op::Arithmetic(f) => {
                    top -= 2;
                    f(stack[top], stack[top + 1])
                }
            };
            if !value.is_finite() {
                return None;
            }
            stack[top] = value;
            top += 1;
        }
        Some(match self.compare {
            Some(compare) => JsonValue::Bool(compare(stack[0], stack[1])),
            None => JsonValue::Number(stack[0]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_expression;

    fn compile(source: &str) -> Value {
        let json = parse_expression(source, false).unwrap();
        let compiled = Value::compile(json.clone());
        assert_eq!(compiled.to_json(), json);
        compiled
    }

    fn predicate(ast: &Value) -> Option<&Program> {
        ast.get("predicate")?
            .as_array()?
            .first()?
            .get("expr")?
            .numeric()
    }

    #[test]
    fn prepared_program_is_shared_by_ast_clones() {
        let ast = compile("[1..9][($+1) % 2 = 0]");
        let copy = ast.clone();
        let code = predicate(&ast).unwrap();
        assert!(std::ptr::eq(code, predicate(&copy).unwrap()));
        assert_eq!(
            code.run(&JsonValue::Number(3.0)),
            Some(JsonValue::Bool(true))
        );
        assert_eq!(
            code.run(&JsonValue::Number(4.0)),
            Some(JsonValue::Bool(false))
        );
        assert_eq!(code.run(&JsonValue::Null), None);
        let lambda = compile("function($n){-($n*2)+1}");
        let code = lambda.get("body").unwrap().numeric().unwrap();
        assert_eq!(
            code.run(&JsonValue::Number(3.0)),
            Some(JsonValue::Number(-5.0))
        );
    }

    #[test]
    fn only_numeric_pure_subtrees_are_eligible() {
        for source in [
            "[1..2][$$ = 1]",
            "[1..2][$ > $bound]",
            "[1..2][$random() < $]",
            "[1..2][($ > 0) = true]",
            "[1..2][$[1] = 0]",
            "[1..2][($a := 2; $ + 1)]",
            "[1..2][1+(2+(3+(4+(5+(6+(7+(8+$)))))))]",
        ] {
            assert!(predicate(&compile(source)).is_none(), "{source}");
        }
        let ast = compile("[0..1][1/$ > 2]");
        assert_eq!(predicate(&ast).unwrap().run(&JsonValue::Number(0.0)), None);
    }
}
