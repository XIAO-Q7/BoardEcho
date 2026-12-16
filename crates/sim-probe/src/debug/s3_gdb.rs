//! All-stop RSP for the native dual-core S3 machine. The client uses its
//! compiled-in ESP32-S3 xtensa-config; there is deliberately no target.xml.
use super::gdb::{hex_decode, hex_encode, GdbPacketOutcome};
use crate::{
    arch::xtensa::debug::gdb as regs,
    chip::esp32s3::{Cause, DebugStop, RamMachine},
};
use std::{collections::BTreeSet, io};

mod transport;

const PACKET_SIZE: usize = 0x4000;
const BAD: &str = "E01";
const FAULT: &str = "E14";

pub struct S3GdbServer<'a> {
    machine: &'a mut RamMachine,
    pub state: S3GdbSessionState,
}

/// RSP state parked between host callbacks, without borrowing the machine.
pub struct S3GdbSessionState {
    gen_core: usize,
    cont_core: Option<usize>,
    running: Option<(Action, usize)>,
    last_stop: String,
    breakpoints: BTreeSet<(u8, u32)>,
    no_ack: bool,
    detached: bool,
    quit: bool,
}

#[derive(Clone, Copy)]
enum Action {
    Continue,
    Step,
    Range(u32, u32),
}

fn core(tid: &str) -> Option<usize> {
    match tid {
        "1" => Some(0),
        "2" => Some(1),
        _ => None,
    }
}
fn number(s: &str) -> Result<u32, &'static str> {
    u32::from_str_radix(s, 16).map_err(|_| BAD)
}
fn memory_span(s: &str) -> Result<(u32, usize), &'static str> {
    let (a, n) = s.split_once(',').ok_or(BAD)?;
    let (a, n) = (number(a)?, number(n)?);
    if n > 0 && a.checked_add(n - 1).is_none() {
        return Err(FAULT);
    }
    if n as usize > PACKET_SIZE {
        return Err(BAD);
    }
    Ok((a, n as usize))
}

