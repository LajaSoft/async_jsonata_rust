use std::collections::HashMap;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures::task::{waker, ArcWake, AtomicWaker};

use serde_json::Value;

use crate::error::Error;
use crate::evaluator;
use crate::parser;
use crate::registry;
use crate::types::{Budget, JsonFunction, JsonValue};

/// Initial stack size (bytes) for the worker used when sync evaluation suspends.
///
/// The evaluator is `.await`-driven end to end: deeply recursive JSONata
/// (recursive lambdas / higher-order functions) builds a correspondingly deep
/// chain of boxed `eval` futures, and polling that chain consumes native stack
/// proportional to the recursion depth. Rather than pre-reserving a huge stack
/// to survive the worst case (the old approach used hundreds of MiB and still
/// hard-crashed once a recursion outran it), the evaluator now **grows the stack
/// on demand** while polling (see `GrowStack` in `evaluator.rs`). So this is only
/// the *base* stack for the worker thread — an ordinary 8 MiB, like a normal OS
/// thread — and deep recursion allocates further segments as needed, bounded by
/// the non-tail recursion guard rather than by a fixed stack size. Callers can
/// still tune the base per evaluator. Ready futures complete on the caller's
/// stack with the same growth protection. `evaluate_async` uses the caller's
/// executor (which grows the same way).
pub const DEFAULT_SYNC_STACK_SIZE: usize = 8 * 1024 * 1024;

/// Default red zone (bytes) for on-demand native-stack growth: the evaluator
/// allocates a fresh stack segment when fewer than this many bytes remain.
/// Sized to comfortably cover the synchronous helper frames between two
/// consecutive `eval` calls (path / step / dispatch machinery).
pub const DEFAULT_STACK_RED_ZONE: usize = 1024 * 1024;

/// Default size (bytes) of each fresh native-stack segment allocated on demand
/// when the red zone is hit. Deep recursion chains several together as needed.
pub const DEFAULT_STACK_GROW_SIZE: usize = 8 * 1024 * 1024;

/// Default maximum *non-tail* lambda-call nesting depth before an evaluation
/// aborts with `U1001`. Because the native stack grows on demand, this — not a
/// fixed stack size — is what bounds runaway non-tail recursion. It sits well
/// above the deepest non-tail recursion in the compatibility suite (~150) and
/// any realistic query, while keeping a runaway's transient footprint modest.
pub const DEFAULT_MAX_NON_TAIL_DEPTH: usize = 2_500;

/// Default backstop on successive tail-call steps the trampoline drives before
/// aborting with `U1001`. Tail recursion runs in O(1) native stack, so this is
/// an execution budget (mirroring the reference engine's timebox), not a stack
/// bound; it sits an order of magnitude above the deepest tail recursion in the
/// compatibility suite (~6.5k).
pub const DEFAULT_MAX_TAIL_CALL_STEPS: usize = 100_000;

/// Tunable limits and stack-growth knobs applied to each evaluation.
///
/// Every evaluation seeds a fresh per-run budget from these values, so the
/// recursion limits are execution budgets owned by the evaluation (see
/// [`crate::types::Budget`]) rather than global constants. The recursion limits
/// accept `None` to disable that guard entirely (unbounded), which is only safe
/// when the expression is trusted to terminate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EvaluatorOptions {
    /// Initial OS thread stack size when synchronous evaluation suspends.
    /// Ignored by the async methods (which use the caller's executor).
    pub sync_stack_size: usize,
    /// Grow the native stack when fewer than this many bytes remain.
    pub stack_red_zone: usize,
    /// Size of each fresh native-stack segment allocated on demand.
    pub stack_grow_size: usize,
    /// Maximum non-tail lambda-call nesting depth; `None` disables the guard.
    pub max_non_tail_depth: Option<usize>,
    /// Maximum successive tail-call steps; `None` disables the backstop.
    pub max_tail_call_steps: Option<usize>,
}

