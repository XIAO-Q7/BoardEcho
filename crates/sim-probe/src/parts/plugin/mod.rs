//! An instance owns its callback context. Only an active event can emit effects;
//! snapshot, restore, observation and destruction cannot drive the board.
pub mod abi;
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub mod native;
pub mod schema;
pub mod static_adapter;
#[cfg(target_arch = "wasm32")]
pub mod wasm_host;
use super::{PartValue, PinDef, PinDirection};
use crate::{
    adapters::json::{parse_json_strict, JsonValue as V},
    fabric::digital::Drive,
};
pub use schema::PartPluginMeta;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
};
pub type Registry = BTreeMap<String, Arc<PartPlugin>>;
pub type R<T> = Result<T, &'static str>;
pub const LIMIT: usize = 1 << 20;
pub enum Event<'a> {
    Reset,
    Digital(u32, u32),
    Timer(u32),
    Input(&'a [u8]),
}
pub trait PluginInstance: Send {
    fn event(&mut self, now: u64, e: Event) -> i32;
    fn output(&self, view: bool) -> R<Vec<u8>>;
    fn restore(&mut self, bytes: &[u8]) -> i32;
}
pub trait PartPluginBackend: Send + Sync {
    fn create(&self, ctx: u32, params: &[u8]) -> R<Box<dyn PluginInstance>>;
}
pub struct PartPlugin {
    pub meta: PartPluginMeta,
    pub pins: Vec<PinDef>,
    backend: Arc<dyn PartPluginBackend>,
}
impl std::fmt::Debug for PartPlugin {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.meta.fmt(f)
    }
}
impl PartialEq for PartPlugin {
    fn eq(&self, other: &Self) -> bool {
        self.meta == other.meta
    }
}
impl PartPlugin {
    pub fn new(meta: PartPluginMeta, backend: Arc<dyn PartPluginBackend>) -> Arc<Self> {
        let pins = meta
            .ports
            .iter()
            .map(|p| PinDef {
                name: p.name.clone().into(),
                direction: match p.direction {
                    1 => PinDirection::Input,
                    2 => PinDirection::Output,
                    _ => PinDirection::Bidirectional,
                },
            })
            .collect();
        Arc::new(Self {
            meta,
            pins,
            backend,
        })
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct ExternalPartConfig {
    pub plugin: Arc<PartPlugin>,
    pub params_json: String,
}
#[derive(Debug)]
enum Effect {
    Drive(u32, u32),
    Arm(u32, u64),
    Cancel(u32),
}
struct Buffer {
    ctx: u32,
    now: u64,
    plugin: Arc<PartPlugin>,
    pending: Vec<Effect>,
    tokens: std::collections::BTreeSet<u32>,
}
thread_local! {static ACTIVE:RefCell<Option<Buffer>>=const{RefCell::new(None)};}
static NEXT: AtomicU32 = AtomicU32::new(1);
fn context() -> R<u32> {
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .map_err(|_| "part context exhausted")
}
fn record(ctx: u32, e: Effect) -> i32 {
    ACTIVE.with_borrow_mut(|b| {
        let Some(b) = b else { return -1 };
        if ctx != b.ctx || b.pending.len() >= 4096 {
            return -1;
        }
        match e {
            Effect::Drive(p, v)
                if v > 2
                    || !b
                        .plugin
                        .meta
                        .ports
                        .get(p as usize)
                        .is_some_and(|p| p.kind == 1 && p.direction != 1) =>
            {
                return -1
            }
            Effect::Arm(k, d) => {
                if d < b.now || (b.tokens.len() >= 1024 && !b.tokens.contains(&k)) {
                    return -1;
                }
                b.tokens.insert(k);
            }
            Effect::Cancel(k) => {
                b.tokens.remove(&k);
            }
            _ => {}
        }
        b.pending.push(e);
        0
    })
}
pub fn drive(ctx: u32, p: u32, v: u32) -> i32 {
    record(ctx, Effect::Drive(p, v))
}
pub fn arm(ctx: u32, t: u32, d: u64) -> i32 {
    record(ctx, Effect::Arm(t, d))
}
pub fn cancel(ctx: u32, t: u32) -> i32 {
    record(ctx, Effect::Cancel(t))
}
fn ticks(ns: u64, hz: u64) -> u64 {
    (u128::from(ns) * u128::from(hz))
        .div_ceil(1_000_000_000)
        .min(u64::MAX.into()) as u64
}
fn nanos(t: u64, hz: u64) -> u64 {
    (u128::from(t) * 1_000_000_000 / u128::from(hz.max(1))).min(u64::MAX.into()) as u64
}
#[derive(Clone, Debug, PartialEq)]
struct Saved {
    bytes: Vec<u8>,
    drives: Vec<Drive>,
    timers: BTreeMap<u32, u64>,
    hz: u64,
    delta: (u64, u32),
    // (tick, nanoseconds) at the last HCLK change; deadlines stay in ns.
    epoch: (u64, u64),
    view: BTreeMap<String, PartValue>,
}
pub(super) struct External {
    cfg: ExternalPartConfig,
    saved: Saved,
    live: Option<(u32, Box<dyn PluginInstance>)>,
}
impl Clone for External {
    fn clone(&self) -> Self {
        Self {
            cfg: self.cfg.clone(),
            saved: self.saved.clone(),
            live: None,
        }
    }
}
impl PartialEq for External {
    fn eq(&self, o: &Self) -> bool {
        self.cfg == o.cfg && self.saved == o.saved
    }
}
impl std::fmt::Debug for External {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.saved.fmt(f)
    }
}
impl External {
    pub fn new(cfg: &ExternalPartConfig, start: Option<(u64, u64)>) -> R<Self> {
        let mut this = Self {
            cfg: cfg.clone(),
            saved: Saved {
                bytes: vec![],
                drives: vec![Drive::HighZ; cfg.plugin.pins.len()],
                timers: BTreeMap::new(),
                hz: 1,
                delta: (0, 0),
                epoch: (0, 0),
                view: BTreeMap::new(),
            },
            live: None,
        };
        if let Some((now, hz)) = start {
            this.call(now, hz, Event::Reset)?;
        }
        Ok(this)
    }
    pub fn drive(&self, p: u8) -> Drive {
        self.saved
            .drives
            .get(p as usize)
            .copied()
            .unwrap_or(Drive::HighZ)
    }
    fn time_ns(&self, t: u64, hz: u64) -> u64 {
        let (tick, ns) = self.saved.epoch;
        ns.saturating_add(nanos(t.saturating_sub(tick), hz))
    }
    pub fn clock_change(&mut self, now: u64, old: u64, new: u64) {
        self.saved.epoch = (now, self.time_ns(now, old));
        self.saved.hz = new;
    }
    pub fn deadline(&self) -> Option<u64> {
        self.deadline_at_hz(self.saved.hz)
    }
    pub fn deadline_at_hz(&self, hz: u64) -> Option<u64> {
        let (tick, ns) = self.saved.epoch;
        self.saved
            .timers
            .values()
            .min()
            .map(|&d| tick.saturating_add(ticks(d.saturating_sub(ns), hz)))
    }
    pub fn timer(&mut self, t: u64, hz: u64) -> R<bool> {
        let now = self.time_ns(t, hz);
        let next = self
            .saved
            .timers
            .iter()
            .filter(|(_, d)| **d <= now)
            .min_by_key(|(k, d)| (**d, **k))
            .map(|(&k, _)| k);
        if let Some(k) = next {
            self.saved.timers.remove(&k);
            self.call(t, hz, Event::Timer(k))
        } else {
            Ok(false)
        }
    }
    pub fn view(&self) -> BTreeMap<String, PartValue> {
        self.saved.view.clone()
    }
    pub fn materialize(&mut self, restore: bool) -> R<()> {
        if self.live.is_none() {
            let ctx = context()?;
            let mut inst = self
                .cfg
                .plugin
                .backend
                .create(ctx, self.cfg.params_json.as_bytes())?;
            if restore && inst.restore(&self.saved.bytes) != 0 {
                return Err("plugin restore failed");
            }
            self.live = Some((ctx, inst));
        }
        Ok(())
    }
    pub fn call(&mut self, t: u64, hz: u64, e: Event) -> R<bool> {
        let now = self.time_ns(t, hz);
        if let Event::Digital(p, _) = e {
            if !self
                .cfg
                .plugin
                .meta
                .ports
                .get(p as usize)
                .is_some_and(|p| p.direction != 2 && p.kind == 1)
            {
                return Ok(false);
            }
        }
        if self.saved.delta.0 != t {
            self.saved.delta = (t, 0);
        }
        if self.saved.delta.1 >= 4096 {
            self.saved.timers.clear();
            return Err("plugin same-time work limit exceeded");
        }
        self.saved.delta.1 += 1;
        self.materialize(!matches!(e, Event::Reset))?;
        let (ctx, inst) = self.live.as_mut().unwrap();
        ACTIVE.with_borrow_mut(|b| {
            *b = Some(Buffer {
                ctx: *ctx,
                now,
                plugin: self.cfg.plugin.clone(),
                pending: vec![],
                tokens: self.saved.timers.keys().copied().collect(),
            })
        });
        let rc = inst.event(now, e);
        let pending = ACTIVE.take().unwrap().pending;
        let observation = (|| {
            if rc != 0 {
                return Err("plugin callback failed");
            }
            let bytes = inst.output(false)?;
            let json = inst.output(true)?;
            let v =
                parse_json_strict(std::str::from_utf8(&json).map_err(|_| "invalid plugin view")?)
                    .map_err(|_| "invalid plugin JSON")?;
            let view = v
                .as_object()
                .ok_or("invalid plugin view")?
                .iter()
                .map(|(k, v)| Ok((k.clone(), PartValue::from_json(v)?)))
                .collect::<R<_>>()?;
            Ok((bytes, view))
        })();
        let (bytes, view) = match observation {
            Ok(s) => s,
            Err(e) => {
                self.live = None;
                return Err(e);
            }
        };
        self.saved.bytes = bytes;
        self.saved.view = view;
        self.saved.hz = hz;
        let mut changed = false;
        for effect in pending {
            match effect {
                Effect::Drive(p, v) => {
                    let d = [Drive::Low, Drive::High, Drive::HighZ][v as usize];
                    let slot = &mut self.saved.drives[p as usize];
                    changed |= *slot != d;
                    *slot = d
                }
                Effect::Arm(k, d) => {
                    self.saved.timers.insert(k, d);
                }
                Effect::Cancel(k) => {
                    self.saved.timers.remove(&k);
                }
            }
        }
        Ok(changed)
    }
}
