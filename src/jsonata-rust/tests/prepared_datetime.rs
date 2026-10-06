use async_jsonata_rust::{Evaluator, JsonValue};
use serde_json::json;

#[test]
fn prepared_date_masks_preserve_calls_and_overrides() {
    let evaluator = Evaluator::with_builtins();
    for (source, expected) in [
        (
            "$toMillis('2017-08-21', '[Y0001]-[M01]-[D01]')",
            json!(1503273600000_i64),
        ),
        (
            "'2017-08-21' ~> $toMillis('[Y0001]-[M01]-[D01]')",
            json!(1503273600000_i64),
        ),
        (
            "($p:='[Y0001]-[M01]-[D01]'; $toMillis('2017-08-21', $p))",
            json!(1503273600000_i64),
        ),
        (
            "($toMillis:=function($x,$p){42}; $toMillis('x','[Q]'))",
            json!(42),
        ),
        (
            "($toMillis:=function($x,$p){42}; 'x' ~> $toMillis('[Q]'))",
            json!(42),
        ),
    ] {
        let expression = evaluator.parse(source).unwrap();
        for _ in 0..3 {
            assert_eq!(
                evaluator
                    .evaluate(&expression, &JsonValue::Undefined)
                    .unwrap()
                    .to_serde_json(),
                Some(expected.clone()),
                "{source}"
            );
        }
    }
    let expression = evaluator.parse("$toMillis('x', '[Q]')").unwrap();
    assert!(evaluator
        .evaluate(&expression, &JsonValue::Undefined)
        .is_err());
    let expression = evaluator.parse("$toMillis(missing, '[Q]')").unwrap();
    assert!(evaluator
        .evaluate(&expression, &JsonValue::Undefined)
        .unwrap()
        .is_undefined());
}

#[test]
fn date_scanner_handles_boundaries_literals_and_invalid_input() {
    let evaluator = Evaluator::with_builtins();
    for (timestamp, picture) in [
        ("20170822", "[Y0001][M01][D01]"),
        ("2017ω08Σ22", "[Y0001]Ω[M01]ς[D01]"),
        ("2017.?08($22)", "[Y0001].?[M01]($[D01])"),
        (
            "TWENTY-SECOND August two thousand and seventeen",
            "[DW] [MNn] [Yw]",
        ),
        ("2017-08-22 gmt+00:00", "[Y]-[M]-[D] [z]"),
        ("2017-08-22 +0000", "[Y]-[M]-[D] [Z0001]"),
        ("2017-08-22nd", "[Y]-[M]-[D1o]"),
        ("2017-VIII-XXII", "[Y]-[MI]-[DI]"),
        ("2017-viii-xxii", "[Y]-[Mi]-[Di]"),
    ] {
        // Both literal pictures prepared in the AST and runtime pictures use
        // the same scanner, and must recognize the complete input.
        for source in [
            format!("$toMillis({}, {})", json!(timestamp), json!(picture)),
            format!(
                "($p := {}; $toMillis({}, $p))",
                json!(picture),
                json!(timestamp)
            ),
        ] {
            let expression = evaluator.parse(&source).unwrap();
            assert_eq!(
                evaluator
                    .evaluate(&expression, &JsonValue::Undefined)
                    .unwrap()
                    .to_serde_json(),
                Some(json!(1503360000000_i64)),
                "{source}",
            );
        }
    }
    for (timestamp, picture) in [
        ("2017-08-22 trailing", "[Y]-[M]-[D]"),
        ("2017-08-22\n", "[Y]-[M]-[D]"),
        ("201708", "[Y0001][M01][D01]"),
        (
            "twenty-potato August two thousand and seventeen",
            "[DW] [MNn] [Yw]",
        ),
        ("2017-08-22xx", "[Y]-[M]-[D1o]"),
        ("2017-08-22 +:00", "[Y]-[M]-[D] [Z]"),
        ("2017-08-22 GMT+00:", "[Y]-[M]-[D] [z]"),
    ] {
        let source = format!("$toMillis({}, {})", json!(timestamp), json!(picture));
        let expression = evaluator.parse(&source).unwrap();
        assert!(
            evaluator
                .evaluate(&expression, &JsonValue::Undefined)
                .unwrap()
                .is_undefined(),
            "{source}",
        );
    }
}