impl Default for EvaluatorOptions {
    fn default() -> Self {
        Self {
            sync_stack_size: DEFAULT_SYNC_STACK_SIZE,
            stack_red_zone: DEFAULT_STACK_RED_ZONE,
            stack_grow_size: DEFAULT_STACK_GROW_SIZE,
            max_non_tail_depth: Some(DEFAULT_MAX_NON_TAIL_DEPTH),
            max_tail_call_steps: Some(DEFAULT_MAX_TAIL_CALL_STEPS),
        }
    }
}

impl EvaluatorOptions {
    fn make_budget(&self) -> Arc<Budget> {
        Arc::new(Budget::new(
            self.max_non_tail_depth,
            self.max_tail_call_steps,
            self.stack_red_zone,
            self.stack_grow_size,
        ))
    }
}

/// Keeps one stable waker across the first poll and a possible thread handoff.
/// A callable may retain the first poll's waker; forwarding its notifications
/// avoids losing wakeups when the worker installs its executor's waker.
struct SyncWake {
    worker: AtomicWaker,
}

impl ArcWake for SyncWake {
    fn wake_by_ref(arc_self: &Arc<Self>) {
        arc_self.worker.wake();
    }
}

/// Polls once on the caller: builtins and ready callables complete without an
/// OS thread or nested executor. A suspended future continues on a scoped
/// worker with the same waker and its existing state, never restarting work.
/// Stack growth also wraps the root poll: constructing the first recursive
/// evaluator future can need more stack before reaching a `GrowStack` node.
fn block_on_worker<F>(future: F, options: EvaluatorOptions) -> Result<JsonValue, Error>
where
    F: std::future::Future<Output = Result<JsonValue, Error>> + Send,
{
    let wake = Arc::new(SyncWake {
        worker: AtomicWaker::new(),
    });
    let stable_waker = waker(Arc::clone(&wake));
    let mut future = std::pin::pin!(future);
    let mut poll = || {
        stacker::maybe_grow(options.stack_red_zone, options.stack_grow_size, || {
            future
                .as_mut()
                .poll(&mut Context::from_waker(&stable_waker))
        })
    };
    if let Poll::Ready(result) = poll() {
        return result;
    }

    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(options.sync_stack_size)
            .spawn_scoped(scope, move || {
                futures::executor::block_on(futures::future::poll_fn(|cx| {
                    wake.worker.register(cx.waker());
                    poll()
                }))
            })
            .map_err(|error| {
                Error::new(
                    "U1002",
                    format!("Failed to spawn synchronous evaluation thread: {error}"),
                )
            })?
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// Parsed JSONata expression wrapper.
///
/// # Examples
/// ```rust
/// let expr = async_jsonata_rust::Parser::new().parse("Account.Order[0]")?;
/// assert_eq!(expr.source(), "Account.Order[0]");
/// # Ok::<(), async_jsonata_rust::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct Expression {
    source: String,
    ast: crate::execution::Value,
    json_ast: std::sync::OnceLock<Value>,
}

impl Expression {
    /// Returns original JSONata expression source.
    ///
    /// # Examples
    /// ```rust
    /// let expr = async_jsonata_rust::Parser::new().parse("1")?;
    /// assert_eq!(expr.source(), "1");
    /// # Ok::<(), async_jsonata_rust::Error>(())
    /// ```
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Returns parsed AST in JSON representation.
    ///
    /// # Examples
    /// ```rust
    /// let expr = async_jsonata_rust::Parser::new().parse("1")?;
    /// assert_eq!(expr.ast()["type"], "number");
    /// # Ok::<(), async_jsonata_rust::Error>(())
    /// ```
    pub fn ast(&self) -> &Value {
        self.json_ast.get_or_init(|| self.ast.to_json())
    }

    /// Consumes wrapper and returns AST value.
    ///
    /// # Examples
    /// ```rust
    /// let expr = async_jsonata_rust::Parser::new().parse("1")?;
    /// let ast = expr.into_ast();
    /// assert!(ast.is_object());
    /// # Ok::<(), async_jsonata_rust::Error>(())
    /// ```
    pub fn into_ast(self) -> Value {
        self.json_ast
            .into_inner()
            .unwrap_or_else(|| self.ast.to_json())
    }
}

