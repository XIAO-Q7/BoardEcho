//! Zero-dependency GDB Remote Serial Protocol (RSP) server for Cortex-M + FreeRTOS (R-04),
//! adapted from legacy `spike/probe/src/gdb.rs`.
//!
//! Features:
//! * Target XML (`org.gnu.gdb.arm.m-profile`, `org.gnu.gdb.arm.m-system`, `org.gnu.gdb.arm.vfp`).
//! * Registers `0..=41` readable and writable (`g`/`G`/`p`/`P`), including non-running FreeRTOS
//!   task contexts via `FreeRtos`.
//! * Pure memory reads (`m`): never clears `USART_DR` `RXNE`, `SysTick_CSR` `COUNTFLAG`, or
//!   triggers diagnostics/watchpoints.
//! * Breakpoints (`Z0`/`z0` unlimited SW, `Z1`/`z1` up to 8 HW) & watchpoints (`Z2`/`Z3`/`Z4`
//!   up to 4 DWT write/read/access on both RAM and peripheral registers).
//! * Run control (`?`, `c`, `s`, `vCont;c`, `vCont;s`, `vCont;r<lo>,<hi>`, `D`, `k`), with
//!   `monitor maskisr auto|off` (default `auto` masks IRQs during single-step).
//! * `monitor` commands (`qRcmd`): `help`, `reset`, `time`, `pins`, `maskisr`, `diag`, `tasks`,
//!   `regs`, `peek`, `read`, `pin`, `uart`, `view`, `part`, `state` and `quit`.
//! * Multi-thread FreeRTOS queries: `qfThreadInfo`, `qsThreadInfo`, `qC`, `Hg`, `Hc`, `T`,
//!   `qThreadExtraInfo`.
use std::{
    io::{Read, Write},
    net::TcpListener,
};

use crate::{
    debug::rtos::{FreeRtos, SavedTaskContext, TaskInfo},
    harness::{level_to_str, parse_drive, parse_hex_bytes, InputEvent},
    parts::PartInput,
    runtime::{CancellationToken, RunBudget, Runtime, StopReason, WatchpointKind},
};

const MONITOR_HELP: &str = "\
monitor commands: help | reset | time | regs | tasks | maskisr [auto|off] | diag | peek <0xaddr|sym>
pins | read <pin> | pin <pin> <0|1|z|high|low|float> | uart <comp> <text|hex:bytes>
view [part] | part <id> [press|release|toggle|on|off|1|0] | part <id> <press|set|link> <bool>
state | quit (exit after disconnect)
";

const MAIN_TID: usize = 1;
const SYS_NAMES: [&str; 8] = [
    "msp",
    "psp",
    "primask",
    "basepri",
    "faultmask",
    "control",
    "msplim",
    "psplim",
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GdbStats {
    pub packets: u64,
    pub stops: u64,
    pub steps: u64,
    pub continues: u64,
}

pub struct GdbServer<'r> {
    pub runtime: &'r mut Runtime,
    pub state: GdbSessionState,
}

#[derive(Clone, Copy)]
enum RunMode {
    Continue { first: bool },
    Step,
    Range(u64, u64),
}

#[derive(Debug, PartialEq, Eq)]
pub enum GdbPacketOutcome {
    Reply(String),
    NoReply,
    StartedRunning,
    Detached,
    Quit,
}

/// Protocol state can be parked between calls without borrowing the machine.
pub struct GdbSessionState {
    running: Option<RunMode>,
    pub fpu: bool,
    pub rtos: Option<FreeRtos>,
    pub mask_isr_on_step: bool,
    pub max_run_instructions: u64,
    pub stats: GdbStats,
    xml: String,
    no_ack: bool,
    gen_tid: usize,
    cont_tid: usize,
    tid_tcb: Vec<u32>,
    thread_iter_idx: usize,
    thread_cache: Vec<usize>,
    last_stop: String,
    detached: bool,
    quit: bool,
}

impl std::ops::Deref for GdbServer<'_> {
    type Target = GdbSessionState;
    fn deref(&self) -> &Self::Target {
        &self.state
    }
}
impl std::ops::DerefMut for GdbServer<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.state
    }
}
impl GdbSessionState {
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }
}

impl<'r> GdbServer<'r> {
    pub fn new(runtime: &'r mut Runtime, fpu: bool) -> Self {
        let rtos = FreeRtos::detect(runtime.symbols());
        Self::with_rtos(runtime, fpu, rtos)
    }

    pub fn with_rtos(runtime: &'r mut Runtime, fpu: bool, rtos: Option<FreeRtos>) -> Self {
        Self {
            runtime,
            state: GdbSessionState {
                running: None,
                fpu,
                rtos,
                mask_isr_on_step: true,
                max_run_instructions: 5_000_000,
                stats: GdbStats::default(),
                xml: target_xml(fpu),
                no_ack: false,
                gen_tid: MAIN_TID,
                cont_tid: MAIN_TID,
                tid_tcb: Vec::new(),
                thread_iter_idx: 0,
                thread_cache: Vec::new(),
                last_stop: "S05".into(),
                detached: false,
                quit: false,
            },
        }
    }

    pub fn from_state(runtime: &'r mut Runtime, state: GdbSessionState) -> Self {
        Self { runtime, state }
    }

    pub fn handle_packet_async(&mut self, pkt: &str) -> GdbPacketOutcome {
        use GdbPacketOutcome::*;
        if pkt == "\x03" {
            return self.interrupt_async().map_or(NoReply, Reply);
        }
        let action = pkt
            .strip_prefix("vCont;")
            .map(|v| v.split([';', ':']).next().unwrap_or(""))
            .unwrap_or(pkt);
        let mode = match action {
            "c" | "s" => Some(if action == "c" {
                RunMode::Continue { first: true }
            } else {
                RunMode::Step
            }),
            a if pkt.starts_with("vCont;") => match a.as_bytes().first() {
                Some(b'C') => Some(RunMode::Continue { first: true }),
                Some(b'S') => Some(RunMode::Step),
                Some(b'r') => {
                    let range = a[1..].split_once(',').and_then(|(l, h)| {
                        Some((
                            u64::from_str_radix(l, 16).ok()?,
                            u64::from_str_radix(h, 16).ok()?,
                        ))
                    });
                    match range {
                        Some((l, h)) if l < h => Some(RunMode::Range(l & !1, h & !1)),
                        _ => return Reply("E01".into()),
                    }
                }
                _ => return Reply("E01".into()),
            },
            _ => None,
        };
        if let Some(mode) = mode {
            if self.is_running() {
                return Reply("E01".into());
            }
            self.state.stats.packets += 1;
            if matches!(mode, RunMode::Continue { .. }) {
                self.state.stats.continues += 1;
            }
            self.state.running = Some(mode);
            return StartedRunning;
        }
        let reply = self.handle_packet(pkt);
        if self.state.detached {
            self.state.running = None;
            return if self.state.quit || pkt == "k" {
                Quit
            } else {
                Detached
            };
        }
        reply.map_or(NoReply, Reply)
    }

    pub fn is_running(&self) -> bool {
        self.state.is_running()
    }

    pub fn interrupt_async(&mut self) -> Option<String> {
        self.state.running.take()?;
        Some(self.report_to_stop(StopReason::Cancelled))
    }