impl<'a> S3GdbServer<'a> {
    pub fn from_state(machine: &'a mut RamMachine, state: S3GdbSessionState) -> Self {
        Self { machine, state }
    }
    pub fn new(machine: &'a mut RamMachine) -> Self {
        Self {
            machine,
            state: S3GdbSessionState {
                gen_core: 0,
                cont_core: None,
                running: None,
                last_stop: "T05thread:1;".into(),
                breakpoints: Default::default(),
                no_ack: false,
                detached: false,
                quit: false,
            },
        }
    }
    // Packet entry point without framing, as in the ARM server. Binary X data
    // stays in its wire representation until after the header has been parsed.
    pub fn handle_packet(&mut self, packet: &str) -> Option<String> {
        self.handle_packet_bytes(packet.as_bytes())
    }
    pub fn handle_packet_bytes(&mut self, packet: &[u8]) -> Option<String> {
        self.dispatch(packet, &mut || Ok(false))
            .expect("in-memory interrupt poll")
    }
    fn stop(&mut self, c: usize, signal: u8) -> String {
        self.state.gen_core = c;
        self.state.last_stop = format!("T{signal:02x}thread:{:x};", c + 1);
        self.state.last_stop.clone()
    }
    fn selected(&self, tid: &str) -> Result<Option<usize>, &'static str> {
        match tid {
            "-1" | "0" => Ok(None),
            _ => core(tid).map(Some).ok_or(BAD),
        }
    }
    fn dispatch(
        &mut self,
        bytes: &[u8],
        poll: &mut impl FnMut() -> io::Result<bool>,
    ) -> io::Result<Option<String>> {
        if let Some(raw) = bytes.strip_prefix(b"X") {
            return Ok(Some(self.binary_write(raw).unwrap_or_else(str::to_owned)));
        }
        let Ok(pkt) = std::str::from_utf8(bytes) else {
            return Ok(Some(BAD.into()));
        };
        if !pkt.is_ascii() {
            return Ok(Some(BAD.into()));
        }
        use GdbPacketOutcome::*;
        match self.handle_packet_async(pkt) {
            StartedRunning => loop {
                if poll()? {
                    return Ok(self.interrupt_async());
                }
                if let Some(reply) = self.poll_run_slice(200_000) {
                    return Ok(Some(reply));
                }
            },
            Reply(s) => Ok(Some(s)),
            Detached => Ok(Some("OK".into())),
            Quit if pkt != "k" => Ok(Some("OK".into())),
            NoReply | Quit => Ok(None),
        }
    }

    pub fn handle_packet_async(&mut self, pkt: &str) -> GdbPacketOutcome {
        use GdbPacketOutcome::*;
        if !pkt.is_ascii() {
            return Reply(BAD.into());
        }
        if pkt == "\x03" {
            return self.interrupt_async().map_or(NoReply, Reply);
        }
        if pkt == "k" {
            self.state.quit = true;
        } else if pkt.starts_with("vCont;") || pkt.starts_with(['c', 's']) {
            if self.is_running() {
                return Reply(BAD.into());
            }
            return match self.resume_action(pkt) {
                Ok(pair) => {
                    self.state.running = Some(pair);
                    StartedRunning
                }
                Err(e) => Reply(e.into()),
            };
        } else {
            let reply = self.command(pkt).unwrap_or_else(str::to_owned);
            if !self.state.detached && !self.state.quit {
                return Reply(reply);
            }
        }
        self.state.running = None;
        if self.state.quit {
            Quit
        } else {
            Detached
        }
    }
    fn command(&mut self, p: &str) -> Result<String, &'static str> {
        let reply = match p {
            "?" => return Ok(self.state.last_stop.clone()),
            "QStartNoAckMode" => {
                self.state.no_ack = true;
                "OK"
            }
            "qfThreadInfo" => "m1,2",
            "qsThreadInfo" => "l",
            "qC" => return Ok(format!("QC{}", self.state.gen_core + 1)),
            "qAttached" => "1",
            "qOffsets" => "Text=0;Data=0;Bss=0",
            "vCont?" => "vCont;c;C;s;S;r",
            "D" => {
                self.state.detached = true;
                "OK"
            }
            _ if p == "qSupported" || p.starts_with("qSupported:") => {
                return Ok(format!(
                    "PacketSize={PACKET_SIZE:x};QStartNoAckMode+;vContSupported+"
                ))
            }
            _ if p.starts_with("qThreadExtraInfo,") => {
                let c = core(&p[17..]).ok_or(BAD)?;
                return Ok(hex_encode(self.core_info(c).as_bytes()));
            }
            _ if p.starts_with("Hg") || p.starts_with("Hc") => {
                let c = self.selected(&p[2..])?;
                if p.starts_with("Hg") {
                    self.state.gen_core = c.unwrap_or(self.state.gen_core);
                } else {
                    self.state.cont_core = c;
                }
                "OK"
            }
            _ if p.starts_with('T') => {
                core(&p[1..]).ok_or(BAD)?;
                "OK"
            }
            "g" => return Ok(self.read_registers(0..regs::COUNT)),
            _ if p.starts_with('p') => {
                let n = Self::regnum(&p[1..])?;
                return Ok(self.read_registers(n..n + 1));
            }
            _ if p.starts_with('G') => {
                self.write_registers(0..regs::COUNT, &p[1..])?;
                "OK"
            }
            _ if p.starts_with('P') => {
                let (n, v) = p[1..].split_once('=').ok_or(BAD)?;
                let n = Self::regnum(n)?;
                self.write_registers(n..n + 1, v)?;
                "OK"
            }
            _ if p.starts_with('m') => {
                let (a, n) = memory_span(&p[1..])?;
                if n > PACKET_SIZE / 2 {
                    return Err(BAD);
                }
                let mut out = Vec::with_capacity(n);
                while out.len() < n {
                    let addr = a + out.len() as u32;
                    let off = (addr & 3) as usize;
                    // All mapped S3 aperture boundaries are word aligned.
                    // MMIO requires an aligned, non-consuming word peek.
                    let word = self
                        .machine
                        .peek::<4>(self.state.gen_core, addr & !3)
                        .map_err(|_| FAULT)?;
                    let take = (4 - off).min(n - out.len());
                    out.extend_from_slice(&word[off..off + take]);
                }
                return Ok(hex_encode(&out));
            }
            _ if p.starts_with('M') => {
                let (header, data) = p[1..].split_once(':').ok_or(BAD)?;
                return self.write_memory(header, &hex_decode(data).map_err(|_| BAD)?);
            }
            _ if p.starts_with(['z', 'Z']) => return self.breakpoint(p),
            _ if p.starts_with("qRcmd,") => {
                let cmd = hex_decode(&p[6..]).map_err(|_| BAD)?;
                return self.monitor(std::str::from_utf8(&cmd).map_err(|_| BAD)?);
            }
            _ => "",
        };
        Ok(reply.into())
    }
    fn regnum(s: &str) -> Result<usize, &'static str> {
        let n = number(s)? as usize;
        (n < regs::COUNT).then_some(n).ok_or(BAD)
    }
    fn read_registers(&self, numbers: std::ops::Range<usize>) -> String {
        let mut bytes = Vec::new();
        for n in numbers {
            bytes.extend_from_slice(
                &self
                    .machine
                    .gdb_register(self.state.gen_core, n)
                    .to_le_bytes()[..regs::size(n)],
            );
        }
        hex_encode(&bytes)
    }
    fn write_registers(
        &mut self,
        numbers: std::ops::Range<usize>,
        hex: &str,
    ) -> Result<(), &'static str> {
        if hex.len() != 2 * numbers.clone().map(regs::size).sum::<usize>() {
            return Err(BAD);
        }
        let bytes = hex_decode(hex).map_err(|_| BAD)?;
        let mut offset = 0;
        for n in numbers {
            let size = regs::size(n);
            let mut raw = [0; 16];
            raw[..size].copy_from_slice(&bytes[offset..offset + size]);
            self.machine
                .set_gdb_register(self.state.gen_core, n, u128::from_le_bytes(raw));
            offset += size;
        }
        Ok(())
    }
    fn write_memory(&mut self, header: &str, data: &[u8]) -> Result<String, &'static str> {
        let (a, n) = memory_span(header)?;
        if data.len() != n {
            return Err(BAD);
        }
        self.machine
            .poke(self.state.gen_core, a, data)
            .map_err(|_| FAULT)?;
        Ok("OK".into())
    }
    fn binary_write(&mut self, raw: &[u8]) -> Result<String, &'static str> {
        let colon = raw.iter().position(|b| *b == b':').ok_or(BAD)?;
        let header = std::str::from_utf8(&raw[..colon]).map_err(|_| BAD)?;
        let mut iter = raw[colon + 1..].iter().copied();
        let mut data = Vec::new();
        while let Some(b) = iter.next() {
            data.push(if b == b'}' {
                iter.next().ok_or(BAD)? ^ 0x20
            } else {
                b
            });
        }
        self.write_memory(header, &data)
    }
    fn breakpoint(&mut self, p: &str) -> Result<String, &'static str> {
        let mut parts = p[1..].split(',');
        let kind = match parts.next() {
            Some("0") => 0,
            Some("1") => 1,
            _ => return Ok(String::new()),
        };
        let addr = number(parts.next().ok_or(BAD)?)?;
        number(parts.next().ok_or(BAD)?)?;
        if parts.next().is_some() {
            return Err(BAD);
        }
        if p.starts_with('Z') {
            self.state.breakpoints.insert((kind, addr));
        } else {
            self.state.breakpoints.remove(&(kind, addr));
        }
        let sites = self
            .state
            .breakpoints
            .iter()
            .flat_map(|&(_, a)| [(0, a), (1, a)])
            .collect::<Vec<_>>();
        self.machine.breakpoints(&sites).map_err(|_| BAD)?;
        Ok("OK".into())
    }
    fn core_info(&self, c: usize) -> String {
        let v = &self.machine.cores()[c];
        format!(
            "Core {c} ({}) {:?} PC={:#010x}",
            ["PRO_CPU", "APP_CPU"][c],
            v.state,
            v.pc
        )
    }
    fn monitor(&mut self, cmd: &str) -> Result<String, &'static str> {
        let words: Vec<_> = cmd.split_whitespace().collect();
        let msg = match words.as_slice() {
            ["help"] => "help, info/cores, regs [0|1], diag, quit\n".into(),
            ["info" | "cores"] => {
                let cursor = self.machine.pause();
                format!(
                    "cycle={} quanta={}\n{}\n{}\n",
                    cursor.cycle,
                    cursor.quanta,
                    self.core_info(0),
                    self.core_info(1)
                )
            }
            ["regs"] | ["regs", "0" | "1"] => {
                let c = words
                    .get(1)
                    .map_or(self.state.gen_core, |&i| usize::from(i == "1"));
                let (_, r) = self.machine.read_regs(c).map_err(|_| BAD)?;
                r.iter().map(|(n, v)| format!("{n}={v:#010x}\n")).collect()
            }
            ["diag"] => format!("{:?}\n", self.machine.diagnostic()),
            ["quit"] => {
                self.state.quit = true;
                return Ok("OK".into());
            }
            _ => return Err(BAD),
        };
        Ok(hex_encode(msg.as_bytes()))
    }

    fn resume_action(&mut self, pkt: &str) -> Result<(Action, usize), &'static str> {
        let default = self.state.cont_core.unwrap_or(self.state.gen_core);
        let Some(actions) = pkt.strip_prefix("vCont;") else {
            if pkt.len() > 1 {
                self.machine
                    .set_gdb_register(default, 0, number(&pkt[1..])?.into());
            }
            return Ok((
                if pkt.starts_with('s') {
                    Action::Step
                } else {
                    Action::Continue
                },
                default,
            ));
        };
        // GDB uses e.g. vCont;s:2;c (step thread 2 while peers run).
        // The native scheduler runs peers up to the selected retirement.
        let mut selected = None;
        let mut cont = None;
        for part in actions.split(';') {
            let (op, tid) = part
                .split_once(':')
                .map_or((part, None), |(o, t)| (o, Some(t)));
            let c = tid
                .map(|t| self.selected(t))
                .transpose()?
                .flatten()
                .unwrap_or(default);
            let action = match op {
                "c" => Action::Continue,
                "s" => Action::Step,
                _ if op.starts_with(['C', 'S']) && op.len() == 3 => {
                    number(&op[1..])?;
                    if op.starts_with('S') {
                        Action::Step
                    } else {
                        Action::Continue
                    }
                }
                _ if op.starts_with('r') => {
                    let (lo, hi) = op[1..].split_once(',').ok_or(BAD)?;
                    Action::Range(number(lo)?, number(hi)?)
                }
                _ => return Err(BAD),
            };
            if matches!(action, Action::Continue) {
                cont.get_or_insert((action, c));
            } else if selected.replace((action, c)).is_some() {
                return Err(BAD);
            }
        }
        selected.or(cont).ok_or(BAD)
    }
    pub fn is_running(&self) -> bool {
        self.state.is_running()
    }

    pub fn interrupt_async(&mut self) -> Option<String> {
        let c = self
            .state
            .running
            .take()
            .map_or(self.state.gen_core, |(_, c)| c);
        Some(self.stop(c, 2))
    }

    /// Run at most one machine slice; range-steps yield after each retirement.
    pub fn poll_run_slice(&mut self, cycles: u64) -> Option<String> {
        let (action, c) = self.state.running?;
        let core = match action {
            Action::Continue => None,
            Action::Range(..) | Action::Step => Some(c),
        };
        let result = self.machine.debug_run(core, cycles, &Default::default());
        let (core_id, signal) = match result.map(|r| r.stop) {
            Ok(DebugStop::Budget) => return None,
            Ok(DebugStop::Diagnostic(d))
                if matches!(d.cause, Cause::WindowVector(_) | Cause::GuestVector(_)) =>
            {
                return None
            }
            Ok(DebugStop::Diagnostic(d)) => (d.core_id, 11),
            Ok(DebugStop::Cancelled) => (c, 2),
            Ok(DebugStop::Breakpoint { core_id, .. }) => (core_id, 5),
            Ok(DebugStop::Retired) if matches!(action, Action::Range(lo, hi) if (lo..hi).contains(&self.machine.cores()[c].pc)) => {
                return None
            }
            Ok(DebugStop::Retired | DebugStop::Blocked(_)) => (c, 5),
            Err(_) => (c, 11),
        };
        self.state.running = None;
        Some(self.stop(core_id, signal))
    }
}

impl S3GdbSessionState {
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }
}
