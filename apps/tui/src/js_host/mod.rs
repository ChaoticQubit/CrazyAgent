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
/// The most wall-clock time one render or act may take, waiting for the host excluded.
pub const PLUGIN_WALL_MS_MAX: u64 = 2_000;
/// The most time one render or act may wait for the host, all its calls together.
pub const HOST_WAIT_MS_MAX: u64 = 300_000;
/// The most stack one plugin's runtime may use.
const PLUGIN_STACK_BYTES_MAX: usize = 1024 * 1024;
/// The most promise jobs one pump runs before giving the run loop back.
const JOBS_PER_PUMP_MAX: usize = 4_096;
/// The largest plugin bundle the host loads.
const SOURCE_BYTES_MAX: usize = 4 * 1024 * 1024;
const HOST_CALLS_PER_CALL_MAX: usize = 256;
const CAPABILITY_BYTES_MAX: usize = 128;

/// The standard objects a plugin gets: none of the engine's typed arrays, proxies, weak
/// references or DOM exceptions. Eval stays: QuickJS needs it to compile the plugin's own
/// module.
type Intrinsics = (
    Date,
    Eval,
    RegExpCompiler,
    RegExp,
    Json,
    MapSet,
    rquickjs::context::intrinsic::Promise,
);

/// Runs before any plugin code. Adds the two globals the host gives a plugin. `Host`, frozen,
/// has a `call` that answers every capability call with the transport refusal, since this
/// host has no engine session. `Uint8Array` is what the wire's bytes are read into: a list of
/// the same name made of plain values, so the engine's own buffers stay out of reach. Evaluates to the runner, which calls a plugin entry from a promise
/// job so plugin code runs inside the pump with the time cap armed. Both keep the promise
/// functions as they were before the plugin loaded, so a plugin that replaces them changes
/// neither.
const PRELUDE: &str = r#"(() => {
  const P = Promise, resolve = P.resolve, then = P.prototype.then, freeze = Object.freeze;
  const stringify = JSON.stringify, parse = JSON.parse;
  const refused = (code) => freeze({ refused: freeze({ kind: "failed", code }) });
  const unbound = refused("sdk_transport_failed"), ended = refused("sdk_call_ended");
  const stop = function stop() {};
  const subscribe = () => stop;
  const waiting = { __proto__: null };
  let queued = [], next = 0, turn = 0, open = false;
  const hostFor = (mine) => freeze({
    call(capability, input) {
      if (!open || mine !== turn) return resolve.call(P, ended);
      return new P((done) => {
        const id = next;
        next += 1;
        waiting[id] = done;
        queued[queued.length] = [id, `${capability}`, stringify(input)];
      });
    },
    subscribe,
  });
  Object.defineProperty(globalThis, "Host", {
    value: freeze({ call: () => resolve.call(P, unbound), subscribe }),
    enumerable: false, writable: false, configurable: false,
  });
  const isWhole = Number.isSafeInteger;
  class Bytes extends Array {
    constructor(from = 0) {
      super();
      if (typeof from !== "number") {
        for (const value of from) this[this.length] = value & 255;
        return;
      }
      if (!isWhole(from) || from < 0) throw new RangeError("invalid length");
      for (let at = 0; at < from; at += 1) this[at] = 0;
    }
    static from(values) { return new Bytes(values); }
  }
  Object.defineProperty(globalThis, "Uint8Array", {
    value: Bytes, enumerable: false, writable: false, configurable: false,
  });
  const run = (entry, input) => {
    turn += 1;
    open = true;
    const host = hostFor(turn);
    const running = then.call(resolve.call(P), () => entry(host, input));
    return then.call(running,
      (value) => { open = false; return value; },
      (error) => { open = false; throw error; });
  };
  const take = () => {
    const out = stringify(queued);
    queued = [];
    return out;
  };
  const answer = (id, reply) => {
    const done = waiting[id];
    delete waiting[id];
    if (done) done(parse(reply));
  };
  return [run, take, answer];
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
/// One call a running plugin made and waits on, for the frame to carry to the host.
#[derive(Debug, Clone, PartialEq)]
pub struct HostCall {
    /// The number [`JsPlugin::answer`] takes back.
    pub id: u64,
    pub capability: String,
    /// The input, always an object.
    pub input: serde_json::Value,
}

#[derive(Debug)]
pub enum Pump {
    Idle,
    Pending,
    /// The calls made since the last pump, in order; the running entry waits on their
    /// answers.
    Calls(Vec<HostCall>),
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

/// One running call: its promise, which entry it runs and when its own time started, which
/// moves on by every stretch spent waiting for the host.
struct Running {
    promise: Persistent<Promise<'static>>,
    entry: Entry,
    started: Instant,
    calls: usize,
    open: usize,
    held: Option<Instant>,
    waited: Duration,
}

/// One UI plugin in its own QuickJS runtime and context, created once when the plugin opens
/// and reused for every render and act. The persistent handles are declared before the
/// context and runtime so they drop first.
pub struct JsPlugin {
    running: Option<Running>,
    render: Persistent<Function<'static>>,
    act: Option<Persistent<Function<'static>>>,
    runner: Persistent<Function<'static>>,
    take: Persistent<Function<'static>>,
    answer: Persistent<Function<'static>>,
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
        let Loaded {
            render,
            act,
            runner,
            take,
            answer,
        } = loaded.map_err(|_| if fired.get() { Stop::Time } else { Stop::Threw })?;
        Ok(Self {
            running: None,
            render,
            act,
            runner,
            take,
            answer,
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
        self.start_render_at(PageId::main(), Target::None, keys, arrows, None, now)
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
        keep: Option<String>,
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
            keep,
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
            calls: 0,
            open: 0,
            held: None,
            waited: Duration::ZERO,
        });
        assert!(self.running());
        Ok(())
    }

