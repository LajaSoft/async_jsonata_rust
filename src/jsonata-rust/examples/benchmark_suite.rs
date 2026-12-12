//! JSON-lines worker for the comparative benchmark. Timing excludes JSON I/O.
use async_jsonata_rust::{Evaluator, JsonValue};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    hint::black_box,
    io::{self, BufRead},
    time::Instant,
};

#[allow(
    clippy::result_large_err,
    reason = "Benchmark the native evaluator result without boxing errors"
)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let evaluator = Evaluator::with_builtins();
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line?)?;
        let expr = request["expr"].as_str().ok_or("missing expression")?;
        let input = request
            .get("data")
            .map(JsonValue::from_serde_json)
            .unwrap_or(JsonValue::Undefined);
        let bindings: HashMap<String, JsonValue> = request["bindings"]
            .as_object()
            .ok_or("missing bindings")?
            .iter()
            .map(|(k, v)| (k.clone(), JsonValue::from_serde_json(v)))
            .collect();
        let mode = request["mode"].as_str().unwrap_or("full-sync");
        let prepared = evaluator.parse(expr);
        let evaluate = |parsed: &async_jsonata_rust::Expression| match mode {
            "eval-async" | "full-async" => futures::executor::block_on(
                evaluator.evaluate_with_bindings_async(parsed, &input, &bindings),
            ),
            _ => evaluator.evaluate_with_bindings(parsed, &input, &bindings),
        };
        let prepared_callable =
            (mode == "call").then(|| prepared.as_ref().map_err(Clone::clone).and_then(evaluate));
        let args: Vec<JsonValue> = request
            .get("args")
            .and_then(Value::as_array)
            .map(|args| args.iter().map(JsonValue::from_serde_json).collect())
            .unwrap_or_default();
        let run = || match mode {
            "noop" => Ok(JsonValue::Undefined),
            "call" => match prepared_callable.as_ref() {
                Some(Ok(JsonValue::Function(function))) => {
                    futures::executor::block_on(function.call_forced(
                        async_jsonata_rust::types::FunctionContext::empty(),
                        args.clone(),
                    ))
                    .map_err(Into::into)
                }
                Some(Err(error)) => Err(error.clone()),
                _ => Err(async_jsonata_rust::Error::new(
                    "BENCHMARK",
                    "Call mode requires a function result",
                )),
            },
            "parse" => evaluator.parse(expr).map(|parsed| {
                black_box(parsed);
                JsonValue::Undefined
            }),
            "eval-sync" | "eval-async" => {
                prepared.as_ref().map_err(Clone::clone).and_then(evaluate)
            }
            "full-sync" | "full-async" => {
                evaluator.parse(expr).and_then(|parsed| evaluate(&parsed))
            }
            _ => Err(async_jsonata_rust::Error::new(
                "BENCHMARK",
                format!("Unknown timing mode: {mode}"),
            )),
        };
        let outcome = match run() {
            Ok(value) => match value.to_serde_json() {
                Some(value) => json!({"value": value}),
                None => json!({"undefined": true}),
            },
            Err(error) => {
                let mut outcome = json!({"code": error.code(), "message": error.message()});
                if let Some(position) = error.position() {
                    outcome["position"] = json!(position);
                }
                if let Some(token) = error.token() {
                    outcome["token"] = token.clone();
                }
                outcome
            }
        };
        let warmup = request["warmup"].as_u64().unwrap_or(0);
        for _ in 0..warmup {
            let _ = black_box(run());
        }
        let iterations = request["iterations"].as_u64().ok_or("missing iterations")?;
        let samples = request["samples"].as_u64().ok_or("missing samples")?;
        let mut timings = Vec::new();
        for _ in 0..samples {
            let start = Instant::now();
            for _ in 0..iterations {
                let _ = black_box(run());
            }
            timings.push(start.elapsed().as_secs_f64() * 1e6 / iterations as f64);
        }
        println!("{}", json!({"outcome": outcome, "samples_us": timings}));
    }
    Ok(())
}