/// Stable parser entry-point for parsing JSONata expressions.
///
/// # Examples
/// ```rust
/// let parser = async_jsonata_rust::Parser::new();
/// let expr = parser.parse("foo.bar")?;
/// assert_eq!(expr.ast()["type"], "path");
/// # Ok::<(), async_jsonata_rust::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct Parser {
    recover: bool,
}

impl Default for Parser {
    fn default() -> Self {
        Self::new()
    }
}

impl Parser {
    /// Creates parser with default strict mode (`recover = false`).
    ///
    /// # Examples
    /// ```rust
    /// let parser = async_jsonata_rust::Parser::new();
    /// let expr = parser.parse("a.b")?;
    /// assert_eq!(expr.ast()["type"], "path");
    /// # Ok::<(), async_jsonata_rust::Error>(())
    /// ```
    pub fn new() -> Self {
        Self { recover: false }
    }

    /// Enables/disables recover mode from JSONata parser.
    ///
    /// # Examples
    /// ```rust
    /// let parser = async_jsonata_rust::Parser::new().with_recover(true);
    /// let expr = parser.parse("1+")?;
    /// assert!(expr.ast().get("errors").is_some());
    /// # Ok::<(), async_jsonata_rust::Error>(())
    /// ```
    pub fn with_recover(mut self, recover: bool) -> Self {
        self.recover = recover;
        self
    }

    /// Parses expression and returns stable `Expression` wrapper.
    ///
    /// # Examples
    /// ```rust
    /// let expression = async_jsonata_rust::Parser::new().parse("foo")?;
    /// assert_eq!(expression.source(), "foo");
    /// # Ok::<(), async_jsonata_rust::Error>(())
    /// ```
    pub fn parse(&self, source: impl Into<String>) -> Result<Expression, Error> {
        let source = source.into();
        let ast = parser::parse_expression(&source, self.recover)?;
        Ok(Expression {
            source,
            ast: crate::execution::Value::compile(ast),
            json_ast: std::sync::OnceLock::new(),
        })
    }
}

/// Stable function registry wrapper.
///
/// # Examples
/// ```rust
/// let registry = async_jsonata_rust::FunctionRegistry::with_builtins();
/// assert!(registry.contains("sqrt"));
/// ```
#[derive(Clone, Default)]
pub struct FunctionRegistry {
    functions: Arc<HashMap<String, JsonFunction>>,
}

impl FunctionRegistry {
    /// Creates empty registry.
    ///
    /// # Examples
    /// ```rust
    /// let registry = async_jsonata_rust::FunctionRegistry::new();
    /// assert!(registry.is_empty());
    /// ```
    pub fn new() -> Self {
        Self {
            functions: Arc::new(HashMap::new()),
        }
    }

    /// Creates registry preloaded with built-ins.
    ///
    /// # Examples
    /// ```rust
    /// let registry = async_jsonata_rust::FunctionRegistry::with_builtins();
    /// assert!(registry.contains("abs"));
    /// ```
    pub fn with_builtins() -> Self {
        Self {
            functions: Arc::new(registry::create_builtin_registry()),
        }
    }

    /// Registers function by name.
    ///
    /// # Examples
    /// ```rust
    /// use std::any::Any;
    /// use std::sync::Arc;
    /// use futures::future::BoxFuture;
    /// use async_jsonata_rust::types::{FunctionContext, JsonCallable, JsonError, JsonFunction, JsonValue};
    ///
    /// #[derive(Clone)]
    /// struct IdFn;
    /// impl JsonCallable for IdFn {
    ///     fn call(&self, _ctx: FunctionContext, args: Vec<JsonValue>) -> BoxFuture<'static, Result<JsonValue, JsonError>> {
    ///         Box::pin(async move { Ok(args.into_iter().next().unwrap_or(JsonValue::Undefined)) })
    ///     }
    ///     fn as_any(&self) -> &(dyn Any + Send + Sync) { self }
    /// }
    ///
    /// let mut registry = async_jsonata_rust::FunctionRegistry::new();
    /// registry.insert("id", JsonFunction::new(Arc::new(IdFn)));
    /// assert!(registry.contains("id"));
    /// ```
    pub fn insert(&mut self, name: impl Into<String>, function: JsonFunction) {
        Arc::make_mut(&mut self.functions).insert(name.into(), function);
    }

