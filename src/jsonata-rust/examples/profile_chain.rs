//! Counts allocations in closure construction and invocation; not a timing benchmark.
use async_jsonata_rust::types::{FunctionContext, JsonArray};
use async_jsonata_rust::{Evaluator, JsonValue};
use serde_json::json;
use std::{
    alloc::{GlobalAlloc, Layout, System},
    hint::black_box,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

struct CountingAllocator;
static ENABLED: AtomicBool = AtomicBool::new(false);
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if ENABLED.load(Ordering::Relaxed) {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
            BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        }
        // SAFETY: the caller's allocation layout is forwarded unchanged.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: pointer and layout are forwarded to their original allocator.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if ENABLED.load(Ordering::Relaxed) {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
            BYTES.fetch_add(size, Ordering::Relaxed);
        }
        // SAFETY: pointer, original layout and requested size are forwarded unchanged.
        unsafe { System.realloc(ptr, layout, size) }
    }
}
fn count<T>(name: &str, mut run: impl FnMut() -> T) -> serde_json::Value {
    for _ in 0..5 {
        drop(black_box(run()));
    }
    ALLOCATIONS.store(0, Ordering::Relaxed);
    BYTES.store(0, Ordering::Relaxed);
    ENABLED.store(true, Ordering::Relaxed);
    let iterations = 50;
    for _ in 0..iterations {
        drop(black_box(run()));
    }
    ENABLED.store(false, Ordering::Relaxed);
    json!({"stage": name, "iterations": iterations, "allocations_per_op": ALLOCATIONS.load(Ordering::Relaxed) / iterations, "allocated_bytes_per_op": BYTES.load(Ordering::Relaxed) / iterations})
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let evaluator = Evaluator::with_builtins();
    let spec: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../jsonata/test/test-suite/groups/function-applications/case014.json"
    ))?)?;
    let source = spec["expr"].as_str().ok_or("missing expression")?;
    let full = evaluator.parse(source)?;
    let prefix = source
        .split(";[1..5]")
        .next()
        .ok_or("missing chain prefix")?;
    let build_source = format!("{prefix};$sumsq)");
    let build = evaluator.parse(&build_source)?;
    let value = evaluator.evaluate(&build, &JsonValue::Undefined)?;
    let callable = match value {
        JsonValue::Function(f) => f,
        _ => return Err("builder did not return function".into()),
    };
    let args = vec![JsonValue::Array(JsonArray::new(
        (1..=5).map(|n| JsonValue::Number(n as f64)).collect(),
        false,
        false,
    ))];
    let call = || {
        futures::executor::block_on(callable.call_forced(FunctionContext::empty(), args.clone()))
            .expect("invoke chain")
    };
    assert_eq!(call().to_serde_json(), Some(json!("225")));
    let reduce = evaluator.parse("($add:=function($a,$b){$a+$b};$reduce([1..1000],$add,0))")?;
    let results = vec![
        count("parse", || evaluator.parse(source).expect("parse")),
        count("build-chain", || {
            evaluator
                .evaluate(&build, &JsonValue::Undefined)
                .expect("build chain")
        }),
        count("invoke-chain", call),
        count("evaluate-full", || {
            evaluator
                .evaluate(&full, &JsonValue::Undefined)
                .expect("evaluate")
        }),
        count("reduce-1000", || {
            evaluator
                .evaluate(&reduce, &JsonValue::Undefined)
                .expect("reduce")
        }),
    ];
    println!("{}", serde_json::to_string_pretty(&results)?);
    Ok(())
}