    /// Runs the plugin's pending promise jobs, at most a bounded number, with the interrupt
    /// armed at the call's deadline, then reads the call's promise. A call still pending at
    /// its deadline is stopped. Time from a pump that left a host call unanswered to the next
    /// one is not the call's own and has its own bound of [`HOST_WAIT_MS_MAX`]. Input: the
    /// time now. Output: what the pump found.
    pub fn pump(&mut self, now: Instant) -> Pump {
        let entered = Instant::now();
        let Some(running) = &mut self.running else {
            return self.stopped.map_or(Pump::Idle, Pump::Stopped);
        };
        if let Some(since) = running.held.take() {
            let gap = now.saturating_duration_since(since);
            running.started += gap;
            running.waited += gap;
            if running.waited >= Duration::from_millis(HOST_WAIT_MS_MAX) {
                return Pump::Stopped(self.stop(Stop::Time));
            }
        }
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
        let made = running.calls;
        if !failed {
            match self.queued(made) {
                Ok(calls) if calls.is_empty() => {}
                Ok(calls) => {
                    self.deadline.set(None);
                    if let Some(running) = &mut self.running {
                        running.calls += calls.len();
                        running.open += calls.len();
                        running.held = Some(now + entered.elapsed());
                    }
                    return Pump::Calls(calls);
                }
                Err(stop) => {
                    self.deadline.set(None);
                    return Pump::Stopped(self.stop(stop));
                }
            }
        }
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
            Settled::Pending => {
                if let Some(running) = &mut self.running {
                    running.held = (running.open > 0).then(|| now + entered.elapsed());
                }
                return Pump::Pending;
            }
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
    /// The calls queued since the last take. Input: how many the running entry had made.
    /// Output: the calls, or why the plugin is stopped.
    fn queued(&self, made: usize) -> Result<Vec<HostCall>, Stop> {
        const UNREADABLE: Stop = Stop::Refused("ui_plugin_message");
        let take = self.take.clone();
        let text = self.context.with(|ctx| {
            take.restore(&ctx)
                .and_then(|take| take.call::<_, String>(()))
        });
        let text = text.map_err(|_| UNREADABLE)?;
        let queued: Vec<(u64, String, String)> =
            serde_json::from_str(&text).map_err(|_| UNREADABLE)?;
        if made + queued.len() > HOST_CALLS_PER_CALL_MAX {
            return Err(Stop::Refused("ui_plugin_host_calls"));
        }
        queued
            .into_iter()
            .map(|(id, capability, input)| {
                let input: serde_json::Value =
                    serde_json::from_str(&input).map_err(|_| UNREADABLE)?;
                let named = (1..=CAPABILITY_BYTES_MAX).contains(&capability.len());
                if !named || !input.is_object() {
                    return Err(UNREADABLE);
                }
                Ok(HostCall {
                    id,
                    capability,
                    input,
                })
            })
            .collect()
    }

    /// Hands the running plugin the reply of one call it made. Inputs: the call's number and
    /// the reply. A number no call waits on changes nothing.
    pub fn answer(&mut self, id: u64, reply: &serde_json::Value) {
        let Some(running) = &mut self.running else {
            return;
        };
        running.open = running.open.saturating_sub(1);
        let answer = self.answer.clone();
        let reply = reply.to_string();
        self.deadline.set(Some(Instant::now() + self.limits.wall));
        let told = self.context.with(|ctx| {
            answer
                .restore(&ctx)
                .and_then(|answer| answer.call::<_, ()>((id, reply)))
                .map_err(|_| message(&ctx))
        });
        self.deadline.set(None);
        if let Err(reason) = told {
            let stop = self.cause(&reason);
            self.stop(stop);
        }
    }

    /// Restarts the wall clock of the running entry, for the time it waited on the owner
    /// rather than on itself. Input: the time.
    pub fn resume(&mut self, now: Instant) {
        if let Some(running) = &mut self.running {
            running.started = now;
            running.held = None;
            running.waited = Duration::ZERO;
        }
    }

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
struct Loaded {
    render: Persistent<Function<'static>>,
    act: Option<Persistent<Function<'static>>>,
    runner: Persistent<Function<'static>>,
    take: Persistent<Function<'static>>,
    answer: Persistent<Function<'static>>,
}

fn load(ctx: &Ctx<'_>, name: &str, source: &str) -> rquickjs::Result<Loaded> {
    let prelude: rquickjs::Array = ctx.eval(PRELUDE)?;
    let runner: Function = prelude.get(0)?;
    let take: Function = prelude.get(1)?;
    let answer: Function = prelude.get(2)?;
    assert!(ctx.globals().contains_key("Host")?);
    let (module, done) = Module::declare(ctx.clone(), name, source)?.eval()?;
    if done.state() != PromiseState::Resolved {
        return Err(rquickjs::Error::Exception);
    }
    let render: Function = module.get("render")?;
    let act: Option<Function> = module.get("act")?;
    assert!(ctx.globals().contains_key("Host")?);
    Ok(Loaded {
        render: Persistent::save(ctx, render),
        act: act.map(|act| Persistent::save(ctx, act)),
        runner: Persistent::save(ctx, runner),
        take: Persistent::save(ctx, take),
        answer: Persistent::save(ctx, answer),
    })
}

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
                    close: None,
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
