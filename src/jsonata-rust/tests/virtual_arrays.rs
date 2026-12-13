use async_jsonata_rust::{types::ArrayElements, Evaluator, JsonArray, JsonValue};
use serde_json::json;

fn evaluate(source: &str, input: &JsonValue) -> JsonValue {
    let evaluator = Evaluator::with_builtins();
    evaluator
        .evaluate(&evaluator.parse(source).unwrap(), input)
        .unwrap()
}

fn array(elements: ArrayElements) -> JsonValue {
    JsonValue::Array(JsonArray::from_elements(elements, false, false))
}

#[test]
fn large_ranges_stay_virtual_through_composition() {
    let value = evaluate(
        "($a := [1..10000000]; $reverse($append($a, [0])))",
        &JsonValue::Null,
    );
    let JsonValue::Array(a) = &value else {
        panic!("expected array")
    };
    assert_eq!(a.elements.len(), 10_000_001);
    for (index, n) in [(0, 0), (1, 10_000_000), (10_000_000, 1)] {
        assert_eq!(
            a.elements.slot(index).unwrap().as_ref(),
            &JsonValue::Number(n as f64)
        );
    }
    assert!(!a.elements.is_materialized());
    assert_eq!(
        evaluate("$count($)", &value),
        JsonValue::Number(10_000_001.0)
    );
    assert_eq!(evaluate("$[-1]", &value), JsonValue::Number(1.0));
    assert!(!a.elements.is_materialized());
}

#[test]
fn edits_preserve_holes_and_do_not_mutate_clones() {
    let JsonValue::Array(mut a) = evaluate("[1..5]", &JsonValue::Null) else {
        panic!("expected range")
    };
    let original = a.clone();
    assert!(a.elements.set_slot(0, None));
    assert!(a.elements.set_slot(1, Some(JsonValue::Undefined)));
    assert!(a.elements.set_slot(2, Some(JsonValue::Null)));
    assert!(!a.elements.set_slot(5, None));
    assert!(a.elements.slot(0).is_none());
    assert!(matches!(
        a.elements.slot(1).as_deref(),
        Some(JsonValue::Undefined)
    ));
    assert!(matches!(
        a.elements.slot(2).as_deref(),
        Some(JsonValue::Null)
    ));
    assert_eq!(
        original.elements.slot(0).as_deref(),
        Some(&JsonValue::Number(1.0))
    );
    assert_eq!(a.elements[4], JsonValue::Number(5.0));
    assert!(a.elements.set_slot(4, Some(JsonValue::Bool(true))));
    assert_eq!(a.elements[4], JsonValue::Bool(true));
}

#[test]
fn sparse_callbacks_use_original_indices_and_skip_holes() {
    let mut slots = ArrayElements::sparse(12);
    assert!(slots.set_slot(3, Some(JsonValue::Number(7.0))));
    assert!(slots.set_slot(10, Some(JsonValue::Number(5.0))));
    let input = array(slots);
    for (expr, expected) in [
        ("$count($)", json!(12)),
        ("$sum($)", json!(12)),
        ("$average($)", json!(6)),
        ("$map($, function($v,$i){$i})", json!([3, 10])),
        ("$filter($, function($v,$i){$i=3})", json!(7)),
        ("$reduce($, function($a,$v,$i){$a+$i}, 0)", json!(13)),
        ("$reverse($)[1]", json!(5)),
    ] {
        assert_eq!(
            evaluate(expr, &input).to_serde_json(),
            Some(expected),
            "{expr}"
        );
    }
    assert!(evaluate("$[1]", &input).is_undefined());
}

#[test]
fn range_errors_and_boundaries() {
    let evaluator = Evaluator::with_builtins();
    for (expr, code) in [
        ("[0..1e20]", "D2014"),
        ("[-1e20..1e20]", "D2014"),
        ("[0..10000000]", "D2014"),
        ("[1.1..2]", "T2003"),
        ("[1..2.1]", "T2004"),
    ] {
        let error = evaluator
            .evaluate(&evaluator.parse(expr).unwrap(), &JsonValue::Null)
            .unwrap_err();
        assert_eq!(error.code(), code, "{expr}");
    }
    for (expr, expected) in [
        ("[2..1]", json!([])),
        ("[2..2]", json!([2])),
        ("$count([1..10000000])", json!(10000000)),
        ("[1..10000000] ~> $count()", json!(10000000)),
        ("[1..10000000][-1]", json!(10000000)),
        ("$max($reverse([1..10000000]))", json!(10000000)),
        ("$min([-3..4])", json!(-3)),
        (
            "$reverse([0,1..3,4,5..7,8])",
            json!([8, 7, 6, 5, 4, 3, 2, 1, 0]),
        ),
        ("[[1..3], [4..5]]", json!([[1, 2, 3], [4, 5]])),
        (
            "($count := function($a){$a[-1]}; $count([10..15]))",
            json!(15),
        ),
    ] {
        assert_eq!(
            evaluate(expr, &JsonValue::Null).to_serde_json(),
            Some(expected),
            "{expr}"
        );
    }
}

