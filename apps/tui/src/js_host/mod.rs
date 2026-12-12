use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use ::ui::{
    Arrows, CheckedPage, CheckedReply, Client, Component, KeyHint, Modifier, Node, Page, PageId,
    RenderInput, Target,
};
use rquickjs::context::intrinsic::{Date, Eval, Json, MapSet, RegExp, RegExpCompiler};
use rquickjs::promise::PromiseState;
use rquickjs::{Context, Ctx, Function, Module, Persistent, Promise, Runtime, Value};

/// The most memory one plugin's runtime may hold.
pub const PLUGIN_MEMORY_BYTES_MAX: usize = 32 * 1024 * 1024;
/// The most wall-clock time one render or act may take, pending calls included.
pub const PLUGIN_WALL_MS_MAX: u64 = 2_000;
/// The most stack one plugin's runtime may use.
const PLUGIN_STACK_BYTES_MAX: usize = 1024 * 1024;
/// The most promise jobs one pump runs before giving the run loop back.
const JOBS_PER_PUMP_MAX: usize = 4_096;
/// The largest plugin bundle the host loads.
const SOURCE_BYTES_MAX: usize = 4 * 1024 * 1024;

/// The standard objects a plugin gets: no typed arrays, proxies, weak references or DOM
/// exceptions. Eval stays: QuickJS needs it to compile the plugin's own module.
type Intrinsics = (
    Date,
    Eval,
    RegExpCompiler,
    RegExp,
    Json,
    MapSet,
    rquickjs::context::intrinsic::Promise,
);

/// Runs before any plugin code. Adds the one global the host gives a plugin: `Host`, frozen,
/// whose `call` answers every capability call with the transport refusal, since this host
/// has no engine session. Evaluates to the runner, which calls a plugin entry from a promise
/// job so plugin code runs inside the pump with the time cap armed. Both keep the promise
/// functions as they were before the plugin loaded, so a plugin that replaces them changes
/// neither.
const PRELUDE: &str = r#"(() => {
  const P = Promise, resolve = P.resolve, then = P.prototype.then, freeze = Object.freeze;
  const refused = freeze({
    refused: freeze({ kind: "failed", code: "sdk_transport_failed" }),
  });
  const host = freeze({
    call() { return resolve.call(P, refused); },
    subscribe() { return function stop() {}; },
  });
  Object.defineProperty(globalThis, "Host", {
    value: host, enumerable: false, writable: false, configurable: false,
  });
  return (entry, input) => then.call(resolve.call(P), () => entry(host, input));
})()"#;

/// The caps one plugin runs under: its memory and the wall-clock time of one render or act.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub memory_bytes: usize,
    pub wall: Duration,
}

impl Limits {
    /// The caps every plugin runs under. Output: the limits.
    pub const fn standard() -> Self {
        Self {
            memory_bytes: PLUGIN_MEMORY_BYTES_MAX,
            wall: Duration::from_millis(PLUGIN_WALL_MS_MAX),
        }
    }
}

/// Why a plugin was stopped. A stopped plugin runs nothing more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Time,
    Memory,
    Threw,
    Refused(&'static str),
}

/// What one pump found: still running, a checked reply, a finished act, or a stop.
#[derive(Debug)]
pub enum Pump {
    Idle,
    Pending,
    Drawn(CheckedReply),
    Acted,
    Stopped(Stop),
}

/// Which entry a pending call runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Render,
    Act,
}

/// One running call: its promise, which entry it runs and when it started.
struct Running {
    promise: Persistent<Promise<'static>>,
    entry: Entry,
    started: Instant,
}

/// One UI plugin in its own QuickJS runtime and context, created once when the plugin opens
/// and reused for every render and act. The persistent handles are declared before the
/// context and runtime so they drop first.
pub struct JsPlugin {
    running: Option<Running>,
    render: Persistent<Function<'static>>,
    act: Option<Persistent<Function<'static>>>,
    runner: Persistent<Function<'static>>,
    stopped: Option<Stop>,
    limits: Limits,
    deadline: Rc<Cell<Option<Instant>>>,
    fired: Rc<Cell<bool>>,
    context: Context,
    runtime: Runtime,
}