    /// Gets function by name.
    ///
    /// # Examples
    /// ```rust
    /// let registry = async_jsonata_rust::FunctionRegistry::with_builtins();
    /// assert!(registry.get("sqrt").is_some());
    /// ```
    pub fn get(&self, name: &str) -> Option<&JsonFunction> {
        self.functions.get(name)
    }

    /// Checks if function exists.
    ///
    /// # Examples
    /// ```rust
    /// let registry = async_jsonata_rust::FunctionRegistry::with_builtins();
    /// assert!(registry.contains("round"));
    /// ```
    pub fn contains(&self, name: &str) -> bool {
        self.functions.contains_key(name)
    }

    /// Returns number of registered functions.
    ///
    /// # Examples
    /// ```rust
    /// let registry = async_jsonata_rust::FunctionRegistry::with_builtins();
    /// assert!(registry.len() > 0);
    /// ```
    pub fn len(&self) -> usize {
        self.functions.len()
    }

    /// Returns true for empty registry.
    ///
    /// # Examples
    /// ```rust
    /// let registry = async_jsonata_rust::FunctionRegistry::new();
    /// assert!(registry.is_empty());
    /// ```
    pub fn is_empty(&self) -> bool {
        self.functions.is_empty()
    }

    /// Returns registry as map reference.
    ///
    /// # Examples
    /// ```rust
    /// let registry = async_jsonata_rust::FunctionRegistry::with_builtins();
    /// assert!(registry.as_map().contains_key("abs"));
    /// ```
    pub fn as_map(&self) -> &HashMap<String, JsonFunction> {
        &self.functions
    }

    pub(crate) fn as_shared_map(&self) -> &Arc<HashMap<String, JsonFunction>> {
        &self.functions
    }

    /// Consumes wrapper and returns inner map.
    ///
    /// # Examples
    /// ```rust
    /// let registry = async_jsonata_rust::FunctionRegistry::with_builtins();
    /// let map = registry.into_inner();
    /// assert!(map.contains_key("abs"));
    /// ```
    pub fn into_inner(self) -> HashMap<String, JsonFunction> {
        Arc::unwrap_or_clone(self.functions)
    }
}

/// Stable evaluator facade.
///
/// End-to-end evaluation is available for parser/runtime features currently implemented
/// in this crate. Full JSONata-js parity is still in progress.
///
/// # Examples
/// ```rust
/// let evaluator = async_jsonata_rust::Evaluator::with_builtins();
/// let expression = evaluator.parse("1")?;
/// let result = evaluator.evaluate(&expression, &async_jsonata_rust::JsonValue::Null);
/// assert_eq!(result?, async_jsonata_rust::JsonValue::Number(1.0));
/// # Ok::<(), async_jsonata_rust::Error>(())
/// ```
#[derive(Clone)]
pub struct Evaluator {
    functions: FunctionRegistry,
    options: EvaluatorOptions,
}

impl Default for Evaluator {
    fn default() -> Self {
        Self::new(FunctionRegistry::default())
    }
}

impl Evaluator {
    /// Creates evaluator with empty registry.
    ///
    /// # Examples
    /// ```rust
    /// let evaluator = async_jsonata_rust::Evaluator::new(async_jsonata_rust::FunctionRegistry::new());
    /// assert!(evaluator.function_registry().is_empty());
    /// ```
    pub fn new(functions: FunctionRegistry) -> Self {
        Self {
            functions,
            options: EvaluatorOptions::default(),
        }
    }

    /// Creates evaluator with built-in registry.
    ///
    /// # Examples
    /// ```rust
    /// let evaluator = async_jsonata_rust::Evaluator::with_builtins();
    /// assert!(evaluator.function_registry().contains("sqrt"));
    /// ```
    pub fn with_builtins() -> Self {
        Self::new(FunctionRegistry::with_builtins())
    }