    /// Execute at most one runtime call. Range steps check PC at each instruction.
    pub fn poll_run_slice(&mut self, budget: RunBudget) -> Option<String> {
        let mode = self.state.running?;
        let single = match mode {
            RunMode::Continue { first } => {
                first && self.runtime.is_debug_breakpoint(self.runtime.pc())
            }
            _ => true,
        };
        let before = self.runtime.executed_instructions();
        let rep = if single {
            if !matches!(mode, RunMode::Continue { .. }) {
                self.state.stats.steps += 1;
            }
            self.runtime.step_one_bounded(
                self.state.mask_isr_on_step && !matches!(mode, RunMode::Continue { .. }),
                budget,
                &Default::default(),
            )
        } else {
            self.runtime.run(budget, &Default::default())
        };
        if matches!(
            rep.reason,
            StopReason::InstructionBudget | StopReason::LogicalBudget | StopReason::EventBudget
        ) {
            let advanced = rep.executed != before;
            match mode {
                RunMode::Continue { first } => {
                    self.state.running = Some(RunMode::Continue {
                        first: first && !advanced,
                    });
                    return None;
                }
                RunMode::Step if !advanced => return None,
                RunMode::Range(..)
                    if advanced && self.runtime.is_debug_breakpoint(self.runtime.pc()) =>
                {
                    self.state.running = None;
                    return Some(self.report_to_stop(StopReason::Breakpoint));
                }
                RunMode::Range(lo, hi)
                    if !advanced || (lo..hi).contains(&(self.runtime.pc() & !1)) =>
                {
                    return None
                }
                _ => (),
            }
        }
        self.state.running = None;
        Some(self.report_to_stop(rep.reason))
    }

    /// Listen for one GDB TCP client on `bind_addr` (e.g. `"127.0.0.1:3333"`) and serve until detach/kill.
    pub fn serve_tcp(&mut self, bind_addr: &str) -> Result<(), String> {
        self.serve_tcp_loop(bind_addr, true)
    }

    pub fn serve_tcp_loop(&mut self, bind_addr: &str, once: bool) -> Result<(), String> {
        let listener =
            TcpListener::bind(bind_addr).map_err(|e| format!("gdb bind {bind_addr}: {e}"))?;
        eprintln!(
            "[gdb] listening on {}",
            listener
                .local_addr()
                .map_err(|e| format!("gdb local address: {e}"))?
        );
        self.serve_listener(&listener, once)
    }

    pub fn serve_listener(&mut self, listener: &TcpListener, once: bool) -> Result<(), String> {
        loop {
            let (mut stream, _) = listener.accept().map_err(|e| format!("gdb accept: {e}"))?;
            stream
                .set_nodelay(true)
                .map_err(|e| format!("gdb TCP_NODELAY: {e}"))?;
            self.state.no_ack = false;
            self.state.detached = false;
            self.state.gen_tid = MAIN_TID;
            self.state.cont_tid = MAIN_TID;
            self.state.thread_iter_idx = 0;
            self.state.thread_cache.clear();
            if let Err(e) = self.serve_stream(&mut stream) {
                if once {
                    return Err(e);
                }
                eprintln!("[gdb] client disconnected: {e}");
            }
            if once || self.state.quit {
                return Ok(());
            }
        }
    }

    /// Serve RSP packets over any `Read + Write` stream (TCP socket or in-memory pipe for tests).
    pub fn serve_stream<S: Read + Write>(&mut self, stream: &mut S) -> Result<(), String> {
        self.state.detached = false;
        while !self.state.detached {
            let Some(pkt) = read_rsp_packet(stream)? else {
                break;
            };
            if !self.state.no_ack {
                stream
                    .write_all(b"+")
                    .map_err(|e| format!("gdb ack write: {e}"))?;
            }
            if let Some(reply) = self.handle_packet_bytes(&pkt) {
                write_rsp_packet(stream, &reply)?;
            }
            stream.flush().map_err(|e| format!("gdb flush: {e}"))?;
        }
        Ok(())
    }

    /// Process one raw RSP payload without UTF-8 decoding so binary `X` writes stay lossless.
    pub fn handle_packet_bytes(&mut self, pkt: &[u8]) -> Option<String> {
        if let Some(rest) = pkt.strip_prefix(b"X") {
            self.state.stats.packets += 1;
            return Some(self.cmd_write_mem_bin_bytes(rest));
        }
        self.handle_packet(&String::from_utf8_lossy(pkt))
    }

