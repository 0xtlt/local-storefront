//! The render-time state: variable scopes, registers, interrupts and error collection.

use std::any::{Any, TypeId};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use chrono_tz::Tz;

use crate::environment::Environment;
use crate::error::{Error, ErrorKind, Result};
use crate::profiler::Profiler;
use crate::template::Template;
use crate::value::{Object, Value};
use crate::variable::FilterArgs;
use crate::{ErrorMode, RenderBudget};

/// The maximum nesting of scopes and partials, as in the reference implementation.
pub const MAX_DEPTH: usize = 100;

/// What one render may spend before it stops with `Liquid error: Memory limits exceeded`
/// ([`Error::resource_limit`]): a theme whose loops never end (`(1..1000000000)` nested) would
/// otherwise hold a thread, and the page, for ever.
///
/// - `score` is Ruby Liquid's render score (`ResourceLimits#increment_render_score`): each
///   body rendered counts its nodes, and a loop over a range counts its items before it takes
///   them (lsf, which would otherwise allocate every item of `(1..1000000000)` first).
/// - `time` is the wall time of the render, checked as the score grows.
///
/// Shopify documents neither number: "You can do a maximum of 50 iterations with a for loop"
/// of a paginated array, and pagination stops at 25,000 items; its renderer stops what takes too
/// long. [`RenderLimits::default`] leaves real pages far below it (`docs/compatibility.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderLimits {
    pub score: u64,
    pub time: Option<Duration>,
}

/// The render score of [`RenderLimits::default`]: the pages of lsf's fixture themes score 11
/// to 310.
pub const RENDER_SCORE_LIMIT: u64 = 10_000_000;

/// The wall time of [`RenderLimits::default`].
pub const RENDER_TIME_LIMIT: Duration = Duration::from_secs(10);

impl Default for RenderLimits {
    fn default() -> Self {
        RenderLimits {
            score: RENDER_SCORE_LIMIT,
            time: Some(RENDER_TIME_LIMIT),
        }
    }
}

/// What a render spent of its [`RenderLimits`], shared by its sub-contexts.
pub(crate) struct Budget {
    pub(crate) config: RenderBudget,
    pub(crate) checked: bool,
    pub(crate) started: Instant,
    pub(crate) memory: AtomicUsize,
    score: AtomicU64,
    pub(crate) exceeded: AtomicBool,
    /// Whether the error was printed: once, where the render stopped.
    reported: AtomicBool,
}

impl Budget {
    fn new(limits: RenderBudget) -> Budget {
        Budget {
            checked: limits.checked(),
            memory: AtomicUsize::new(0),
            config: limits,
            started: Instant::now(),
            score: AtomicU64::new(0),
            exceeded: AtomicBool::new(false),
            reported: AtomicBool::new(false),
        }
    }
}

/// Loads the templates referenced by `render` and `include`.
pub trait PartialLoader: Send + Sync {
    fn load(&self, name: &str) -> Result<Arc<Template>>;
}

struct NoPartials;

impl PartialLoader for NoPartials {
    fn load(&self, _name: &str) -> Result<Arc<Template>> {
        Err(Error::file_system(
            "This liquid context does not allow includes.",
        ))
    }
}

struct NoGlobals;

