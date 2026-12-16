//! LX7 local compare timers. One model cycle per RAM-machine round,
//! independent of the other core's retired count. No wall clock input.
use super::*;
const TIMER: [u32; 3] = [6, 15, 16];
const LEVEL: [u32; 5] = [0x000637ff, 0x00380000, 0x28c08800, 0x53000000, 0x84010000];
const CMP: [&str; 3] = ["CCOMPARE0", "CCOMPARE1", "CCOMPARE2"];
const EPC: [&str; 5] = ["EPC1", "EPC2", "EPC3", "EPC4", "EPC5"];
const EPS: [&str; 4] = ["EPS2", "EPS3", "EPS4", "EPS5"];

pub(super) fn write_compare(cpu: &mut Cpu, i: usize, v: u32) {
    put(cpu, CMP[i], v);
    put(cpu, "INTERRUPT", get(cpu, "INTERRUPT") & !(1 << TIMER[i]));
}
pub(super) fn wait(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    put(cpu, "PS", (get(cpu, "PS") & !15) | (arg(cpu, args[0]) & 15));
    put(cpu, "s3sleep", 1);
}
pub(super) fn rsil(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let old = get(cpu, "PS");
    put(cpu, "PS", (old & !15) | (arg(cpu, args[0]) & 15));
    cpu.write_var(dst, old);
}
pub(super) fn rfe(cpu: &mut Cpu, dst: VarNode, _: [Value; 2]) {
    put(cpu, "PS", get(cpu, "PS") & !EXCM);
    cpu.write_var(dst, get(cpu, "EPC1"));
}
// Resolve register names once per interpreter, outside the per-cycle path.
pub(crate) struct Clock {
    count: VarNode,
    pending: VarNode,
    enable: VarNode,
    ps: VarNode,
    sleep: VarNode,
    cmp: [VarNode; 3],
}
impl Clock {
    pub(crate) fn new(cpu: &Cpu) -> Self {
        Self {
            count: reg(cpu, "CCOUNT"),
            pending: reg(cpu, "INTERRUPT"),
            enable: reg(cpu, "INTENABLE"),
            ps: reg(cpu, "PS"),
            sleep: reg(cpu, "s3sleep"),
            cmp: CMP.map(|s| reg(cpu, s)),
        }
    }
    pub(crate) fn asleep(&self, cpu: &Cpu) -> bool {
        cpu.read_var::<u32>(self.sleep) != 0
    }
    pub(crate) fn tick(&self, cpu: &mut Cpu) {
        let count = cpu.read_var::<u32>(self.count).wrapping_add(1);
        cpu.write_var(self.count, count);
        let mut pending = cpu.read_var::<u32>(self.pending);
        for (i, cmp) in self.cmp.iter().enumerate() {
            if cpu.read_var::<u32>(*cmp) == count {
                pending |= 1 << TIMER[i];
            }
        }
        cpu.write_var(self.pending, pending);
    }
    pub(crate) fn sample_irq(&self, cpu: &mut Cpu, external_levels: u32) -> Option<u8> {
        const EXTERNAL_LEVEL_MASK: u32 = 0x8fbe333f;
        let pending = (cpu.read_var::<u32>(self.pending) & !EXTERNAL_LEVEL_MASK)
            | (external_levels & (EXTERNAL_LEVEL_MASK | (1 << 28)));
        cpu.write_var(self.pending, pending);
        let ps = cpu.read_var::<u32>(self.ps);
        let mask = (ps & 15).max(if ps & EXCM != 0 { 3 } else { 0 });
        let active = pending & cpu.read_var::<u32>(self.enable);
        if let Some(level) = (1..=5usize)
            .rev()
            .find(|&l| l as u32 > mask && active & LEVEL[l - 1] != 0)
        {
            cpu.write_var(self.sleep, 0u32);
            put(cpu, EPC[level - 1], cpu.read_pc() as u32);
            let offset = if level == 1 {
                put(cpu, "EXCCAUSE", 4);
                cpu.write_var(self.ps, ps | EXCM);
                if ps & 32 != 0 {
                    0x340
                } else {
                    0x300
                }
            } else {
                put(cpu, EPS[level - 2], ps);
                cpu.write_var(self.ps, (ps & !15) | EXCM | level as u32);
                0x180 + 64 * (level as u32 - 2)
            };
            cpu.write_pc(u64::from(get(cpu, "VECBASE") + offset));
            return Some(level as u8);
        }
        (cpu.read_var::<u32>(self.sleep) == 0).then_some(0)
    }

    // No peripheral or compare event may occur strictly inside this interval.
    pub(crate) fn event_distance(&self, cpu: &Cpu, lines: u32) -> Option<u64> {
        let pending = (cpu.read_var::<u32>(self.pending) & !0x8fbe333f) | (lines & 0x8fbe333f);
        let ps = cpu.read_var::<u32>(self.ps);
        let mask = (ps & 15).max(if ps & EXCM != 0 { 3 } else { 0 });
        if LEVEL.iter().enumerate().any(|(i, m)| {
            i as u32 + 1 > mask && m & pending & cpu.read_var::<u32>(self.enable) != 0
        }) {
            return None;
        }
        let count = cpu.read_var::<u32>(self.count);
        self.cmp
            .iter()
            .map(|s| u64::from(cpu.read_var::<u32>(*s).wrapping_sub(count).wrapping_sub(1)) + 1)
            .min()
    }
    pub(crate) fn skip_quiet(&self, cpu: &mut Cpu, n: u64) {
        cpu.write_var(
            self.count,
            cpu.read_var::<u32>(self.count).wrapping_add(n as u32),
        )
    }
}