    /// Process one decoded RSP payload (without `$` / `#cc`) and return the optional reply payload.
    pub fn handle_packet(&mut self, pkt: &str) -> Option<String> {
        self.state.stats.packets += 1;
        if pkt == "\x03" {
            self.state.last_stop = self.format_stop_reply(2, None);
            return Some(self.state.last_stop.clone());
        }
        match pkt {
            "?" => return Some(self.state.last_stop.clone()),
            "QStartNoAckMode" => {
                self.state.no_ack = true;
                return Some("OK".into());
            }
            "g" => return Some(self.cmd_read_regs()),
            "c" => return Some(self.cmd_continue()),
            "s" => return Some(self.cmd_step()),
            "vCont?" => return Some("vCont;c;C;s;S;r".into()),
            "D" => {
                self.state.detached = true;
                return Some("OK".into());
            }
            "k" => {
                self.state.detached = true;
                return None;
            }
            "qC" => {
                let tid = self.current_tid();
                return Some(format!("QC{tid:x}"));
            }
            "qfThreadInfo" => {
                self.refresh_threads();
                self.state.thread_iter_idx = 0;
                return Some(self.next_thread_chunk());
            }
            "qsThreadInfo" => return Some(self.next_thread_chunk()),
            "qAttached" => return Some("1".into()),
            _ => {}
        }

        if pkt.starts_with("qSupported") {
            return Some(
                "PacketSize=4000;QStartNoAckMode+;qXfer:features:read+;qXfer:memory-map:read+;vContSupported+;swbreak+;hwbreak+"
                    .into(),
            );
        }
        if let Some(rest) = pkt.strip_prefix("qXfer:features:read:target.xml:") {
            return Some(Self::xfer_chunk(self.state.xml.as_bytes(), rest));
        }
        if let Some(rest) = pkt.strip_prefix("qXfer:memory-map:read::") {
            use std::fmt::Write as _;
            let mut xml = String::from(r#"<?xml version="1.0"?><memory-map>"#);
            for (start, length, kind) in self.runtime.debug_regions() {
                write!(
                    &mut xml,
                    r#"<memory type="{kind}" start="{start:#x}" length="{length:#x}"/>"#
                )
                .unwrap();
            }
            xml.push_str("</memory-map>");
            return Some(Self::xfer_chunk(xml.as_bytes(), rest));
        }
        if let Some(rest) = pkt.strip_prefix("qThreadExtraInfo,") {
            let tid = usize::from_str_radix(rest.trim(), 16).unwrap_or(MAIN_TID);
            return Some(hex_encode(self.thread_extra_info(tid).as_bytes()));
        }
        if let Some(rest) = pkt.strip_prefix("qRcmd,") {
            let cmd = match hex_decode(rest) {
                Ok(b) => String::from_utf8_lossy(&b).into_owned(),
                Err(_) => return Some("E01".into()),
            };
            let out = self.cmd_monitor(&cmd);
            return Some(if out.is_empty() {
                "OK".into()
            } else {
                hex_encode(out.as_bytes())
            });
        }
        if let Some(rest) = pkt.strip_prefix("Hg") {
            self.state.gen_tid = parse_tid(rest).unwrap_or(MAIN_TID);
            return Some("OK".into());
        }
        if let Some(rest) = pkt.strip_prefix("Hc") {
            self.state.cont_tid = parse_tid(rest).unwrap_or(MAIN_TID);
            return Some("OK".into());
        }
        if let Some(rest) = pkt.strip_prefix('T') {
            let tid = usize::from_str_radix(rest.trim(), 16).unwrap_or(0);
            self.refresh_threads();
            return Some(if self.state.thread_cache.contains(&tid) {
                "OK".into()
            } else {
                "E01".into()
            });
        }
        if let Some(rest) = pkt.strip_prefix('G') {
            return Some(self.cmd_write_regs(rest));
        }
        if let Some(rest) = pkt.strip_prefix('p') {
            let id = usize::from_str_radix(rest.trim(), 16).ok();
            return Some(match id {
                Some(n) => self.cmd_read_one_reg(n),
                None => "E01".into(),
            });
        }
        if let Some(rest) = pkt.strip_prefix('P') {
            return Some(self.cmd_write_one_reg(rest));
        }
        if let Some(rest) = pkt.strip_prefix('m') {
            return Some(self.cmd_read_mem(rest));
        }
        if let Some(rest) = pkt.strip_prefix('M') {
            return Some(self.cmd_write_mem_hex(rest));
        }
        if let Some(rest) = pkt.strip_prefix('X') {
            return Some(self.cmd_write_mem_bin(rest));
        }
        if let Some(rest) = pkt.strip_prefix('Z') {
            return Some(self.cmd_breakpoint(rest, true));
        }
        if let Some(rest) = pkt.strip_prefix('z') {
            return Some(self.cmd_breakpoint(rest, false));
        }
        if let Some(rest) = pkt.strip_prefix("vCont;") {
            return Some(self.cmd_vcont(rest));
        }
        Some(String::new()) // Unsupported RSP query -> empty reply per GDB spec
    }

    // ---- FreeRTOS Thread Mapping ----

    fn peek32(&mut self, addr: u64) -> Option<u32> {
        let b = self.runtime.peek_mem_any(addr, 4).ok()?;
        let a: [u8; 4] = b.try_into().ok()?;
        Some(if self.runtime.is_big_endian() {
            u32::from_be_bytes(a)
        } else {
            u32::from_le_bytes(a)
        })
    }

    fn peek_bytes(&mut self, addr: u64, len: usize) -> Vec<u8> {
        self.runtime.peek_mem_any(addr, len).unwrap_or_default()
    }

    pub fn tasks(&mut self) -> Vec<TaskInfo> {
        let Some(r) = self.state.rtos.clone() else {
            return Vec::new();
        };
        let active = {
            let mut rd = |a: u64| self.peek32(a);
            r.active(&mut rd)
        };
        if !active {
            return Vec::new();
        }
        let cur = {
            let mut rd = |a: u64| self.peek32(a);
            r.current_tcb(&mut rd)
        };
        // Collect read closures sequentially without aliasing.
        let mut tlist = {
            let ptr: *mut Self = self;
            // SAFETY: both closures only call immutable-model pure `peek_mem_any` sequentially.
            let mut rd = |a: u64| unsafe { (*ptr).peek32(a) };
            let mut rdb = |a: u64, n: usize| unsafe { (*ptr).peek_bytes(a, n) };
            r.tasks(&mut rd, &mut rdb)
        };
        if let Some(c) = cur {
            if let Some(pos) = tlist.iter().position(|t| t.tcb == c) {
                let x = tlist.remove(pos);
                tlist.insert(0, x);
            }
        }
        tlist
    }

    fn tid_of_tcb(&mut self, tcb: u32) -> usize {
        match self.state.tid_tcb.iter().position(|&x| x == tcb) {
            Some(i) => i + 2,
            None => {
                self.state.tid_tcb.push(tcb);
                self.state.tid_tcb.len() + 1
            }
        }
    }

    fn tcb_of_tid(&self, tid: usize) -> Option<u32> {
        tid.checked_sub(2)
            .and_then(|i| self.state.tid_tcb.get(i).copied())
    }

    fn current_tid(&mut self) -> usize {
        let Some(r) = self.state.rtos.clone() else {
            return MAIN_TID;
        };
        let mut rd = |a: u64| self.peek32(a);
        if !r.active(&mut rd) {
            return MAIN_TID;
        }
        match r.current_tcb(&mut rd) {
            Some(c) => self.tid_of_tcb(c),
            None => MAIN_TID,
        }
    }

    fn refresh_threads(&mut self) {
        let tasks = self.tasks();
        if tasks.is_empty() {
            self.state.thread_cache = vec![MAIN_TID];
        } else {
            self.state.thread_cache = tasks.iter().map(|t| self.tid_of_tcb(t.tcb)).collect();
        }
    }

    fn next_thread_chunk(&mut self) -> String {
        if self.state.thread_iter_idx >= self.state.thread_cache.len() {
            return "l".into();
        }
        let end = (self.state.thread_iter_idx + 16).min(self.state.thread_cache.len());
        let ids: Vec<String> = self.state.thread_cache[self.state.thread_iter_idx..end]
            .iter()
            .map(|t| format!("{t:x}"))
            .collect();
        self.state.thread_iter_idx = end;
        format!("m{}", ids.join(","))
    }

    fn thread_extra_info(&mut self, tid: usize) -> String {
        if let Some(tcb) = self.tcb_of_tid(tid) {
            if let Some(t) = self.tasks().into_iter().find(|x| x.tcb == tcb) {
                return format!("{} ({}, prio {})", t.name, t.state, t.prio);
            }
        }
        "main (Thread)".into()
    }

    fn saved_context_of(&mut self, tid: usize) -> Option<SavedTaskContext> {
        if tid == MAIN_TID || tid == 0 || tid == self.current_tid() {
            return None;
        }
        let r = self.state.rtos.clone()?;
        let tcb = self.tcb_of_tid(tid)?;
        let fpu = self.state.fpu;
        let mut rd = |a: u64| self.peek32(a);
        r.saved(tcb, fpu, &mut rd)
    }

    // ---- Register Serialization ----

    fn put32(&self, v: u32) -> [u8; 4] {
        if self.runtime.is_big_endian() {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    }

    fn put64(&self, v: u64) -> [u8; 8] {
        if self.runtime.is_big_endian() {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    }

    fn get32(&self, b: &[u8]) -> u32 {
        let a = [b[0], b[1], b[2], b[3]];
        if self.runtime.is_big_endian() {
            u32::from_be_bytes(a)
        } else {
            u32::from_le_bytes(a)
        }
    }

    fn get64(&self, b: &[u8]) -> u64 {
        let mut a = [0u8; 8];
        a.copy_from_slice(&b[..8]);
        if self.runtime.is_big_endian() {
            u64::from_be_bytes(a)
        } else {
            u64::from_le_bytes(a)
        }
    }

    fn read_all_regs_for(&mut self, tid: usize) -> ([u32; 16], u32, [u32; 8], [u64; 16], u32) {
        let regs = self.runtime.registers();
        let (fpu_s, mut fpscr) = self.runtime.fpu_registers();
        let mut r = [0u32; 16];
        r[..13].copy_from_slice(&regs.r);
        r[13] = regs.sp;
        r[14] = regs.lr;
        r[15] = regs.pc;
        let mut xpsr = regs.xpsr;
        let mut sys = [
            regs.msp,
            regs.psp,
            regs.primask,
            regs.basepri,
            regs.faultmask,
            regs.control,
            regs.msplim,
            regs.psplim,
        ];
        let mut d = [0u64; 16];
        for i in 0..16 {
            d[i] = u64::from(fpu_s[2 * i]) | (u64::from(fpu_s[2 * i + 1]) << 32);
        }
        if let Some(saved) = self.saved_context_of(tid) {
            r = saved.r;
            xpsr = saved.xpsr;
            sys[1] = saved.psp;
            sys[7] = saved.psplim;
            if let Some(s) = saved.s {
                for i in 0..16 {
                    d[i] = u64::from(s[2 * i]) | (u64::from(s[2 * i + 1]) << 32);
                }
                fpscr = saved.fpscr;
            } else {
                d = [0u64; 16];
                fpscr = 0;
            }
        }
        (r, xpsr, sys, d, fpscr)
    }

    fn cmd_read_regs(&mut self) -> String {
        let tid = self.state.gen_tid;
        let (r, xpsr, sys, d, fpscr) = self.read_all_regs_for(tid);
        let mut raw = Vec::with_capacity(if self.state.fpu { 232 } else { 100 });
        for v in r {
            raw.extend_from_slice(&self.put32(v));
        }
        raw.extend_from_slice(&self.put32(xpsr));
        for v in sys {
            raw.extend_from_slice(&self.put32(v));
        }
        if self.state.fpu {
            for v in d {
                raw.extend_from_slice(&self.put64(v));
            }
            raw.extend_from_slice(&self.put32(fpscr));
        }
        hex_encode(&raw)
    }

    fn cmd_write_regs(&mut self, hex: &str) -> String {
        let Ok(bytes) = hex_decode(hex) else {
            return "E01".into();
        };
        if bytes.len() < 100 {
            return "E01".into();
        }
        for i in 0..16 {
            let v = self.get32(&bytes[4 * i..]);
            let name = match i {
                13 => "sp".to_owned(),
                14 => "lr".to_owned(),
                15 => "pc".to_owned(),
                _ => format!("r{i}"),
            };
            if self.runtime.write_register(&name, v).is_err() {
                return "E01".into();
            }
        }
        let xpsr = self.get32(&bytes[64..]);
        let _ = self.runtime.write_register("xpsr", xpsr);
        for (i, &name) in SYS_NAMES.iter().enumerate() {
            let v = self.get32(&bytes[68 + 4 * i..]);
            let _ = self.runtime.write_register(name, v);
        }
        if self.state.fpu && bytes.len() >= 100 + 16 * 8 + 4 {
            for i in 0..16 {
                let v = self.get64(&bytes[100 + 8 * i..]);
                let _ = self.runtime.write_fpu_d(i, v);
            }
            let fpscr = self.get32(&bytes[100 + 128..]);
            let _ = self.runtime.write_register("fpscr", fpscr);
        }
        "OK".into()
    }

    fn cmd_read_one_reg(&mut self, regnum: usize) -> String {
        let tid = self.state.gen_tid;
        let (r, xpsr, sys, d, fpscr) = self.read_all_regs_for(tid);
        match regnum {
            0..=15 => hex_encode(&self.put32(r[regnum])),
            16 => hex_encode(&self.put32(xpsr)),
            17..=24 => hex_encode(&self.put32(sys[regnum - 17])),
            25..=40 if self.state.fpu => hex_encode(&self.put64(d[regnum - 25])),
            41 if self.state.fpu => hex_encode(&self.put32(fpscr)),
            _ => "E01".into(),
        }
    }

    fn cmd_write_one_reg(&mut self, rest: &str) -> String {
        let Some((id_s, val_s)) = rest.split_once('=') else {
            return "E01".into();
        };
        let Ok(id) = usize::from_str_radix(id_s.trim(), 16) else {
            return "E01".into();
        };
        let Ok(bytes) = hex_decode(val_s.trim()) else {
            return "E01".into();
        };
        let res = match id {
            0..=15 if bytes.len() == 4 => {
                let v = self.get32(&bytes);
                let name = match id {
                    13 => "sp".to_owned(),
                    14 => "lr".to_owned(),
                    15 => "pc".to_owned(),
                    _ => format!("r{id}"),
                };
                self.runtime.write_register(&name, v)
            }
            16 if bytes.len() == 4 => self.runtime.write_register("xpsr", self.get32(&bytes)),
            17..=24 if bytes.len() == 4 => self
                .runtime
                .write_register(SYS_NAMES[id - 17], self.get32(&bytes)),
            25..=40 if self.state.fpu && bytes.len() == 8 => {
                self.runtime.write_fpu_d(id - 25, self.get64(&bytes))
            }
            41 if self.state.fpu && bytes.len() == 4 => {
                self.runtime.write_register("fpscr", self.get32(&bytes))
            }
            _ => return "E01".into(),
        };
        if res.is_ok() {
            "OK".into()
        } else {
            "E01".into()
        }
    }

    // ---- Pure Memory Read & Debug Memory Write ----

    fn cmd_read_mem(&mut self, rest: &str) -> String {
        let Some((a_s, l_s)) = rest.split_once(',') else {
            return "E01".into();
        };
        let (Ok(addr), Ok(len)) = (
            u64::from_str_radix(a_s.trim(), 16),
            usize::from_str_radix(l_s.trim(), 16),
        ) else {
            return "E01".into();
        };
        match self.runtime.peek_mem_any(addr, len) {
            Ok(bytes) => hex_encode(&bytes),
            Err(_) => "E01".into(),
        }
    }

    fn cmd_write_mem_hex(&mut self, rest: &str) -> String {
        let Some((hdr, data_hex)) = rest.split_once(':') else {
            return "E01".into();
        };
        let Some((a_s, _)) = hdr.split_once(',') else {
            return "E01".into();
        };
        let (Ok(addr), Ok(bytes)) = (u64::from_str_radix(a_s.trim(), 16), hex_decode(data_hex))
        else {
            return "E01".into();
        };
        match self.runtime.write_mem_debug(addr, &bytes) {
            Ok(()) => "OK".into(),
            Err(_) => "E01".into(),
        }
    }

    fn cmd_write_mem_bin(&mut self, rest: &str) -> String {
        self.cmd_write_mem_bin_bytes(rest.as_bytes())
    }

    fn cmd_write_mem_bin_bytes(&mut self, rest: &[u8]) -> String {
        let Some(colon) = rest.iter().position(|&b| b == b':') else {
            return "E01".into();
        };
        let Ok(hdr) = std::str::from_utf8(&rest[..colon]) else {
            return "E01".into();
        };
        let Some((a_s, _)) = hdr.split_once(',') else {
            return "E01".into();
        };
        let Ok(addr) = u64::from_str_radix(a_s.trim(), 16) else {
            return "E01".into();
        };
        let bytes = unescape_rsp_binary(&rest[colon + 1..]);
        match self.runtime.write_mem_debug(addr, &bytes) {
            Ok(()) => "OK".into(),
            Err(_) => "E01".into(),
        }
    }

    // ---- Breakpoints & Watchpoints ----

    fn cmd_breakpoint(&mut self, rest: &str, add: bool) -> String {
        let parts: Vec<&str> = rest.split(',').collect();
        if parts.len() < 3 {
            return "E01".into();
        }
        let (Ok(kind), Ok(addr), Ok(len)) = (
            parts[0].parse::<u32>(),
            u64::from_str_radix(parts[1], 16),
            u64::from_str_radix(parts[2].split(';').next().unwrap_or("0"), 16),
        ) else {
            return "E01".into();
        };
        match kind {
            0 => {
                if add {
                    self.runtime.add_sw_breakpoint(addr);
                } else {
                    self.runtime.remove_sw_breakpoint(addr);
                }
                "OK".into()
            }
            1 => {
                if add {
                    if self.runtime.add_hw_breakpoint(addr).is_ok() {
                        "OK".into()
                    } else {
                        "E01".into()
                    }
                } else {
                    self.runtime.remove_hw_breakpoint(addr);
                    "OK".into()
                }
            }
            2..=4 => {
                let wk = match kind {
                    2 => WatchpointKind::Write,
                    3 => WatchpointKind::Read,
                    _ => WatchpointKind::Access,
                };
                if add {
                    if self.runtime.add_watchpoint(addr, len.max(1), wk).is_ok() {
                        "OK".into()
                    } else {
                        "E01".into()
                    }
                } else {
                    self.runtime.remove_watchpoint(addr, len.max(1), wk);
                    "OK".into()
                }
            }
            _ => String::new(),
        }
    }

    // ---- Execution Control ----

    fn format_stop_reply(&mut self, sig: u8, extra: Option<String>) -> String {
        let tid = self.current_tid();
        let mut s = format!("T{sig:02x}thread:{tid:x};");
        if let Some(ex) = extra {
            s.push_str(&ex);
        }
        s
    }

    fn report_to_stop(&mut self, reason: StopReason) -> String {
        self.state.stats.stops += 1;
        let pc = self.runtime.pc();
        let reply = match reason {
            StopReason::Breakpoint => {
                let tag = if self.runtime.is_hw_breakpoint(pc) {
                    Some("hwbreak:;".into())
                } else if self.runtime.is_sw_breakpoint(pc) {
                    Some("swbreak:;".into())
                } else {
                    None
                };
                self.format_stop_reply(5, tag)
            }
            StopReason::Watchpoint { address, kind } => {
                let tag = match kind {
                    WatchpointKind::Write => format!("watch:{address:x};"),
                    WatchpointKind::Read => format!("rwatch:{address:x};"),
                    WatchpointKind::Access => format!("awatch:{address:x};"),
                };
                self.format_stop_reply(5, Some(tag))
            }
            StopReason::DiagnosticPause(_)
            | StopReason::DiagnosticStop(_)
            | StopReason::InstructionBudget
            | StopReason::LogicalBudget
            | StopReason::EventBudget
            | StopReason::Idle => self.format_stop_reply(5, None),
            StopReason::Cancelled => self.format_stop_reply(2, None),
            StopReason::NoProgress | StopReason::ExecutionError(_) => {
                self.format_stop_reply(11, None)
            }
        };
        self.state.last_stop = reply.clone();
        reply
    }

    fn cmd_continue(&mut self) -> String {
        self.state.stats.continues += 1;
        let cancel = CancellationToken::default();
        let budget = RunBudget {
            instructions: self.state.max_run_instructions,
            positions: self.state.max_run_instructions.saturating_mul(10),
            events: 4_000_000,
        };
        let rep = self.runtime.continue_from_debug(budget, &cancel);
        self.report_to_stop(rep.reason)
    }

    fn cmd_step(&mut self) -> String {
        self.state.stats.steps += 1;
        let cancel = CancellationToken::default();
        let rep = self.runtime.step_one(self.state.mask_isr_on_step, &cancel);
        self.report_to_stop(rep.reason)
    }

    fn cmd_range_step(&mut self, lo: u64, hi: u64) -> String {
        let cancel = CancellationToken::default();
        for _ in 0..65_536 {
            self.state.stats.steps += 1;
            let rep = self.runtime.step_one(self.state.mask_isr_on_step, &cancel);
            if !matches!(
                rep.reason,
                StopReason::InstructionBudget | StopReason::LogicalBudget
            ) {
                return self.report_to_stop(rep.reason);
            }
            let pc = self.runtime.pc() & !1;
            if pc < lo || pc >= hi {
                return self.report_to_stop(StopReason::InstructionBudget);
            }
        }
        self.report_to_stop(StopReason::InstructionBudget)
    }

    fn cmd_vcont(&mut self, rest: &str) -> String {
        let action = rest.split(';').next().unwrap_or("");
        let action = action.split(':').next().unwrap_or(action);
        if action.starts_with('c') || action.starts_with('C') {
            self.cmd_continue()
        } else if action.starts_with('s') || action.starts_with('S') {
            self.cmd_step()
        } else if let Some(range) = action.strip_prefix('r') {
            if let Some((a, b)) = range.split_once(',') {
                if let (Ok(lo), Ok(hi)) = (
                    u64::from_str_radix(a.trim(), 16),
                    u64::from_str_radix(b.trim(), 16),
                ) {
                    return self.cmd_range_step(lo & !1, hi & !1);
                }
            }
            "E01".into()
        } else {
            "E01".into()
        }
    }

    // ---- Target XML & Monitor Commands ----

    fn xfer_chunk(bytes: &[u8], rest: &str) -> String {
        let Some((off_s, len_s)) = rest.split_once(',') else {
            return "E01".into();
        };
        let (Ok(off), Ok(len)) = (
            usize::from_str_radix(off_s.trim(), 16),
            usize::from_str_radix(len_s.trim(), 16),
        ) else {
            return "E01".into();
        };

        if off >= bytes.len() {
            return "l".into();
        }
        let end = off.saturating_add(len).min(bytes.len());
        let prefix = if end >= bytes.len() { 'l' } else { 'm' };
        let chunk = std::str::from_utf8(&bytes[off..end]).unwrap_or("");
        format!("{prefix}{chunk}")
    }

    fn cmd_monitor(&mut self, cmd: &str) -> String {
        let parts: Vec<&str> = cmd.split_whitespace().collect();
        let Some(&verb) = parts.first() else {
            return String::new();
        };
        match verb {
            "help" => MONITOR_HELP.into(),
            "reset" => match self.runtime.system_reset() {
                Ok(()) => "target reset\n".into(),
                Err(e) => format!("reset error: {e}\n"),
            },
            "time" => format!(
                "icount={} position={} simulated_seconds={:.6}\n",
                self.runtime.executed_instructions(),
                self.runtime.position(),
                self.runtime.peripherals().simulated_seconds()
            ),
            "regs" => {
                let r = self.runtime.registers();
                format!(
                    "pc=0x{:08x} sp=0x{:08x} lr=0x{:08x} xpsr=0x{:08x} msp=0x{:08x} psp=0x{:08x}\n",
                    r.pc, r.sp, r.lr, r.xpsr, r.msp, r.psp
                )
            }
            "tasks" => {
                let tasks = self.tasks();
                if tasks.is_empty() {
                    "no active FreeRTOS tasks\n".into()
                } else {
                    let mut out = String::new();
                    for t in tasks {
                        out.push_str(&format!(
                            "tcb=0x{:08x} name={} state={} prio={}\n",
                            t.tcb, t.name, t.state, t.prio
                        ));
                    }
                    out
                }
            }
            "maskisr" => match parts.get(1).copied() {
                Some("auto") | Some("on") => {
                    self.state.mask_isr_on_step = true;
                    "maskisr: auto\n".into()
                }
                Some("off") => {
                    self.state.mask_isr_on_step = false;
                    "maskisr: off\n".into()
                }
                _ => format!(
                    "maskisr: {}\n",
                    if self.state.mask_isr_on_step {
                        "auto"
                    } else {
                        "off"
                    }
                ),
            },
            "diag" => {
                let m = self.runtime.peripherals();
                format!(
                    "validation_limited={} warnings={} counts={:?} events={:?}\nfp_diag counts={:?} events={:?}\n",
                    m.validation_limited(), m.soft_warnings().len(), m.soft_warning_counts(), m.soft_warnings(),
                    crate::core::fpu::FP_ERR_NAMES.into_iter().zip(self.runtime.fp_diag().counts).collect::<Vec<_>>(),
                    self.runtime.fp_diag().first
                )
            }
            "state" => {
                let r = self.runtime.registers();
                let m = self.runtime.peripherals();
                let (sw, hw, watch) = self.runtime.breakpoint_counts();
                format!(
                    "pc=0x{:08x} sp=0x{:08x} icount={} simulated_seconds={:.6} parts={} \
                     sw_breakpoints={sw} hw_breakpoints={hw} watchpoints={watch} diag_events={} fp_diag_events={}\n",
                    r.pc, r.sp, self.runtime.executed_instructions(), m.simulated_seconds(),
                    m.part_names().len(), m.soft_warning_counts().values().sum::<u64>(),
                    self.runtime.fp_diag().counts.iter().sum::<u64>()
                )
            }
            "quit" => {
                self.state.quit = true;
                "server will exit when this client disconnects\n".into()
            }
            "pins" | "read" | "pin" | "uart" | "view" | "part" => self
                .board_monitor(&parts, cmd)
                .unwrap_or_else(|e| format!("{e}\n")),
            "peek" => {
                let Some(expr) = parts.get(1) else {
                    return "usage: monitor peek <0xaddr|sym>\n".into();
                };
                match self.runtime.symbols().resolve(expr) {
                    Ok(a) => match self.peek32(a) {
                        Some(v) => format!("0x{a:08x}: 0x{v:08x}\n"),
                        None => format!("0x{a:08x}: unreadable\n"),
                    },
                    Err(e) => format!("{e}\n"),
                }
            }
            other => format!("unknown monitor command: {other}\n"),
        }
    }

    fn board_monitor(&mut self, words: &[&str], cmd: &str) -> Result<String, String> {
        match *words {
            ["pins"] => {
                let m = self.runtime.peripherals();
                let mut out = format!("parts: {:?}\n", m.part_names());
                for (name, level) in m.wired_pin_levels() {
                    out.push_str(&format!("{name}: {}\n", level_to_str(level)));
                }
                Ok(out)
            }
            ["read", pin] => self.read_pin(pin),
            ["pin", pin, drive] => {
                self.apply_input(InputEvent::Pin {
                    pin: pin.into(),
                    drive: parse_drive(drive)?,
                })?;
                self.read_pin(pin)
            }
            ["uart", component, ..] => {
                // Consume exactly one separator after the component; the rest belongs to the UART.
                let (_, args) = cmd.trim_start().split_once(char::is_whitespace).unwrap();
                let (_, payload) = args
                    .trim_start()
                    .split_once(char::is_whitespace)
                    .ok_or("usage: uart <comp> <text|hex:bytes>")?;
                let bytes = uart_payload(payload)?;
                self.runtime
                    .peripherals_mut()
                    .queue_uart_bytes(component, &bytes)?;
                self.settle_inputs()?;
                Ok(format!("queued {} bytes for {component}\n", bytes.len()))
            }
            ["view"] => {
                let names = self.runtime.peripherals().part_names();
                if names.is_empty() {
                    return Ok("no attached parts\n".into());
                }
                names.iter().map(|name| self.part_view(name)).collect()
            }
            ["view" | "part", id] => self.part_view(id),
            ["part", id, ref args @ ..] => {
                self.apply_input(InputEvent::PartInput {
                    part: id.into(),
                    input: part_input(args)?,
                })?;
                self.part_view(id)
            }
            _ => Err(format!(
                "invalid arguments for {}; see monitor help",
                words[0]
            )),
        }
    }

    fn part_view(&self, name: &str) -> Result<String, String> {
        let m = self.runtime.peripherals();
        let view = m
            .part_id(name)
            .and_then(|id| m.part_view(id))
            .map_err(|e| format!("part {name}: {e:?}"))?;
        let fields: Vec<_> = view
            .iter()
            .map(|(k, v)| {
                format!(
                    "{k}={}",
                    crate::harness::part_value_to_json(v).to_json_string()
                )
            })
            .collect();
        Ok(format!("{name}: {}\n", fields.join(" ")))
    }

    fn read_pin(&self, pin: &str) -> Result<String, String> {
        let level = self
            .runtime
            .peripherals()
            .wired_pin_level(pin)
            .map_err(|e| format!("read {pin}: {e:?}"))?;
        Ok(format!("{pin}: {}\n", level_to_str(level)))
    }

    fn apply_input(&mut self, event: InputEvent) -> Result<(), String> {
        event.apply(self.runtime.position(), self.runtime)?;
        self.settle_inputs()
    }

    fn settle_inputs(&mut self) -> Result<(), String> {
        let now = self.runtime.position();
        self.runtime
            .peripherals_mut()
            .advance_to(now, 1_000_000)
            .map(|_| ())
            .map_err(|e| format!("apply input: {e:?}"))
    }
}

fn part_input(args: &[&str]) -> Result<PartInput, String> {
    let boolean = |v: &str| match v {
        "true" | "1" | "on" => Ok(true),
        "false" | "0" | "off" => Ok(false),
        _ => Err(format!("invalid boolean: {v}")),
    };
    match args {
        ["press"] => Ok(PartInput::Press(true)),
        ["release"] => Ok(PartInput::Press(false)),
        ["press", v] => Ok(PartInput::Press(boolean(v)?)),
        ["link", v] => Ok(PartInput::Link(boolean(v)?)),
        ["set" | "set_switch", v] => Ok(PartInput::SetSwitch(boolean(v)?)),
        ["on" | "off" | "1" | "0"] => Ok(PartInput::SetSwitch(boolean(args[0])?)),
        ["toggle" | "toggle_switch"] => Ok(PartInput::ToggleSwitch),
        _ => Err("usage: part <id> [press|release|toggle|on|off|<press|set|link> <value>]".into()),
    }
}

fn uart_payload(payload: &str) -> Result<Vec<u8>, String> {
    if let Some(hex) = payload.strip_prefix("hex:") {
        return parse_hex_bytes(hex);
    }
    let mut src = payload.bytes();
    let mut bytes = Vec::new();
    while let Some(byte) = src.next() {
        bytes.push(if byte != b'\\' {
            byte
        } else {
            match src.next() {
                Some(b'n') => b'\n',
                Some(b'r') => b'\r',
                Some(b't') => b'\t',
                Some(b'\\') => b'\\',
                Some(b'x') => {
                    let mut digit = || {
                        src.next()
                            .and_then(|c| char::from(c).to_digit(16))
                            .ok_or("expected two hex digits after \\x")
                    };
                    (digit()? * 16 + digit()?) as u8
                }
                _ => return Err("invalid UART escape".into()),
            }
        });
    }
    Ok(bytes)
}

pub fn target_xml(fpu: bool) -> String {
    let mut x = String::from(
        "<?xml version=\"1.0\"?>\n<!DOCTYPE target SYSTEM \"gdb-target.dtd\">\n<target version=\"1.0\">\n<architecture>arm</architecture>\n<feature name=\"org.gnu.gdb.arm.m-profile\">\n",
    );
    for i in 0..13 {
        x.push_str(&format!(
            "  <reg name=\"r{i}\" bitsize=\"32\" regnum=\"{i}\" type=\"uint32\" group=\"general\"/>\n"
        ));
    }
    x.push_str(
        "  <reg name=\"sp\" bitsize=\"32\" regnum=\"13\" type=\"data_ptr\" group=\"general\"/>\n",
    );
    x.push_str(
        "  <reg name=\"lr\" bitsize=\"32\" regnum=\"14\" type=\"uint32\" group=\"general\"/>\n",
    );
    x.push_str(
        "  <reg name=\"pc\" bitsize=\"32\" regnum=\"15\" type=\"code_ptr\" group=\"general\"/>\n",
    );
    x.push_str("  <reg name=\"xpsr\" bitsize=\"32\" regnum=\"16\" type=\"uint32\" group=\"general\"/>\n</feature>\n");
    x.push_str("<feature name=\"org.gnu.gdb.arm.m-system\">\n");
    for (i, n) in SYS_NAMES.iter().enumerate() {
        let ty = if !(2..6).contains(&i) {
            "data_ptr"
        } else {
            "uint32"
        };
        x.push_str(&format!(
            "  <reg name=\"{n}\" bitsize=\"32\" regnum=\"{}\" type=\"{ty}\" group=\"system\"/>\n",
            17 + i
        ));
    }
    x.push_str("</feature>\n");
    if fpu {
        x.push_str("<feature name=\"org.gnu.gdb.arm.vfp\">\n");
        for i in 0..16 {
            x.push_str(&format!(
                "  <reg name=\"d{i}\" bitsize=\"64\" regnum=\"{}\" type=\"ieee_double\" group=\"float\"/>\n",
                25 + i
            ));
        }
        x.push_str("  <reg name=\"fpscr\" bitsize=\"32\" regnum=\"41\" type=\"int\" group=\"float\"/>\n</feature>\n");
    }
    x.push_str("</target>\n");
    x
}

fn parse_tid(s: &str) -> Option<usize> {
    let s = s.trim();
    if s == "-1" || s == "0" {
        return Some(MAIN_TID);
    }
    usize::from_str_radix(s, 16).ok()
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn hex_decode(s: &str) -> Result<Vec<u8>, String> {
    if !s.len().is_multiple_of(2) {
        return Err("odd hex length".into());
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        let b = u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| format!("hex: {e}"))?;
        out.push(b);
    }
    Ok(out)
}

fn unescape_rsp_binary(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'}' && i + 1 < raw.len() {
            out.push(raw[i + 1] ^ 0x20);
            i += 2;
        } else {
            out.push(raw[i]);
            i += 1;
        }
    }
    out
}

pub fn format_rsp_packet(payload: &str) -> String {
    let cksum: u8 = payload.bytes().fold(0u8, u8::wrapping_add);
    format!("${payload}#{cksum:02x}")
}

fn write_rsp_packet<W: Write>(w: &mut W, payload: &str) -> Result<(), String> {
    let pkt = format_rsp_packet(payload);
    w.write_all(pkt.as_bytes())
        .map_err(|e| format!("gdb write: {e}"))
}

fn read_rsp_packet<R: Read>(r: &mut R) -> Result<Option<Vec<u8>>, String> {
    let mut b = [0u8; 1];
    loop {
        match r.read(&mut b) {
            Ok(0) => return Ok(None),
            Ok(_) => match b[0] {
                b'+' | b'-' => continue,
                0x03 => return Ok(Some(vec![0x03])),
                b'$' => break,
                _ => continue,
            },
            Err(e) => return Err(format!("gdb read: {e}")),
        }
    }
    let mut body = Vec::new();
    loop {
        match r.read(&mut b) {
            Ok(0) => return Ok(None),
            Ok(_) if b[0] == b'#' => break,
            Ok(_) => body.push(b[0]),
            Err(e) => return Err(format!("gdb read body: {e}")),
        }
    }
    let mut ck = [0u8; 2];
    if let Err(e) = r.read_exact(&mut ck) {
        if e.kind() == std::io::ErrorKind::UnexpectedEof {
            return Ok(None);
        }
        return Err(format!("gdb read cksum: {e}"));
    }
    Ok(Some(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        board::{BoardConfig, NetConfig, PartConfig},
        core::tests::{image, processors},
        fabric::digital::Pull,
        harness::TargetPreset,
        parts::PartModel,
    };
    use std::{
        net::{SocketAddr, TcpStream},
        sync::mpsc,
        time::Duration,
    };

    fn runtime() -> Runtime {
        let board = BoardConfig {
            parts: vec![PartConfig {
                name: "key".into(),
                model: PartModel::Button {
                    active_high: true,
                    bounce_ns: 0,
                },
            }],
            nets: vec![NetConfig {
                pins: vec!["mcu.PA0".into(), "key.OUT".into()],
                pull: Pull::Down,
            }],
        };
        TargetPreset::CortexM4Io
            .build_runtime(&processors(), &image(&[0xbf00, 0xe7fe]), Some(board), false)
            .unwrap()
    }

    fn monitor(s: &mut GdbServer, cmd: &str) -> String {
        let reply = s
            .handle_packet(&format!("qRcmd,{}", hex_encode(cmd.as_bytes())))
            .unwrap();
        String::from_utf8(hex_decode(&reply).unwrap()).unwrap()
    }

    #[test]
    fn board_monitor_commands() {
        let mut rt = runtime();
        let mut s = GdbServer::new(&mut rt, false);
        assert!(monitor(&mut s, "pins").contains("key.OUT"));
        for (drive, expected) in [("high", "high"), ("0", "low"), ("float", "floating")] {
            monitor(&mut s, &format!("pin mcu.PA1 {drive}"));
            assert_eq!(
                monitor(&mut s, "read gpioa.1"),
                format!("gpioa.1: {expected}\n")
            );
        }
        assert!(monitor(&mut s, "view").contains("key:"));
        assert_eq!(monitor(&mut s, "view key"), monitor(&mut s, "part key"));
        assert!(monitor(&mut s, "part key press").contains("pressed=true"));
        assert!(monitor(&mut s, "read mcu.PA0").contains("high"));
        assert_eq!(monitor(&mut s, "read key.OUT"), "key.OUT: high\n");
        assert!(monitor(&mut s, "part key press 0").contains("pressed=false"));
        monitor(&mut s, "part key press");
        assert!(monitor(&mut s, "part key release").contains("pressed=false"));
        assert!(monitor(&mut s, r"uart usart2  A  B\n\r\t\x00\\ ").contains("11 bytes"));
        assert!(monitor(&mut s, "uart usart2 hex:80ff").contains("2 bytes"));
        assert!(monitor(&mut s, r"uart usart2 bad\xZ0").contains("hex digits"));
        s.runtime.peripherals_mut().advance_to(3000, 10000).unwrap();
        let bytes: Vec<_> = s
            .runtime
            .peripherals_mut()
            .take_trace()
            .into_iter()
            .filter_map(|ev| match ev.kind {
                crate::EventKind::SerialByte {
                    byte,
                    incoming: true,
                    ..
                } => Some(byte),
                _ => None,
            })
            .collect();
        assert_eq!(bytes, b" A  B\n\r\t\0\\ \x80\xff");
        s.handle_packet("Z0,08000200,2");
        s.handle_packet("Z2,20000100,4");
        let state = monitor(&mut s, "state");
        for field in [
            "pc=0x08000100",
            "sp=",
            "icount=0",
            "simulated_seconds=",
            "parts=1",
            "sw_breakpoints=1",
            "watchpoints=1",
            "diag_events=",
            "fp_diag_events=",
        ] {
            assert!(state.contains(field), "{state}");
        }
        let diag = monitor(&mut s, "diag");
        for field in ["warnings=", "counts=", "events=", "fp_diag", "inexact"] {
            assert!(diag.contains(field), "{diag}");
        }
        let help = monitor(&mut s, "help");
        for cmd in [
            "help", "peek", "reset", "regs", "tasks", "time", "maskisr", "pins", "read", "pin",
            "uart", "view", "part", "state", "diag", "quit",
        ] {
            assert!(help.contains(cmd));
        }
        assert!(monitor(&mut s, "quit").contains("disconnect"));
        assert!(s.quit && !s.detached);
    }

    #[test]
    fn monitor_reports_recorded_diagnostic_events() {
        use crate::diagnostics::DiagnosticAction::Log;
        // VCVT.S32.F32 s2,s0 with s0 = infinity; LDR r1,[r0] from address zero.
        let mut rt = TargetPreset::CortexM4Minimal
            .build_runtime(
                &processors(),
                &image(&[0xeebd, 0x1ac0, 0x6801, 0xe7fe]),
                None,
                false,
            )
            .unwrap();
        rt.write_mem_debug(0xe000ed88, &0x00f00000u32.to_le_bytes())
            .unwrap();
        rt.write_register("s0", f32::INFINITY.to_bits()).unwrap();
        rt.set_diagnostic_action("null_access", Log).unwrap();
        rt.set_fp_action("convert_range", Log).unwrap();
        let mut s = GdbServer::new(&mut rt, true);
        s.handle_packet("s");
        s.handle_packet("s");
        let diag = monitor(&mut s, "diag");
        for field in ["null_access", "NullAccess", "convert_range", "ConvertRange"] {
            assert!(diag.contains(field), "{diag}");
        }
        let state = monitor(&mut s, "state");
        assert!(state.contains("diag_events=1 fp_diag_events=1"), "{state}");
    }

    const TIMEOUT: Duration = Duration::from_secs(10);
    fn listener(once: bool) -> (SocketAddr, mpsc::Receiver<Result<(), String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut rt = runtime();
            let result = GdbServer::new(&mut rt, false).serve_listener(&listener, once);
            tx.send(result).unwrap();
        });
        (addr, rx)
    }

    fn connect(addr: SocketAddr) -> TcpStream {
        let stream = TcpStream::connect_timeout(&addr, TIMEOUT).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        stream
    }

    fn exchange(stream: &mut TcpStream, packet: &str, ack: bool) -> String {
        write_rsp_packet(stream, packet).unwrap();
        if ack {
            let mut b = [0];
            stream.read_exact(&mut b).unwrap();
            assert_eq!(b, *b"+");
        }
        String::from_utf8_lossy(&read_rsp_packet(stream).unwrap().unwrap()).into_owned()
    }

    #[test]
    fn rsp_x_binary_write_preserves_non_utf8_bytes() {
        let (addr, done) = listener(true);
        let mut s = connect(addr);
        assert_eq!(exchange(&mut s, "QStartNoAckMode", true), "OK");
        // Write raw bytes [0x80, 0xff, 0x24 ('$'), 0x7d ('}')] using RSP escape (0x7d, b^0x20)
        let mut payload = b"X20000048,4:".to_vec();
        payload.extend_from_slice(&[0x80, 0xff, 0x7d, b'$' ^ 0x20, 0x7d, b'}' ^ 0x20]);
        let ck: u8 = payload.iter().fold(0u8, |a, &b| a.wrapping_add(b));
        s.write_all(b"$").unwrap();
        s.write_all(&payload).unwrap();
        write!(s, "#{ck:02x}").unwrap();
        s.flush().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&read_rsp_packet(&mut s).unwrap().unwrap()),
            "OK"
        );
        assert_eq!(exchange(&mut s, "m20000048,4", false), "80ff247d");
        assert_eq!(exchange(&mut s, "D", false), "OK");
        done.recv_timeout(TIMEOUT).unwrap().unwrap();
    }

    #[test]
    fn listener_preserves_target_across_clients() {
        let (addr, done) = listener(false);
        let mut first = connect(addr);
        assert_eq!(exchange(&mut first, "QStartNoAckMode", true), "OK");
        assert_eq!(exchange(&mut first, "M20000040,2:a5c3", false), "OK");
        let old_pc = exchange(&mut first, "pf", false);
        exchange(&mut first, "s", false);
        let pc = exchange(&mut first, "pf", false);
        assert_ne!(pc, old_pc);
        exchange(&mut first, "Hgff", false);
        assert_eq!(exchange(&mut first, "D", false), "OK");
        drop(first);
        let mut second = connect(addr);
        assert_eq!(exchange(&mut second, "pf", true), pc);
        assert_eq!(exchange(&mut second, "m20000040,2", true), "a5c3");
        let reply = exchange(&mut second, "qRcmd,71756974", true);
        assert!(String::from_utf8(hex_decode(&reply).unwrap())
            .unwrap()
            .contains("disconnect"));
        assert_eq!(exchange(&mut second, "D", true), "OK");
        done.recv_timeout(TIMEOUT).unwrap().unwrap();
    }

    #[test]
    fn listener_once_exits_after_detach() {
        let (addr, done) = listener(true);
        assert_eq!(exchange(&mut connect(addr), "D", true), "OK");
        done.recv_timeout(TIMEOUT).unwrap().unwrap();
    }

    #[test]
    fn listener_accepts_after_eof_and_kill() {
        let (addr, done) = listener(false);
        let mut first = connect(addr);
        exchange(&mut first, "?", true);
        drop(first);
        let mut second = connect(addr);
        write_rsp_packet(&mut second, "k").unwrap();
        let mut response = Vec::new();
        second.read_to_end(&mut response).unwrap();
        assert_eq!(response, b"+");
        let mut third = connect(addr);
        exchange(&mut third, "qRcmd,71756974", true);
        drop(third);
        done.recv_timeout(TIMEOUT).unwrap().unwrap();
    }
}