    /// Sets the initial OS thread stack size used when synchronous evaluation
    /// suspends. Futures ready on the first poll complete on the caller thread.
    ///
    /// The default is [`DEFAULT_SYNC_STACK_SIZE`]. This is only the *base* stack:
    /// the evaluator grows the native stack on demand while polling, so deep
    /// recursion no longer requires a large base here. Async evaluation methods
    /// use the caller's executor and ignore this setting.
    ///
    /// # Examples
    /// ```rust
    /// let evaluator = async_jsonata_rust::Evaluator::with_builtins()
    ///     .with_sync_stack_size(32 * 1024 * 1024);
    /// assert_eq!(evaluator.sync_stack_size(), 32 * 1024 * 1024);
    /// ```
    pub fn with_sync_stack_size(mut self, stack_size: usize) -> Self {
        self.options.sync_stack_size = stack_size;
        self
    }

    /// Returns the configured synchronous evaluation thread stack size.
    pub fn sync_stack_size(&self) -> usize {
        self.options.sync_stack_size
    }

    /// Replaces the full set of [`EvaluatorOptions`] (recursion budgets and
    /// stack-growth knobs) applied to each evaluation.
    ///
    /// # Examples
    /// ```rust
    /// use async_jsonata_rust::{Evaluator, EvaluatorOptions};
    ///
    /// let options = EvaluatorOptions {
    ///     max_tail_call_steps: None, // unbounded tail recursion
    ///     ..EvaluatorOptions::default()
    /// };
    /// let evaluator = Evaluator::with_builtins().with_options(options);
    /// assert_eq!(evaluator.options().max_tail_call_steps, None);
    /// ```
    pub fn with_options(mut self, options: EvaluatorOptions) -> Self {
        self.options = options;
        self
    }

    /// Returns the evaluator's configured options.
    pub fn options(&self) -> &EvaluatorOptions {
        &self.options
    }

    /// Sets the maximum non-tail lambda-call nesting depth (`None` = unbounded).
    ///
    /// # Examples
    /// ```rust
    /// let evaluator = async_jsonata_rust::Evaluator::with_builtins()
    ///     .with_max_non_tail_depth(Some(10_000));
    /// assert_eq!(evaluator.options().max_non_tail_depth, Some(10_000));
    /// ```
    pub fn with_max_non_tail_depth(mut self, depth: Option<usize>) -> Self {
        self.options.max_non_tail_depth = depth;
        self
    }

    /// Sets the maximum number of successive tail-call steps the trampoline
    /// drives before aborting with `U1001` (`None` = unbounded).
    ///
    /// # Examples
    /// ```rust
    /// let evaluator = async_jsonata_rust::Evaluator::with_builtins()
    ///     .with_max_tail_call_steps(Some(1_000_000));
    /// assert_eq!(evaluator.options().max_tail_call_steps, Some(1_000_000));
    /// ```
    pub fn with_max_tail_call_steps(mut self, steps: Option<usize>) -> Self {
        self.options.max_tail_call_steps = steps;
        self
    }

    /// Parses expression using stable parser API.
    ///
    /// # Examples
    /// ```rust
    /// let evaluator = async_jsonata_rust::Evaluator::with_builtins();
    /// let expression = evaluator.parse("foo.bar")?;
    /// assert_eq!(expression.ast()["type"], "path");
    /// # Ok::<(), async_jsonata_rust::Error>(())
    /// ```
    pub fn parse(&self, source: impl Into<String>) -> Result<Expression, Error> {
        Parser::new().parse(source)
    }

    /// Evaluates parsed expression against input JSON.
    ///
    /// # Examples
    /// ```rust
    /// let evaluator = async_jsonata_rust::Evaluator::with_builtins();
    /// let expression = evaluator.parse("1")?;
    /// let out = evaluator.evaluate(&expression, &async_jsonata_rust::JsonValue::Null);
    /// assert_eq!(out?, async_jsonata_rust::JsonValue::Number(1.0));
    /// # Ok::<(), async_jsonata_rust::Error>(())
    /// ```
    pub fn evaluate(&self, expression: &Expression, input: &JsonValue) -> Result<JsonValue, Error> {
        block_on_worker(self.evaluate_async(expression, input), self.options)
    }

