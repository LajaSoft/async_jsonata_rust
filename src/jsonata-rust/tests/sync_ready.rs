//! Regressions for the ready-first synchronous facade and pending handoff.
use std::any::Any;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc, Arc, Mutex,
};
use std::task::{Poll, Waker};
use std::time::Duration;

use async_jsonata_rust::types::{FunctionContext, JsonCallable, JsonError, JsonFunction};
use async_jsonata_rust::{Evaluator, FunctionRegistry, JsonValue};
use futures::future::BoxFuture;

type Handler = dyn Fn() -> BoxFuture<'static, Result<JsonValue, JsonError>> + Send + Sync;
struct TestCallable(Arc<Handler>);
impl JsonCallable for TestCallable {
    fn call(
        &self,
        _: FunctionContext,
        _: Vec<JsonValue>,
    ) -> BoxFuture<'static, Result<JsonValue, JsonError>> {
        (self.0)()
    }
    fn arity(&self) -> Option<usize> {
        Some(0)
    }
    fn as_any(&self) -> &(dyn Any + Send + Sync) {
        self
    }
}
fn evaluator(
    handler: impl Fn() -> BoxFuture<'static, Result<JsonValue, JsonError>> + Send + Sync + 'static,
) -> Evaluator {
    let mut registry = FunctionRegistry::with_builtins();
    registry.insert(
        "probe",
        JsonFunction::new(Arc::new(TestCallable(Arc::new(handler)))),
    );
    Evaluator::new(registry)
}

#[test]
fn ready_callable_completes_on_caller_thread() {
    let observed = Arc::new(Mutex::new(None));
    let output = Arc::clone(&observed);
    let evaluator = evaluator(move || {
        let output = Arc::clone(&output);
        Box::pin(async move {
            *output.lock().unwrap() = Some(std::thread::current().id());
            Ok(JsonValue::Number(42.0))
        })
    });
    let expr = evaluator.parse("$probe()").unwrap();
    let result = evaluator.evaluate(&expr, &JsonValue::Undefined).unwrap();
    assert_eq!(result, JsonValue::Number(42.0));
    assert_eq!(*observed.lock().unwrap(), Some(std::thread::current().id()));
}

#[test]
fn pending_handoff_preserves_future_and_allows_nested_sync_call() {
    let calls = Arc::new(AtomicUsize::new(0));
    let polls = Arc::new(AtomicUsize::new(0));
    let callable_calls = Arc::clone(&calls);
    let callable_polls = Arc::clone(&polls);
    let evaluator = evaluator(move || {
        callable_calls.fetch_add(1, Ordering::SeqCst);
        let polls = Arc::clone(&callable_polls);
        Box::pin(futures::future::poll_fn(move |cx| {
            if polls.fetch_add(1, Ordering::SeqCst) == 0 {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            Poll::Ready(Ok(JsonValue::Number(42.0)))
        }))
    });
    let expr = evaluator.parse("$probe() + 1").unwrap();
    let result =
        futures::executor::block_on(async { evaluator.evaluate(&expr, &JsonValue::Undefined) })
            .unwrap();
    assert_eq!(result, JsonValue::Number(43.0));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "handoff must not restart the callable"
    );
    assert_eq!(polls.load(Ordering::SeqCst), 2);
}

#[test]
fn wake_from_first_poll_reaches_pending_worker() {
    let evaluator = evaluator(|| {
        let ready = Arc::new(AtomicBool::new(false));
        let initial_waker = Arc::new(Mutex::new(None::<Waker>));
        let (sender, receiver) = mpsc::channel();
        let completed = Arc::clone(&ready);
        let stored = Arc::clone(&initial_waker);
        std::thread::spawn(move || {
            // Wake only after the worker has polled, using the caller's waker.
            receiver.recv_timeout(Duration::from_secs(2)).unwrap();
            completed.store(true, Ordering::SeqCst);
            stored.lock().unwrap().take().unwrap().wake();
        });
        let mut sender = Some(sender);
        let mut first_poll = true;
        Box::pin(futures::future::poll_fn(move |cx| {
            if ready.load(Ordering::SeqCst) {
                return Poll::Ready(Ok(JsonValue::Number(42.0)));
            }
            if first_poll {
                first_poll = false;
                *initial_waker.lock().unwrap() = Some(cx.waker().clone());
                return Poll::Pending;
            }
            if let Some(sender) = sender.take() {
                sender.send(()).unwrap();
            }
            Poll::Pending
        }))
    });
    let (sender, receiver) = mpsc::channel();
    let evaluation = std::thread::spawn(move || {
        let expr = evaluator.parse("$probe()").unwrap();
        sender
            .send(evaluator.evaluate(&expr, &JsonValue::Undefined))
            .unwrap();
    });
    let result = receiver
        .recv_timeout(Duration::from_secs(3))
        .expect("the original waker's notification must reach the worker")
        .unwrap();
    assert_eq!(result, JsonValue::Number(42.0));
    evaluation.join().unwrap();
}

#[test]
fn pending_callable_panic_is_not_reported_as_recursion_error() {
    let evaluator = evaluator(|| {
        let mut first_poll = true;
        Box::pin(futures::future::poll_fn(move |cx| {
            if first_poll {
                first_poll = false;
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            panic!("custom callable failure");
        }))
    });
    let expr = evaluator.parse("$probe()").unwrap();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        evaluator
            .evaluate(&expr, &JsonValue::Undefined)
            .map_err(Box::new)
    }))
    .expect_err("user panic must propagate");
    assert_eq!(
        panic.downcast_ref::<&str>(),
        Some(&"custom callable failure")
    );
}

#[test]
fn ready_recursion_grows_a_small_caller_stack() {
    let evaluator = Evaluator::with_builtins();
    let expr = evaluator
        .parse("($rec := function($n){ $n = 0 ? 0 : $rec($n-1) + $n }; $rec(1500))")
        .unwrap();
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            let result = evaluator.evaluate(&expr, &JsonValue::Undefined).unwrap();
            assert_eq!(result, JsonValue::Number(1_125_750.0));
        })
        .unwrap()
        .join()
        .unwrap();
}