impl Object for NoGlobals {
    fn type_name(&self) -> &str {
        "globals"
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The `self` object: the variables of the scope it was read in, so that `self[name]` and
/// `self.name` read the variable `name`.
///
/// The context it belongs to answers its lookups, which is how it sees variables assigned after
/// it was read. Handed to another context (an argument of `render`) or to a filter, it takes
/// the variables along as they are at that point; its own context cannot change them until the
/// partial or the filter is done.
pub struct SelfDrop {
    scope: u64,
    captured: Option<Captured>,
}

struct Captured {
    variables: HashMap<String, Value>,
    inherited: Arc<HashMap<String, Value>>,
    globals: Arc<dyn Object>,
}

impl Object for SelfDrop {
    fn type_name(&self) -> &str {
        "self"
    }

    fn get(&self, key: &str) -> Option<Value> {
        let captured = self.captured.as_ref()?;
        captured
            .variables
            .get(key)
            .or_else(|| captured.inherited.get(key))
            .cloned()
            .or_else(|| captured.globals.get(key))
    }

    fn render(&self) -> Cow<'_, str> {
        Cow::Borrowed("Liquid::SelfDrop")
    }

    fn identity(&self) -> Option<String> {
        Some(format!("self:{}", self.scope))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Numbers the contexts, so that a `SelfDrop` knows the one it belongs to.
static NEXT_SCOPE: AtomicU64 = AtomicU64::new(0);

fn next_scope() -> u64 {
    NEXT_SCOPE.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interrupt {
    Break,
    Continue,
}

/// State shared by a context and every isolated sub-context created from it.
pub struct Shared {
    pub env: Arc<Environment>,
    globals: Arc<dyn Object>,
    partials: Arc<dyn PartialLoader>,
    registers: HashMap<TypeId, Arc<dyn Any + Send + Sync>>,
    errors: Mutex<Vec<Error>>,
    diagnostics: Option<Mutex<Vec<Error>>>,
    fixed_now: bool,
    warnings: Mutex<Vec<String>>,
    /// The instant `'now'` resolves to. Fixing it makes renders reproducible; without it, `'now'`
    /// reads the clock each time, as Ruby's `Time.now` does.
    pub now: Option<DateTime<Utc>>,
    /// How many times the fixed `now` was read: each read is one nanosecond later.
    now_reads: AtomicU64,
    /// The time zone dates are displayed in.
    pub time_zone: Tz,
    /// Records what the render spends its time in, when it is asked to.
    profiler: Option<Arc<Profiler>>,
    /// What the render may still spend.
    pub(crate) budget: Budget,
    pub(crate) guarded: bool,
    auto_escape: bool,
    error_mode: ErrorMode,
}

pub struct ContextBuilder {
    env: Arc<Environment>,
    globals: Arc<dyn Object>,
    partials: Arc<dyn PartialLoader>,
    registers: HashMap<TypeId, Arc<dyn Any + Send + Sync>>,
    assigns: HashMap<String, Value>,
    now: Option<DateTime<Utc>>,
    time_zone: Tz,
    template_name: Option<Arc<str>>,
    profiler: Option<Arc<Profiler>>,
    limits: RenderBudget,
    collect_diagnostics: bool,
    fixed_now: bool,
    auto_escape: bool,
    error_mode: ErrorMode,
}

impl ContextBuilder {
    /// The object that resolves global variables (`shop`, `settings`, ...).
    pub fn globals(mut self, globals: Arc<dyn Object>) -> Self {
        self.globals = globals;
        self
    }

    pub fn partials(mut self, partials: Arc<dyn PartialLoader>) -> Self {
        self.partials = partials;
        self
    }

    /// Registers a value tags and filters can retrieve with [`Context::register`].
    pub fn register<T: Any + Send + Sync>(mut self, value: Arc<T>) -> Self {
        self.registers.insert(TypeId::of::<T>(), value);
        self
    }

    /// Defines a variable visible to the template being rendered.
    pub fn assign(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.assigns.insert(name.into(), value.into());
        self
    }

    /// Defines multiple top-level variables visible to the template being rendered.
    pub fn assigns<K, V>(mut self, vars: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<String>,
        V: Into<Value>,
    {
        for (name, value) in vars {
            self.assigns.insert(name.into(), value.into());
        }
        self
    }

    /// Assigns every entry of a JSON object as a top-level template variable.
    ///
    /// Non-object JSON values are ignored.
    pub fn assign_json(mut self, value: serde_json::Value) -> Self {
        if let serde_json::Value::Object(map) = value {
            for (name, val) in map {
                self.assigns.insert(name, Value::from(val));
            }
        }
        self
    }

    /// Start a reproducible sequence of timestamps one nanosecond apart.
    pub fn now(mut self, now: DateTime<Utc>) -> Self {
        self.fixed_now = false;
        self.now = Some(now);
        self
    }

    /// Freeze every read of now and today at this instant, including in partials.
    /// Wall-clock render limits continue to use a monotonic clock.
    pub fn fixed_now(mut self, now: DateTime<Utc>) -> Self {
        self.fixed_now = true;
        self.now = Some(now);
        self
    }

    pub fn time_zone(mut self, time_zone: Tz) -> Self {
        self.time_zone = time_zone;
        self
    }

    pub fn template_name(mut self, name: impl Into<Arc<str>>) -> Self {
        self.template_name = Some(name.into());
        self
    }

    /// Records what the render spends its time in.
    pub fn profiler(mut self, profiler: Arc<Profiler>) -> Self {
        self.profiler = Some(profiler);
        self
    }

    /// What the render may spend ([`RenderLimits::default`] otherwise).
    pub fn limits(mut self, limits: impl Into<RenderBudget>) -> Self {
        self.limits = limits.into();
        self
    }

    /// Escape interpolated HTML text and quoted attributes. Literal template markup
    /// and trusted host tags remain markup.
    pub fn auto_escape(mut self, enabled: bool) -> Self {
        self.auto_escape = enabled;
        self
    }

    /// Choose how runtime failures are reported. Inline by default.
    pub fn error_mode(mut self, mode: ErrorMode) -> Self {
        self.error_mode = mode;
        self
    }

    /// Collect located runtime diagnostics, including suppressed assignment
    /// failures and warnings, without changing how they render.
    pub fn collect_diagnostics(mut self, enabled: bool) -> Self {
        self.collect_diagnostics = enabled;
        self
    }

    pub fn build(self) -> Context {
        Context {
            shared: Arc::new(Shared {
                env: self.env,
                globals: self.globals,
                partials: self.partials,
                registers: self.registers,
                errors: Mutex::new(Vec::new()),
                diagnostics: self.collect_diagnostics.then(Mutex::default),
                fixed_now: self.fixed_now,
                warnings: Mutex::new(Vec::new()),
                now: self.now,
                now_reads: AtomicU64::new(0),
                time_zone: self.time_zone,
                profiler: self.profiler,
                guarded: self.limits.checked()
                    || self.collect_diagnostics
                    || self.auto_escape
                    || self.error_mode == ErrorMode::Strict,
                budget: Budget::new(self.limits),
                auto_escape: self.auto_escape,
                error_mode: self.error_mode,
            }),
            scopes: vec![HashMap::new()],
            environment: self.assigns,
            inherited: Arc::new(HashMap::new()),
            partials: None,
            interrupts: Vec::new(),
            cycles: HashMap::new(),
            for_offsets: HashMap::new(),
            for_stack: Vec::new(),
            ifchanged: None,
            template_name: self.template_name,
            current_line: 0,
            buffering: false,
            capturing: false,
            base_depth: 0,
            include_disabled: false,
            scope: next_scope(),
        }
    }
}

pub struct Context {
    shared: Arc<Shared>,
    /// Outermost scope first. `assign` writes to the outermost one, loop variables to the innermost.
    scopes: Vec<HashMap<String, Value>>,
    /// Variables passed to the render call, plus `increment`/`decrement` counters.
    environment: HashMap<String, Value>,
    /// Variables that isolated sub-contexts inherit, unlike local ones. Shopify uses this for
    /// `section` and `block`, which snippets can read without receiving them as arguments.
    inherited: Arc<HashMap<String, Value>>,
    /// Where `render` and `include` load partials from in this context and the sub-contexts
    /// created from it, instead of the loader of the render ([`Context::set_partials`]).
    partials: Option<Arc<dyn PartialLoader>>,
    interrupts: Vec<Interrupt>,
    cycles: HashMap<String, usize>,
    for_offsets: HashMap<String, usize>,
    for_stack: Vec<Value>,
    ifchanged: Option<String>,
    pub template_name: Option<Arc<str>>,
    pub(crate) current_line: u32,
    pub(crate) buffering: bool,
    pub(crate) capturing: bool,
    base_depth: usize,
    /// Set inside `render`, where `include` is not allowed.
    include_disabled: bool,
    /// Identifies this context to the `self` objects read in it.
    scope: u64,
}

impl Context {
    pub fn builder(env: Arc<Environment>) -> ContextBuilder {
        ContextBuilder {
            env,
            globals: Arc::new(NoGlobals),
            partials: Arc::new(NoPartials),
            registers: HashMap::new(),
            assigns: HashMap::new(),
            now: None,
            time_zone: Tz::UTC,
            template_name: None,
            profiler: None,
            limits: RenderBudget::default(),
            collect_diagnostics: false,
            fixed_now: false,
            auto_escape: false,
            error_mode: ErrorMode::Inline,
        }
    }

    pub fn error_mode(&self) -> ErrorMode {
        self.shared.error_mode
    }

    /// Whether dynamic HTML text is escaped on output.
    pub fn auto_escape(&self) -> bool {
        self.shared.auto_escape
    }

    pub fn shared(&self) -> &Shared {
        &self.shared
    }

    /// What records this render, when it is profiled.
    pub fn profiler(&self) -> Option<&Arc<Profiler>> {
        self.shared.profiler.as_ref()
    }

    /// A value registered with [`ContextBuilder::register`].
    pub fn register<T: Any + Send + Sync>(&self) -> Option<&T> {
        self.shared
            .registers
            .get(&TypeId::of::<T>())
            .and_then(|value| value.downcast_ref::<T>())
    }

    /// Creates the context a `render`ed partial runs in: it shares globals, registers and the
    /// error list but none of the variables.
    pub fn isolated(&self) -> Result<Context> {
        if self.base_depth + self.scopes.len() > MAX_DEPTH {
            return Err(Error::stack_level());
        }
        Ok(Context {
            shared: self.shared.clone(),
            scopes: vec![HashMap::new()],
            environment: HashMap::new(),
            inherited: self.inherited.clone(),
            partials: self.partials.clone(),
            interrupts: Vec::new(),
            cycles: HashMap::new(),
            for_offsets: HashMap::new(),
            for_stack: Vec::new(),
            ifchanged: None,
            template_name: self.template_name.clone(),
            current_line: self.current_line,
            buffering: self.buffering,
            capturing: self.capturing,
            base_depth: self.base_depth + 1,
            include_disabled: self.include_disabled,
            scope: next_scope(),
        })
    }

    // --- variables -------------------------------------------------------------------------

    /// Resolves a top-level variable: local scopes, then render assigns and counters, then
    /// globals. `self` is the scope itself unless a variable has that name.
    pub fn find_variable(&self, name: &str) -> Value {
        for scope in self.scopes.iter().rev() {
            if let Some(value) = scope.get(name) {
                return value.clone();
            }
        }
        if let Some(value) = self.environment.get(name)
            && !value.is_nil()
        {
            return value.clone();
        }
        if let Some(value) = self.inherited.get(name) {
            return value.clone();
        }
        match self.shared.globals.get(name) {
            Some(value) if !value.is_nil() => value,
            _ if name == "self" => Value::object(SelfDrop {
                scope: self.scope,
                captured: None,
            }),
            _ => Value::Nil,
        }
    }

    /// Whether `value` is the `self` of this context, whose lookups are variable lookups here.
    pub fn is_self(&self, value: &Value) -> bool {
        value
            .downcast::<SelfDrop>()
            .is_some_and(|drop| drop.scope == self.scope)
    }

    #[inline]
    pub(crate) fn try_detach(&self, value: Value) -> Result<Value> {
        if !self.is_self(&value) {
            return Ok(value);
        }
        if self.checked() {
            for scope in self.scopes.iter().chain([&self.environment]) {
                for key in scope.keys() {
                    self.charge_binding(key)?;
                }
            }
        }
        Ok(self.detach_self())
    }

    /// Prepares a value that leaves this context, for a partial or a filter: `self` takes the
    /// variables it stands for along.
    pub fn detach(&self, value: Value) -> Value {
        if !self.is_self(&value) {
            return value;
        }
        self.detach_self()
    }

    fn detach_self(&self) -> Value {
        let mut variables: HashMap<String, Value> = self
            .environment
            .iter()
            .filter(|(_, value)| !value.is_nil())
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        for scope in &self.scopes {
            variables.extend(
                scope
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone())),
            );
        }
        Value::object(SelfDrop {
            scope: self.scope,
            captured: Some(Captured {
                variables,
                inherited: self.inherited.clone(),
                globals: self.shared.globals.clone(),
            }),
        })
    }

    /// Sets a variable that this context and every sub-context created from it can read.
    pub fn set_inherited(&mut self, name: impl Into<String>, value: Value) {
        Arc::make_mut(&mut self.inherited).insert(name.into(), value);
    }

    /// Whether a local variable (not a global) with this name exists.
    pub fn has_local(&self, name: &str) -> bool {
        self.scopes.iter().any(|scope| scope.contains_key(name))
    }

    /// Sets a variable in the innermost scope (loop variables, partial arguments).
    pub fn set(&mut self, name: impl Into<String>, value: Value) {
        self.scopes
            .last_mut()
            .expect("a context always has a scope")
            .insert(name.into(), value);
    }

    /// Sets a variable in the outermost scope, which is what `assign` and `capture` do.
    pub fn assign(&mut self, name: impl Into<String>, value: Value) {
        self.scopes[0].insert(name.into(), value);
    }

    pub fn push_scope(&mut self) -> Result<()> {
        self.scopes.push(HashMap::new());
        if self.base_depth + self.scopes.len() > MAX_DEPTH {
            self.scopes.pop();
            return Err(Error::stack_level());
        }
        Ok(())
    }

    pub fn pop_scope(&mut self) {
        if self.scopes.len() > 1 {
            self.scopes.pop();
        }
    }

    /// Runs `f` inside a new scope.
    pub fn with_scope<T>(&mut self, f: impl FnOnce(&mut Context) -> Result<T>) -> Result<T> {
        self.push_scope()?;
        let result = f(self);
        self.pop_scope();
        result
    }

    /// The counter storage used by `increment` and `decrement`.
    pub fn counter(&mut self, name: &str) -> &mut Value {
        self.environment
            .entry(name.to_string())
            .or_insert(Value::Int(0))
    }

    // --- control flow ----------------------------------------------------------------------

    pub fn push_interrupt(&mut self, interrupt: Interrupt) {
        self.interrupts.push(interrupt);
    }

    pub fn pop_interrupt(&mut self) -> Option<Interrupt> {
        self.interrupts.pop()
    }

    pub fn has_interrupt(&self) -> bool {
        !self.interrupts.is_empty()
    }

    pub fn cycle_index(&mut self, key: &str) -> &mut usize {
        self.cycles.entry(key.to_string()).or_insert(0)
    }

    pub fn for_offset(&self, name: &str) -> usize {
        self.for_offsets.get(name).copied().unwrap_or(0)
    }

    pub fn set_for_offset(&mut self, name: &str, offset: usize) {
        self.for_offsets.insert(name.to_string(), offset);
    }

    pub fn for_stack(&mut self) -> &mut Vec<Value> {
        &mut self.for_stack
    }

    pub fn ifchanged(&mut self) -> &mut Option<String> {
        &mut self.ifchanged
    }

    pub fn include_disabled(&self) -> bool {
        self.include_disabled
    }

    pub fn set_include_disabled(&mut self, disabled: bool) {
        self.include_disabled = disabled;
    }

    // --- filters, partials, clock ----------------------------------------------------------

    pub fn invoke_filter(&self, name: &str, input: &Value, args: &FilterArgs) -> Result<Value> {
        match self.shared.env.filter(name) {
            Some(filter) if self.checked() => {
                self.check_time()?;
                let value = filter(input, args, self)?;
                self.check_time()?;
                if let Some(text) = value.as_str() {
                    self.check_string(text.len())?;
                }
                Ok(value)
            }
            Some(filter) => filter(input, args, self),
            None if self.error_mode() == ErrorMode::Strict => {
                Err(Error::argument(format!("unknown filter '{name}'")))
            }
            None => {
                self.warn(format!("unknown filter '{name}'"));
                Ok(input.clone())
            }
        }
    }

    pub fn load_partial(&self, name: &str) -> Result<Arc<Template>> {
        match &self.partials {
            Some(partials) => partials.load(name),
            None => self.shared.partials.load(name),
        }
    }

    /// Loads the partials of this context and of the sub-contexts created from it with
    /// `partials`: the snippets of a theme app extension, which its blocks render instead of the
    /// theme's.
    pub fn set_partials(&mut self, partials: Arc<dyn PartialLoader>) {
        self.partials = Some(partials);
    }

    /// The time `'now'` stands for. On Shopify each read is a new `Time.now`, so two reads in a
    /// render differ, down to %N. ContextBuilder::now reproduces this by advancing
    /// one nanosecond per read. ContextBuilder::fixed_now freezes all reads.
    pub fn now(&self) -> DateTime<Utc> {
        match self.shared.now {
            Some(now) if self.shared.fixed_now => now,
            Some(now) => {
                let reads = self.shared.now_reads.fetch_add(1, Ordering::Relaxed);
                now + chrono::Duration::nanoseconds(i64::try_from(reads).unwrap_or(i64::MAX))
            }
            None => crate::time::clock_now(),
        }
    }

    pub fn time_zone(&self) -> Tz {
        self.shared.time_zone
    }

    // --- the budget --------------------------------------------------------------------------

    /// Charges `cost` to the render's budget ([`RenderLimits`]): an error once it is spent,
    /// and from then on. The clock is read once every 4096 points, so that charging costs an
    /// atomic add.
    pub fn charge(&self, cost: u64) -> Result<()> {
        let budget = &self.shared.budget;
        if budget.exceeded.load(Ordering::Relaxed) {
            return Err(Error::resource_limit());
        }
        let before = budget.score.fetch_add(cost, Ordering::Relaxed);
        let after = before.saturating_add(cost);
        let over_score = after > budget.config.limits.score;
        let over_time = before >> 12 != after >> 12
            && budget
                .config
                .limits
                .time
                .is_some_and(|time| budget.started.elapsed() > time);
        if over_score || over_time {
            budget.exceeded.store(true, Ordering::Relaxed);
            return Err(Error::resource_limit());
        }
        Ok(())
    }

    /// Whether the render spent its budget: nothing renders any more.
    pub fn budget_exceeded(&self) -> bool {
        self.shared.budget.exceeded.load(Ordering::Relaxed)
    }

    /// What the render scored so far ([`RenderLimits::score`]).
    pub fn render_score(&self) -> u64 {
        self.shared.budget.score.load(Ordering::Relaxed)
    }

    /// The text of the budget's error where the render stopped: recorded and printed once,
    /// nothing after.
    pub fn budget_error(&self, line: u32) -> Option<String> {
        let first = !self.shared.budget.reported.swap(true, Ordering::Relaxed);
        first.then(|| self.handle_error(Error::resource_limit(), line))
    }

    // --- diagnostics -----------------------------------------------------------------------

    /// Records an error and returns the text Liquid prints in its place.
    pub fn handle_error(&self, error: Error, line: u32) -> String {
        let error = if error.kind == ErrorKind::Internal {
            Error::internal()
        } else {
            error
        };
        let mut error = error
            .with_template(self.template_name.clone())
            .with_line(line);
        if self.checked() && !error.kind.is_limit() {
            // Reserve the error record and its formatted inline representation.
            let bytes = size_of::<Error>()
                .saturating_add(error.message.len().saturating_mul(2))
                .saturating_add(error.template_name.as_ref().map_or(0, |name| name.len()));
            if let Err(limit) = self.charge_memory(bytes) {
                error = limit
                    .with_template(self.template_name.clone())
                    .with_line(line);
            }
        }
        if let Err(limit) = self.diagnose(&error) {
            error = limit
                .with_template(self.template_name.clone())
                .with_line(line);
        }
        let strict = self.error_mode() == ErrorMode::Strict;
        let limit = error.kind.is_limit();
        if strict || (limit && self.guarded()) {
            self.shared.budget.exceeded.store(true, Ordering::Relaxed);
        }
        let message = if strict || (limit && error.kind != ErrorKind::ResourceLimit) {
            String::new()
        } else {
            error.to_string()
        };
        if let Ok(mut errors) = self.shared.errors.lock() {
            errors.push(error);
        }
        message
    }

    /// Records a non-fatal diagnostic (unknown filter, missing translation, ...).
    pub fn warn(&self, message: impl Into<String>) {
        let message = message.into();
        if self.checked()
            && let Err(limit) =
                self.charge_memory(message.len().saturating_add(size_of::<String>()))
        {
            self.handle_error(limit, self.current_line);
            return;
        }
        if self.shared.diagnostics.is_some()
            && let Err(limit) = self.diagnose(&Error::standard(message.clone()))
        {
            self.handle_error(limit, self.current_line);
            return;
        }
        let message = match &self.template_name {
            Some(name) => format!("{name}: {message}"),
            None => message,
        };
        if let Ok(mut warnings) = self.shared.warnings.lock()
            && !warnings.contains(&message)
        {
            warnings.push(message);
        }
    }

    pub(crate) fn diagnose(&self, error: &Error) -> Result<()> {
        if let Some(diagnostics) = &self.shared.diagnostics {
            // Leave room to report the terminal limit itself even when the budget is spent.
            if !error.kind.is_limit() {
                self.charge_memory(size_of::<Error>().saturating_add(error.message.len()))?;
            }
            if let Ok(mut entries) = diagnostics.lock() {
                entries.push(
                    error
                        .clone()
                        .with_line(self.current_line)
                        .with_template(self.template_name.clone()),
                );
            }
        }
        Ok(())
    }

    /// All collected occurrences in evaluation order. Empty unless enabled on the builder.
    pub fn diagnostics(&self) -> Vec<Error> {
        self.shared
            .diagnostics
            .as_ref()
            .and_then(|d| d.lock().ok())
            .map(|d| d.clone())
            .unwrap_or_default()
    }

    pub(crate) fn failure(&self) -> Option<Error> {
        if !self.budget_exceeded() {
            return None;
        }
        // A host tag may report another error after its body stopped. In inline
        // mode, earlier non-fatal diagnostics do not count as failures.
        let errors = self.shared.errors.lock().ok()?;
        let first = match self.error_mode() {
            ErrorMode::Strict => errors.first(),
            ErrorMode::Inline => errors.iter().find(|error| error.kind.is_limit()),
        };
        Some(first.cloned().unwrap_or_else(Error::resource_limit))
    }

    /// The errors rendered so far, across this context and its sub-contexts.
    pub fn errors(&self) -> Vec<Error> {
        self.shared
            .errors
            .lock()
            .map(|errors| errors.clone())
            .unwrap_or_default()
    }

    pub fn warnings(&self) -> Vec<String> {
        self.shared
            .warnings
            .lock()
            .map(|warnings| warnings.clone())
            .unwrap_or_default()
    }
}
