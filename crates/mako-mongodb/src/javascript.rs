//! A lazy JavaScript context per operation. No database handles, process
//! bindings, native modules, asynchronous timers or module loader are installed.
use crate::error::{Error, Result};
use bson::{Bson, Document};
use rquickjs::{context::intrinsic, Context, Function, Persistent, Runtime};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

mod convert;
#[cfg(test)]
mod tests;

const HEAP_BYTES: usize = 100 * 1024 * 1024;
const STACK_BYTES: usize = 512 * 1024;
const TIME_LIMIT: Duration = Duration::from_secs(60);

thread_local! {
    static CURRENT: RefCell<Option<Operation>> = const {RefCell::new(None)};
}

struct Operation {
    enabled: bool,
    predicate: bool,
    globals: Option<Document>,
    machine: Option<Machine>,
}

pub(crate) struct Scope(Option<Operation>);

pub(crate) fn enabled() -> bool {
    CURRENT.with_borrow(|slot| slot.as_ref().is_none_or(|operation| operation.enabled))
}

impl Scope {
    pub(crate) fn enter(enabled: bool) -> Self {
        Self(CURRENT.replace(Some(Operation {
            enabled,
            predicate: false,
            globals: None,
            machine: None,
        })))
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.replace(self.0.take());
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Function,
    Emit,
    Accumulate,
    Merge,
    CompilePredicate,
    Predicate,
}

pub(crate) fn call(body: &str, args: &[Bson]) -> Result<Bson> {
    invoke(Mode::Function, body, args, None)
}

/// Install mapReduce's scope lazily. An empty input does not require a
/// scripting engine and no script can observe a previous command's globals.
pub(crate) fn set_globals(scope: &Document) {
    CURRENT.with_borrow_mut(|slot| {
        if let Some(operation) = slot {
            operation.globals = Some(scope.clone());
        }
    });
}

pub(crate) fn emit(body: &str, document: &Document) -> Result<Bson> {
    invoke(Mode::Emit, body, &[], Some(document))
}

pub(crate) fn fold(body: &str, args: &[Bson], merging: bool) -> Result<Bson> {
    invoke(
        if merging {
            Mode::Merge
        } else {
            Mode::Accumulate
        },
        body,
        args,
        None,
    )
}

pub(crate) fn predicate(value: &Bson) -> Result<String> {
    let code = match value {
        Bson::JavaScriptCode(text) | Bson::String(text) => text,
        Bson::JavaScriptCodeWithScope(_) => {
            return Err(Error::new(
                4649201,
                "Location4649201",
                "$where no longer supports deprecated BSON type CodeWScope",
            ))
        }
        _ => return Err(Error::bad_value("$where got bad type")),
    };
    if code.is_empty() {
        return Err(Error::bad_value("code for $where cannot be empty"));
    }
    invoke(Mode::CompilePredicate, code, &[], None)?;
    Ok(code.clone())
}

pub(crate) fn matches(code: &str, document: &Document) -> Result<bool> {
    Ok(invoke(Mode::Predicate, code, &[], Some(document))?.as_bool() == Some(true))
}

fn invoke(mode: Mode, body: &str, args: &[Bson], this: Option<&Document>) -> Result<Bson> {
    crate::session_cache::check_interrupt()?;
    CURRENT.with_borrow_mut(|slot| {
        // Standalone expression and matcher tests have no command scope.
        let mut local = Operation {
            enabled: true,
            predicate: false,
            globals: None,
            machine: None,
        };
        let operation = slot.as_mut().unwrap_or(&mut local);
        if !operation.enabled {
            return Err(if mode == Mode::CompilePredicate {
                Error::new(
                    6108304,
                    "Location6108304",
                    "no globalScriptEngine in $where parsing",
                )
            } else {
                Error::new(
                    31264,
                    "Location31264",
                    "Cannot run server-side javascript without the javascript engine enabled",
                )
            });
        }
        let predicate = matches!(mode, Mode::Predicate | Mode::CompilePredicate);
        if !predicate && operation.predicate {
            return Err(Error::new(
                4649200,
                "Location4649200",
                "A single operation cannot use both JavaScript aggregation expressions and $where.",
            ));
        }
        let machine = match &mut operation.machine {
            Some(machine) => machine,
            None => operation.machine.insert(Machine::new()?),
        };
        let result = machine.run(mode, body, args, this, operation.globals.take().as_ref());
        if predicate && result.is_ok() {
            operation.predicate = true;
        }
        if result.is_err() {
            // A failed call can leave a pending exception or a depleted heap.
            operation.machine = None;
        }
        result
    })
}

fn failure(message: impl Into<String>) -> Error {
    Error::new(139, "JSInterpreterFailure", message)
}

fn engine_error(error: rquickjs::Error) -> Error {
    failure(format!("JavaScript execution failed: {error}"))
}

struct Machine {
    // Drop the persistent reference before the runtime owned by the context.
    function: Persistent<Function<'static>>,
    context: Context,
    limits: Rc<Limits>,
}

struct Limits {
    until: Cell<Instant>,
    wait_error: Cell<Option<Error>>,
}

impl Limits {
    // A native call runs outside QuickJS's bytecode interrupt handler.
    // Keep polling the command while asleep, including on client disconnect.
    fn sleep(&self, ctx: &rquickjs::Ctx<'_>, millis: f64) -> rquickjs::Result<()> {
        if !(0.0..=f64::from(i32::MAX)).contains(&millis) || millis.fract() != 0.0 {
            return Err(rquickjs::Exception::throw_range(
                ctx,
                "sleep requires a nonnegative integer millisecond count",
            ));
        }
        let end = Instant::now() + Duration::from_millis(millis as u64);
        loop {
            let now = Instant::now();
            if now >= self.until.get() {
                return Err(rquickjs::Exception::throw_message(ctx, "script timed out"));
            }
            if let Err(error) = crate::operation::check_wait() {
                // Preserve the original error even if the script catches the exception.
                self.wait_error.set(Some(error));
                self.until.set(now);
                return Err(rquickjs::Exception::throw_message(ctx, "sleep interrupted"));
            }
            if now >= end {
                return Ok(());
            }
            let remaining = end.min(self.until.get()) - now;
            std::thread::sleep(remaining.min(Duration::from_millis(5)));
        }
    }
}

impl Machine {
    fn new() -> Result<Self> {
        let runtime = Runtime::new().map_err(engine_error)?;
        runtime.set_memory_limit(HEAP_BYTES);
        runtime.set_max_stack_size(STACK_BYTES);
        let limits = Rc::new(Limits {
            until: Cell::new(Instant::now() + TIME_LIMIT),
            wait_error: Cell::new(None),
        });
        let deadline = limits.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || {
            Instant::now() >= deadline.until.get()
                || crate::session_cache::check_interrupt().is_err()
        })));
        type Builtins = (
            intrinsic::Date,
            intrinsic::Eval,
            intrinsic::RegExpCompiler,
            intrinsic::RegExp,
            intrinsic::Json,
            intrinsic::Proxy,
            intrinsic::MapSet,
            intrinsic::TypedArrays,
            intrinsic::Promise,
        );
        let context = Context::custom::<Builtins>(&runtime).map_err(engine_error)?;
        let function = context
            .with(|ctx| {
                let wait = limits.clone();
                let sleep =
                    Function::new(ctx.clone(), move |ctx: rquickjs::Ctx<'_>, millis: f64| {
                        wait.sleep(&ctx, millis)
                    })?;
                ctx.globals().set("sleep", sleep)?;
                let call = ctx.eval::<Function, _>(include_str!("javascript/runtime.js"))?;
                Ok::<_, rquickjs::Error>(Persistent::save(&ctx, call))
            })
            .map_err(engine_error)?;
        Ok(Self {
            function,
            context,
            limits,
        })
    }

    fn run(
        &self,
        mode: Mode,
        body: &str,
        args: &[Bson],
        this: Option<&Document>,
        globals: Option<&Document>,
    ) -> Result<Bson> {
        self.limits.until.set(Instant::now() + TIME_LIMIT);
        let result = self.context.with(|ctx| {
            let function = self.function.clone().restore(&ctx).map_err(engine_error)?;
            let arguments = convert::arguments(&ctx, args)?;
            let receiver = convert::object(&ctx, this)?;
            let globals = globals
                .map(|scope| convert::object(&ctx, Some(scope)))
                .transpose()?;
            let mode = match mode {
                Mode::Function => "function",
                Mode::Emit => "emit",
                Mode::Accumulate => "accumulate",
                Mode::Merge => "merge",
                Mode::CompilePredicate => "compile",
                Mode::Predicate => "where",
            };
            let packet = function
                .call::<_, rquickjs::Array>((mode, body, arguments, receiver, globals))
                .map_err(engine_error)?;
            convert::reply(packet)
        });
        if let Some(error) = self.limits.wait_error.take() {
            return Err(error);
        }
        crate::session_cache::check_interrupt()?;
        if Instant::now() >= self.limits.until.get() {
            return Err(Error::new(
                50,
                "MaxTimeMSExpired",
                "JavaScript execution timed out",
            ));
        }
        result
    }
}
