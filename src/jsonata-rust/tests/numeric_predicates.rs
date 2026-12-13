use async_jsonata_rust::{Evaluator, JsonValue};
use serde_json::json;

#[test]
fn arithmetic_and_comparison_match_interpreted_expressions() {
    let ev = Evaluator::with_builtins();
    let data = JsonValue::from_serde_json(&json!([-7, -2, -1, 0, 0.25, 1, 2, 3, 4, 9, 42]));
    for op in ["=", "!=", "<", "<=", ">", ">="] {
        for arithmetic in ["$", "-$", "$ % 3", "($+1)*2-3", "($-1)/($+2)", "$*$"] {
            let condition = format!("{arithmetic} {op} 1");
            let reference = condition.replace('$', "$item");
            // Introducing a local binding keeps the reference on the general evaluator.
            let reference = format!("$[($item := $; {reference})]");
            let fast = ev.parse(format!("$[{condition}]")).unwrap();
            let slow = ev.parse(reference).unwrap();
            let result = ev.evaluate(&fast, &data);
            let expected = ev.evaluate(&slow, &data);
            match (result, expected) {
                (Ok(a), Ok(b)) => assert_eq!(a, b, "{condition}"),
                (Err(a), Err(b)) => assert_eq!(
                    (a.code(), a.message()),
                    (b.code(), b.message()),
                    "{condition}"
                ),
                pair => panic!("{condition}: {pair:?}"),
            }
        }
    }
}

#[test]
fn mixed_inputs_positions_and_outer_scope() {
    let ev = Evaluator::with_builtins();
    for (source, expected) in [
        ("[1,'1',null,2][$=1]", json!(1)),
        ("[1..5][$-1]", json!([1, 2, 3, 4, 5])),
        ("[1..5][-$]", json!(3)),
        ("$sum($map([1..4],function($x){$x*$x}))", json!(30)),
        ("$count([1..1000][$ % 2 = 0])", json!(500)),
        ("[1..6] ~> $filter(function($n){$n%2=0})", json!([2, 4, 6])),
        ("($k:=3; [1..5][$>$k])", json!([4, 5])),
        ("[1..3][$$=42]", json!([1, 2, 3])),
        ("$map([1,2],function($n){$+$n})", json!([43, 44])),
        ("$map([1,2],function($n,$i){$n+$i})", json!([1, 3])),
    ] {
        let expr = ev.parse(source).unwrap();
        assert_eq!(
            ev.evaluate(&expr, &JsonValue::Number(42.0))
                .unwrap()
                .to_serde_json(),
            Some(expected),
            "{source}"
        );
    }
}

#[test]
fn exceptional_operands_preserve_errors() {
    let ev = Evaluator::with_builtins();
    for (source, expected) in [
        ("[1,'a'][$ % 2 = 0]", "T2001"),
        ("[1,2][($/0)+1>0]", "D1001"),
        ("[1,2][$%0>0]", "T2010"),
        ("$map([1,'x'],function($n){$n+1})", "T2001"),
        ("$map(['x'],function($n)<n:n>{$n+1})", "T0410"),
    ] {
        let expr = ev.parse(source).unwrap();
        assert_eq!(
            ev.evaluate(&expr, &JsonValue::Null).unwrap_err().code(),
            expected,
            "{source}"
        );
    }
}