#[test]
fn repeated_values_and_sparse_edits_round_trip() {
    let mut items = ArrayElements::repeat(JsonValue::Number(3.0), 4);
    assert!(items.set_slot(1, None));
    assert!(items.set_slot(2, Some(JsonValue::Number(10.0))));
    let input = array(items);
    let reversed = evaluate("$reverse($append($,[1..2]))", &input);
    assert_eq!(
        reversed.to_serde_json(),
        Some(json!([2, 1, 3, 10, null, 3]))
    );
    assert_eq!(evaluate("$sum($)", &reversed), JsonValue::Number(19.0));
}

#[test]
fn slices_cross_segments_and_keep_edits_after_reversal() {
    let JsonValue::Array(mut a) = evaluate("[0,1..4,5,6..8]", &JsonValue::Null) else {
        panic!("expected array")
    };
    assert!(a.elements.set_slot(3, None));
    assert!(a.elements.set_slot(7, Some(JsonValue::Bool(true))));
    for _ in 0..2 {
        for start in 0..=a.elements.len() {
            for end in start..=a.elements.len() {
                let slice = a.elements.slice(start..end).unwrap();
                assert_eq!(slice.len(), end - start);
                for index in start..end {
                    assert_eq!(slice.slot(index - start), a.elements.slot(index));
                }
            }
        }
        a.elements.reverse();
    }
    assert!(a.elements.slice(0..10).is_none());
    assert!(!a.elements.is_materialized());
}

#[test]
fn mixed_sparse_segments_keep_indices_without_dense_storage() {
    let mut slots = ArrayElements::sparse(10_000_000);
    assert!(slots.set_slot(8_000_000, Some(JsonValue::Number(5.0))));
    let joined = evaluate("$append([1..2], $)", &array(slots));
    assert_eq!(
        evaluate("$map($, function($v,$i){$i})", &joined).to_serde_json(),
        Some(json!([0, 1, 8000002]))
    );
    assert_eq!(evaluate("$[$ > 2]", &joined), JsonValue::Number(5.0));
    assert_eq!(evaluate("$sum($)", &joined), JsonValue::Number(8.0));
    let JsonValue::Array(a) = joined else {
        panic!("expected array")
    };
    assert!(!a.elements.is_materialized());
}

#[test]
fn aggregates_match_dense_evaluation_including_rounding() {
    for expr in [
        "[1..1000]",
        "[-100..100]",
        "$reverse([2..501])",
        "[9007199254740980..9007199254740991]",
    ] {
        let input = evaluate(expr, &JsonValue::Null);
        let JsonValue::Array(a) = &input else {
            panic!("expected virtual array")
        };
        let dense = array(
            a.elements
                .values()
                .map(|item| item.into_owned())
                .collect::<Vec<_>>()
                .into(),
        );
        for op in ["$min($)", "$max($)", "$sum($)", "$average($)"] {
            assert_eq!(evaluate(op, &input), evaluate(op, &dense), "{op} on {expr}");
        }
        assert!(!a.elements.is_materialized());
    }
}

#[test]
fn append_rejects_length_overflow() {
    let input = array(ArrayElements::sparse(usize::MAX));
    let evaluator = Evaluator::with_builtins();
    for expr in ["$append($,[1])", "[$,1]"] {
        let error = evaluator
            .evaluate(&evaluator.parse(expr).unwrap(), &input)
            .unwrap_err();
        assert_eq!(error.code(), "D2014");
    }
}

#[test]
fn dense_clones_and_joined_segments_are_copy_on_write() {
    let source = ArrayElements::from(vec![JsonValue::Bool(true), JsonValue::Bool(false)]);
    let mut changed = source.clone();
    assert!(std::ptr::eq(&source[0], &changed[0]));
    assert!(changed.set_slot(1, Some(JsonValue::Null)));
    assert_eq!(source[1], JsonValue::Bool(false));
    let input = array(source);
    let joined = evaluate("$reverse($append($,[1..3]))", &input);
    assert_eq!(joined.to_serde_json(), Some(json!([3, 2, 1, false, true])));
    assert_eq!(input.to_serde_json(), Some(json!([true, false])));
}
