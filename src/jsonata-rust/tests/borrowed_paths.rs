use async_jsonata_rust::{Evaluator, JsonValue};
use serde_json::json;

#[test]
fn absolute_indexed_variables_evaluate_once_for_any_focus() {
    let evaluator = Evaluator::with_builtins();
    for input in [
        JsonValue::Undefined,
        JsonValue::from_serde_json(&json!([])),
        JsonValue::from_serde_json(&json!([{"v": 1}, {"v": 2}])),
    ] {
        for (source, expected) in [
            ("($a := [10, 20]; $a[0])", json!(10)),
            ("($a := [10, 20]; $a[-1])", json!(20)),
            ("($a := [10, 20]; $a[0][])", json!([10])),
            ("($a := [10, 20]; $a[$ > 10])", json!(20)),
            ("($a := [[10, 20], [30]]; $a[0][1])", json!(20)),
            ("($f := function($a){$a[0]*$a[1]}; $f([3,4]))", json!(12)),
        ] {
            let expression = evaluator.parse(source).unwrap();
            assert_eq!(
                evaluator
                    .evaluate(&expression, &input)
                    .unwrap()
                    .to_serde_json(),
                Some(expected),
                "{source} with {input:?}"
            );
        }
    }
}

#[test]
fn lambda_signature_receives_the_current_call_focus() {
    let evaluator = Evaluator::with_builtins();
    let expression = evaluator
        .parse("($f := function($n, $x)<ns-:s>{$x}; ['a', 'b'].$f(1))")
        .unwrap();
    assert_eq!(
        evaluator
            .evaluate(&expression, &JsonValue::Undefined)
            .unwrap()
            .to_serde_json(),
        Some(json!(["a", "b"]))
    );
}

#[test]
fn property_paths_preserve_per_parent_indices_and_array_boundaries() {
    let evaluator = Evaluator::with_builtins();
    let source = json!({
        "groups": [
            {"items": [{"v": 1}, {"v": 2}]},
            {"items": [{"v": 3}, {"v": 4}]}
        ],
        "nested": [[{"v": [5, 6]}], [{"v": [7]}]],
        "empty": []
    });
    let input = JsonValue::from_serde_json(&source);
    for (expression, expected) in [
        ("groups.items[0].v", json!([1, 3])),
        ("groups.items[-1].v", json!([2, 4])),
        ("groups.items[0.9].v", json!([1, 3])),
        ("groups[0].items[0].v[]", json!([1])),
        ("groups[0].items.v", json!([1, 2])),
        ("groups.items[0][0].v", json!([1, 3])),
        ("nested.v", json!([5, 6, 7])),
        ("groups.items[v > 2].v", json!([3, 4])),
        ("groups.items[0].v = [1, 3]", json!(true)),
        ("$.groups.items[0].v", json!([1, 3])),
        ("$$.groups.items[0].v", json!([1, 3])),
        ("($arg := groups; $arg.items[0].v)", json!([1, 3])),
        ("(function($arg){$arg.items[0].v})(groups)", json!([1, 3])),
    ] {
        let parsed = evaluator.parse(expression).unwrap();
        for _ in 0..3 {
            assert_eq!(
                evaluator.evaluate(&parsed, &input).unwrap().to_serde_json(),
                Some(expected.clone()),
                "{expression}"
            );
            assert_eq!(input.to_serde_json(), Some(source.clone()));
        }
    }
    for expression in ["groups.items[99].v", "groups.missing.v", "empty.v"] {
        let parsed = evaluator.parse(expression).unwrap();
        assert!(
            evaluator.evaluate(&parsed, &input).unwrap().is_undefined(),
            "{expression}"
        );
    }
}

#[test]
fn final_array_property_is_preserved_for_one_parent_and_flattened_for_many() {
    let evaluator = Evaluator::with_builtins();
    let input = JsonValue::from_serde_json(&json!({
        "rows": [{"values": [[1, 2], [3]]}, {"values": [[4]]}],
        "empty": []
    }));
    for (expression, expected) in [
        ("rows[0].values", json!([[1, 2], [3]])),
        ("rows.values", json!([[1, 2], [3], [4]])),
        ("rows[0].values[0]", json!([1, 2])),
        ("empty", json!([])),
    ] {
        let parsed = evaluator.parse(expression).unwrap();
        assert_eq!(
            evaluator.evaluate(&parsed, &input).unwrap().to_serde_json(),
            Some(expected),
            "{expression}"
        );
    }
}