impl JsPlugin {
    /// Opens a plugin: a runtime with the memory and stack caps and an interrupt at the
    /// deadline, a context with only the standard objects and `Host`, and the plugin's ES
    /// module evaluated once. Inputs: the module name, its bundled source and the caps.
    /// Output: the plugin, or why it could not open.
    pub fn open(name: &str, source: &str, limits: Limits) -> Result<Self, Stop> {
        assert!(!name.is_empty());
        assert!(limits.memory_bytes > 0 && !limits.wall.is_zero());
        assert!(
            limits.memory_bytes <= PLUGIN_MEMORY_BYTES_MAX,
            "a plugin memory cap above the most a plugin may hold"
        );
        assert!(
            limits.wall <= Duration::from_millis(PLUGIN_WALL_MS_MAX),
            "a plugin wall clock cap above the most a call may take"
        );
        if source.len() > SOURCE_BYTES_MAX {
            return Err(Stop::Refused("ui_plugin_too_large"));
        }
        let runtime = Runtime::new().map_err(|_| Stop::Memory)?;
        runtime.set_memory_limit(limits.memory_bytes);
        runtime.set_max_stack_size(PLUGIN_STACK_BYTES_MAX);
        let deadline = Rc::new(Cell::new(Some(Instant::now() + limits.wall)));
        let fired = Rc::new(Cell::new(false));
        runtime.set_interrupt_handler(Some(interrupt(&deadline, &fired)));
        let context = Context::custom::<Intrinsics>(&runtime).map_err(|_| Stop::Memory)?;
        let loaded = context.with(|ctx| load(&ctx, name, source));
        deadline.set(None);
        let (render, act, runner) =
            loaded.map_err(|_| if fired.get() { Stop::Time } else { Stop::Threw })?;
        Ok(Self {
            running: None,
            render,
            act,
            runner,
            stopped: None,
            limits,
            deadline,
            fired,
            context,
            runtime,
        })
    }

    /// Whether a render or act is running. Output: the answer.
    pub fn running(&self) -> bool {
        self.running.is_some()
    }

    /// Starts a render of the plugin's main page with no target. Inputs and output as
    /// [`JsPlugin::start_render_at`].
    pub fn start_render(
        &mut self,
        keys: Vec<KeyHint>,
        arrows: Arrows,
        now: Instant,
    ) -> Result<(), Stop> {
        self.start_render_at(PageId::main(), Target::None, keys, arrows, now)
    }

    /// Starts a render for the TUI, whose shortcut key is Ctrl. The input passes
    /// `ui::check_input` first; a refused input stops the plugin before it runs. Inputs: the
    /// page to draw, what it is drawn for, the screen's keys, the TUI's arrow glyphs and the
    /// time now. Output: nothing, or the stop that ended this plugin.
    pub fn start_render_at(
        &mut self,
        page: PageId,
        target: Target,
        keys: Vec<KeyHint>,
        arrows: Arrows,
        now: Instant,
    ) -> Result<(), Stop> {
        if let Some(stop) = self.stopped {
            return Err(stop);
        }
        let input = RenderInput {
            client: Client::Tui,
            keys,
            arrows,
            modifier: Modifier::Ctrl,
            page,
            target,
        };
        if let Err(refusal) = ::ui::check_input(&input) {
            return Err(self.stop(Stop::Refused(refusal.code)));
        }
        let json = serde_json::to_string(&input).expect("a render input encodes");
        self.start(Entry::Render, &json, now)
    }

    /// Starts an act after owner input. Inputs: the action id, the named inputs' values and
    /// the time now. Output: nothing, or the stop that ended this plugin, or a refusal when
    /// the plugin has no act.
    pub fn start_act(
        &mut self,
        id: &str,
        inputs: &serde_json::Map<String, serde_json::Value>,
        now: Instant,
    ) -> Result<(), Stop> {
        if self.act.is_none() {
            return Err(Stop::Refused("ui_plugin_has_no_act"));
        }
        let json = serde_json::json!({ "id": id, "inputs": inputs }).to_string();
        self.start(Entry::Act, &json, now)
    }