    /// Asynchronously evaluates a parsed expression against input JSON.
    ///
    /// This is the genuinely async entry point: the whole expression tree is
    /// driven with `.await`, so user-supplied async callables (e.g. functions
    /// registered in the [`FunctionRegistry`]) are awaited cooperatively rather
    /// than blocked on. The sync [`Evaluator::evaluate`] polls this future on
    /// the caller and uses a `block_on` worker only if the future suspends.
    ///
    /// # Examples
    /// ```rust
    /// let evaluator = async_jsonata_rust::Evaluator::with_builtins();
    /// let expression = evaluator.parse("1")?;
    /// let out = futures::executor::block_on(
    ///     evaluator.evaluate_async(&expression, &async_jsonata_rust::JsonValue::Null),
    /// );
    /// assert_eq!(out?, async_jsonata_rust::JsonValue::Number(1.0));
    /// # Ok::<(), async_jsonata_rust::Error>(())
    /// ```
    pub async fn evaluate_async(
        &self,
        expression: &Expression,
        input: &JsonValue,
    ) -> Result<JsonValue, Error> {
        evaluator::evaluate_expression_async(
            &expression.ast,
            input,
            self.functions.as_shared_map(),
            self.options.make_budget(),
        )
        .await
        .map_err(|err| {
            err.with_context("expression", Value::String(expression.source().to_owned()))
        })
    }

    /// Evaluates parsed expression against input JSON with external variable bindings.
    ///
    /// Bindings are visible as variables (e.g. binding `"x"` is available as `$x` in expression).
    ///
    /// # Examples
    /// ```rust
    /// use std::collections::HashMap;
    /// use async_jsonata_rust::{Evaluator, JsonValue};
    ///
    /// let evaluator = Evaluator::with_builtins();
    /// let expression = evaluator.parse("$x + 1")?;
    /// let mut bindings = HashMap::new();
    /// bindings.insert("x".to_string(), JsonValue::Number(41.0));
    ///
    /// let out = evaluator.evaluate_with_bindings(&expression, &JsonValue::Null, &bindings)?;
    /// assert_eq!(out, JsonValue::Number(42.0));
    /// # Ok::<(), async_jsonata_rust::Error>(())
    /// ```
    pub fn evaluate_with_bindings(
        &self,
        expression: &Expression,
        input: &JsonValue,
        bindings: &HashMap<String, JsonValue>,
    ) -> Result<JsonValue, Error> {
        block_on_worker(
            self.evaluate_with_bindings_async(expression, input, bindings),
            self.options,
        )
    }

    /// Asynchronously evaluates a parsed expression with external variable
    /// bindings. See [`Evaluator::evaluate_async`]; this is the async variant of
    /// [`Evaluator::evaluate_with_bindings`].
    ///
    /// # Examples
    /// ```rust
    /// use std::collections::HashMap;
    /// use async_jsonata_rust::{Evaluator, JsonValue};
    ///
    /// let evaluator = Evaluator::with_builtins();
    /// let expression = evaluator.parse("$x + 1")?;
    /// let mut bindings = HashMap::new();
    /// bindings.insert("x".to_string(), JsonValue::Number(41.0));
    ///
    /// let out = futures::executor::block_on(
    ///     evaluator.evaluate_with_bindings_async(&expression, &JsonValue::Null, &bindings),
    /// )?;
    /// assert_eq!(out, JsonValue::Number(42.0));
    /// # Ok::<(), async_jsonata_rust::Error>(())
    /// ```
    pub async fn evaluate_with_bindings_async(
        &self,
        expression: &Expression,
        input: &JsonValue,
        bindings: &HashMap<String, JsonValue>,
    ) -> Result<JsonValue, Error> {
        evaluator::evaluate_expression_with_bindings_async(
            &expression.ast,
            input,
            self.functions.as_shared_map(),
            bindings,
            self.options.make_budget(),
        )
        .await
        .map_err(|err| {
            err.with_context("expression", Value::String(expression.source().to_owned()))
        })
    }

    /// Returns evaluator function registry.
    ///
    /// # Examples
    /// ```rust
    /// let evaluator = async_jsonata_rust::Evaluator::with_builtins();
    /// assert!(evaluator.function_registry().contains("abs"));
    /// ```
    pub fn function_registry(&self) -> &FunctionRegistry {
        &self.functions
    }
}
