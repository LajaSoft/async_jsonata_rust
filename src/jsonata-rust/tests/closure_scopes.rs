use async_jsonata_rust::{Evaluator, JsonValue};
use serde_json::json;

#[test]
fn calls_preserve_capture_and_parameter_scope() {
    let evaluator = Evaluator::with_builtins();
    for (source, expected) in [
        (
            "($make:=function($x){function($y){$x+$y}}; $a:=$make(10); $b:=$make(20); [$a(1),$b(2),$a(3)])",
            json!([11, 22, 13]),
        ),
        (
            "($x:=99; $f:=function($x){$exists($x)}; [$f(),$f(1),$f()])",
            json!([false, true, false]),
        ),
        (
            "($f:=function($x){($x:=$x+1; function(){$x})}; $a:=$f(1); $b:=$f(10); [$a(),$b(),$a()])",
            json!([2, 11, 2]),
        ),
        (
            "($even:=function($n){$n=0 ? true : $odd($n-1)}; $odd:=function($n){$n=0 ? false : $even($n-1)}; [$even(10),$odd(10),$even(9)])",
            json!([true, false, false]),
        ),
    ] {
        let expression = evaluator.parse(source).unwrap();
        for _ in 0..3 {
            assert_eq!(
                evaluator.evaluate(&expression, &JsonValue::Undefined).unwrap().to_serde_json(),
                Some(expected.clone()),
                "{source}"
            );
            assert_eq!(
                futures::executor::block_on(evaluator.evaluate_async(&expression, &JsonValue::Undefined))
                    .unwrap().to_serde_json(),
                Some(expected.clone()),
                "{source} (async)"
            );
        }
    }
}