    /// Starts one entry with its input. Inputs: the entry, its input as JSON and the time
    /// now. Output: nothing, or the stop that ended this plugin.
    fn start(&mut self, entry: Entry, json: &str, now: Instant) -> Result<(), Stop> {
        if let Some(stop) = self.stopped {
            return Err(stop);
        }
        assert!(self.running.is_none(), "one call at a time");
        let function = match entry {
            Entry::Render => self.render.clone(),
            Entry::Act => self.act.clone().expect("start_act checked the act"),
        };
        let runner = self.runner.clone();
        self.deadline.set(Some(now + self.limits.wall));
        let started = self.context.with(|ctx| {
            let called = (|| -> rquickjs::Result<Promise<'_>> {
                let input = ctx.json_parse(json)?;
                runner.restore(&ctx)?.call((function.restore(&ctx)?, input))
            })();
            called
                .map(|promise| Persistent::save(&ctx, promise))
                .map_err(|_| message(&ctx))
        });
        self.deadline.set(None);
        let promise = started.map_err(|reason| {
            let stop = self.cause(&reason);
            self.stop(stop)
        })?;
        self.running = Some(Running {
            promise,
            entry,
            started: now,
        });
        assert!(self.running());
        Ok(())
    }

    /// Runs the plugin's pending promise jobs, at most a bounded number, with the interrupt
    /// armed at the call's deadline, then reads the call's promise. A call still pending at
    /// its deadline is stopped. Input: the time now. Output: what the pump found.
    pub fn pump(&mut self, now: Instant) -> Pump {
        let Some(running) = &self.running else {
            return Pump::Idle;
        };
        let deadline = running.started + self.limits.wall;
        self.deadline.set(Some(deadline));
        let mut failed = false;
        for _ in 0..JOBS_PER_PUMP_MAX {
            if !self.runtime.is_job_pending() {
                break;
            }
            if self.runtime.execute_pending_job().is_err() {
                failed = true;
                break;
            }
        }
        let promise = running.promise.clone();
        let entry = running.entry;
        let settled = self.context.with(|ctx| {
            if failed {
                Settled::Rejected(message(&ctx))
            } else {
                settled(&ctx, promise)
            }
        });
        self.deadline.set(None);
        let pumped = match settled {
            Settled::Pending if now >= deadline => Pump::Stopped(self.stop(Stop::Time)),
            Settled::Pending => return Pump::Pending,
            Settled::Rejected(reason) => Pump::Stopped(self.stop(self.cause(&reason))),
            Settled::Resolved(_) if entry == Entry::Act => Pump::Acted,
            Settled::Resolved(json) => match ::ui::decode_reply(json.as_bytes()) {
                Ok(reply) => Pump::Drawn(reply),
                Err(refusal) => Pump::Stopped(self.stop(Stop::Refused(refusal.code))),
            },
        };
        self.running = None;
        assert!(self.deadline.get().is_none());
        assert!(!self.running());
        pumped
    }

    /// Why a call failed: the interrupt fired, the runtime ran out of memory, or the plugin
    /// threw. Input: the rejection's message. Output: the stop.
    fn cause(&self, reason: &str) -> Stop {
        assert!(
            self.deadline.get().is_none(),
            "the deadline is disarmed before a stop"
        );
        if self.fired.get() {
            return Stop::Time;
        }
        if reason.contains("out of memory") {
            return Stop::Memory;
        }
        Stop::Threw
    }

    /// Ends this plugin for good. Input: why. Output: the same stop.
    fn stop(&mut self, stop: Stop) -> Stop {
        self.stopped = Some(stop);
        self.running = None;
        assert!(!self.running());
        stop
    }
}

/// The interrupt QuickJS polls while plugin code runs: true once the armed deadline passed,
/// noting that it fired. Inputs: the shared deadline and fired flag. Output: the handler.
fn interrupt(
    deadline: &Rc<Cell<Option<Instant>>>,
    fired: &Rc<Cell<bool>>,
) -> Box<dyn FnMut() -> bool> {
    let deadline = Rc::clone(deadline);
    let fired = Rc::clone(fired);
    Box::new(move || {
        let over = deadline.get().is_some_and(|at| Instant::now() >= at);
        if over {
            fired.set(true);
        }
        over
    })
}

/// The handles `open` keeps: the render entry, the act entry if exported, and the runner.
type Loaded = (
    Persistent<Function<'static>>,
    Option<Persistent<Function<'static>>>,
    Persistent<Function<'static>>,
);

/// Adds `Host`, evaluates the plugin's module and takes its entries. A module that imports
/// anything fails, since the host installs no module loader. Inputs: the context, the
/// module name and its source. Output: the handles, or the evaluation error.
fn load(ctx: &Ctx<'_>, name: &str, source: &str) -> rquickjs::Result<Loaded> {
    let runner: Function = ctx.eval(PRELUDE)?;
    assert!(ctx.globals().contains_key("Host")?);
    let (module, done) = Module::declare(ctx.clone(), name, source)?.eval()?;
    if done.state() != PromiseState::Resolved {
        return Err(rquickjs::Error::Exception);
    }
    let render: Function = module.get("render")?;
    let act: Option<Function> = module.get("act")?;
    assert!(ctx.globals().contains_key("Host")?);
    Ok((
        Persistent::save(ctx, render),
        act.map(|act| Persistent::save(ctx, act)),
        Persistent::save(ctx, runner),
    ))
}

/// A call's promise as read after a pump.
enum Settled {
    Pending,
    Resolved(String),
    Rejected(String),
}

/// Reads a call's promise: pending, resolved to its JSON text, or rejected with its message.
/// Inputs: the context and the promise. Output: the state.
fn settled(ctx: &Ctx<'_>, promise: Persistent<Promise<'static>>) -> Settled {
    let Ok(promise) = promise.restore(ctx) else {
        return Settled::Rejected(String::new());
    };
    match promise.state() {
        PromiseState::Pending => Settled::Pending,
        PromiseState::Resolved => match promise.result::<Value>() {
            Some(Ok(value)) => match ctx.json_stringify(value) {
                Ok(Some(text)) => text
                    .to_string()
                    .map_or(Settled::Rejected(String::new()), Settled::Resolved),
                Ok(None) => Settled::Resolved("null".to_owned()),
                Err(_) => Settled::Rejected(message(ctx)),
            },
            _ => Settled::Rejected(message(ctx)),
        },
        PromiseState::Rejected => {
            let reason = promise
                .result::<Value>()
                .and_then(Result::err)
                .map(|_| message(ctx));
            Settled::Rejected(reason.unwrap_or_default())
        }
    }
}

/// The message of the exception the context holds, if any. Input: the context. Output: the
/// message, empty when there is none.
fn message(ctx: &Ctx<'_>) -> String {
    let caught = ctx.catch();
    caught
        .as_exception()
        .and_then(rquickjs::Exception::message)
        .unwrap_or_default()
}

/// The title the host shows when a plugin's own title cannot be drawn.
pub const PLUGIN_TITLE_FALLBACK: &str = "Plugin";

/// The title the host draws for a plugin: its own when it is a text `ui::check` passes
/// (not empty, within [`::ui::TEXT_BYTES_MAX`], no control or direction character), else
/// [`PLUGIN_TITLE_FALLBACK`]. Input: the plugin's title. Output: the title to draw.
pub fn plugin_title(title: &str) -> &str {
    let drawable = !title.is_empty()
        && title.len() <= ::ui::TEXT_BYTES_MAX
        && !title.chars().any(::ui::is_refused_control)
        && !title.chars().any(::ui::is_bidi_control);
    let shown = if drawable {
        title
    } else {
        PLUGIN_TITLE_FALLBACK
    };
    assert!(!shown.is_empty());
    assert!(!shown.chars().any(::ui::is_bidi_control));
    shown
}

/// A page the host draws for a plugin that is not done: a dialog under the plugin's title
/// holding one node. Inputs: the title and the node's component. Output: the checked page.
fn host_page(title: &str, component: Component) -> CheckedPage {
    let page = Page {
        nodes: vec![
            Node {
                component: Component::Dialog {
                    title: title.to_owned(),
                },
                children: vec![1],
                width: None,
            },
            Node {
                component,
                children: Vec::new(),
                width: None,
            },
        ],
        root: 0,
    };
    ::ui::check(page).expect("the host's own pages pass ui::check")
}

/// The page shown while a plugin's first render runs. Input: the plugin's title. Output: the
/// checked page.
pub fn loading_page(title: &str) -> CheckedPage {
    host_page(
        title,
        Component::Loading {
            text: "Loading".to_owned(),
        },
    )
}

/// The load-error page shown for a stopped plugin. Inputs: the plugin's title and why it
/// stopped. Output: the checked page.
pub fn stopped_page(title: &str, stop: Stop) -> CheckedPage {
    let text = match stop {
        Stop::Time => "This plugin took too long and was stopped.",
        Stop::Memory => "This plugin used too much memory and was stopped.",
        Stop::Threw => "This plugin failed and was stopped.",
        Stop::Refused(_) => "This plugin's page could not be drawn, so it was stopped.",
    };
    host_page(
        title,
        Component::LoadError {
            text: text.to_owned(),
        },
    )
}

#[cfg(test)]
mod tests;
