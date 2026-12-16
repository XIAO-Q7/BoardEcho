//! Raw register order in the ESP32-S3 GDB 17.1 built-in xtensa-config.
//! GDB supplies cooked registers (starting at 212) itself.
use super::*;

pub(crate) const COUNT: usize = 212;
pub(crate) fn size(n: usize) -> usize {
    if (120..128).contains(&n) {
        16
    } else {
        4
    }
}

// Names after the physical ARs, up to the last core special register.
// Slots 180..212 belong to the external debug/trace module.
const NAMES: [&str; 115] = [
    "LBEG",
    "LEND",
    "LCOUNT",
    "SAR",
    "WINDOWBASE",
    "WINDOWSTART",
    "CONFIGID0",
    "CONFIGID1",
    "PS",
    "THREADPTR",
    "BR",
    "SCOMPARE1",
    "ACCLO",
    "ACCHI",
    "M0",
    "M1",
    "M2",
    "M3",
    "GPIO_OUT",
    "f0",
    "f1",
    "f2",
    "f3",
    "f4",
    "f5",
    "f6",
    "f7",
    "f8",
    "f9",
    "f10",
    "f11",
    "f12",
    "f13",
    "f14",
    "f15",
    "FCR",
    "FSR",
    "ACCX_0",
    "ACCX_1",
    "QACC_H_0",
    "QACC_H_1",
    "QACC_H_2",
    "QACC_H_3",
    "QACC_H_4",
    "QACC_L_0",
    "QACC_L_1",
    "QACC_L_2",
    "QACC_L_3",
    "QACC_L_4",
    "SAR_BYTE",
    "FFT_BIT_WIDTH",
    "UA_STATE_0",
    "UA_STATE_1",
    "UA_STATE_2",
    "UA_STATE_3",
    "q0",
    "q1",
    "q2",
    "q3",
    "q4",
    "q5",
    "q6",
    "q7",
    "MMID",
    "IBREAKENABLE",
    "MEMCTL",
    "ATOMCTL",
    "DDR",
    "IBREAKA0",
    "IBREAKA1",
    "DBREAKA0",
    "DBREAKA1",
    "DBREAKC0",
    "DBREAKC1",
    "EPC1",
    "EPC2",
    "EPC3",
    "EPC4",
    "EPC5",
    "EPC6",
    "EPC7",
    "DEPC",
    "EPS2",
    "EPS3",
    "EPS4",
    "EPS5",
    "EPS6",
    "EPS7",
    "EXCSAVE1",
    "EXCSAVE2",
    "EXCSAVE3",
    "EXCSAVE4",
    "EXCSAVE5",
    "EXCSAVE6",
    "EXCSAVE7",
    "CPENABLE",
    "INTERRUPT",
    "INTSET",
    "INTCLEAR",
    "INTENABLE",
    "VECBASE",
    "EXCCAUSE",
    "DEBUGCAUSE",
    "CCOUNT",
    "PRID",
    "ICOUNT",
    "ICOUNTLEVEL",
    "EXCVADDR",
    "CCOMPARE0",
    "CCOMPARE1",
    "CCOMPARE2",
    "MISC0",
    "MISC1",
    "MISC2",
    "MISC3",
];

fn physical_ar(cpu: &Cpu, n: usize) -> VarNode {
    let base = get(cpu, "WindowBase") as usize * 4;
    WINDOW_REGS.get().unwrap()[n.wrapping_sub(base) & 63]
}

pub(crate) fn read(cpu: &Cpu, n: usize) -> u128 {
    match n {
        0 => cpu.read_pc().into(),
        1..=64 => cpu.read_var::<u32>(physical_ar(cpu, n - 1)).into(),
        // XCHAL_HW_CONFIGID{0,1} in the ESP32-S3 core-isa.h.
        71 => 0xc2f0_fffe,
        72 => 0x2309_0f1f,
        120..=127 => cpu.read_var::<u128>(reg(cpu, NAMES[n - 65])),
        // Unmodeled OCD registers and write-only interrupt aliases.
        128 | 129 | 132..=138 | 162 | 163 | 167 | 170 | 171 => 0,
        65..=179 => {
            let name = NAMES[n - 65];
            if let Some((r, _)) = REGISTERS.get(name) {
                r.value(cpu).into()
            } else {
                cpu.arch
                    .sleigh
                    .get_varnode(name)
                    .map_or(0, |r| cpu.read_var::<u32>(r).into())
            }
        }
        _ => 0,
    }
}

pub(crate) fn write(cpu: &mut Cpu, n: usize, v: u128) {
    // Restoring an unchanged G image must not acknowledge timer interrupts.
    if v == read(cpu, n) {
        return;
    }
    match n {
        0 => cpu.write_pc(v as u32 as u64),
        1..=64 => cpu.write_var(physical_ar(cpu, n - 1), v as u32),
        120..=127 => cpu.write_var(reg(cpu, NAMES[n - 65]), v),
        // Configuration/processor IDs are read-only; unmodeled OCD registers
        // accept writes without inventing target state.
        71 | 72 | 128 | 129 | 132..=138 | 167 | 169..=171 => (),
        162 | 163 => {
            access(cpu, if n == 162 { 226 } else { 227 }, Some(v as u32));
        }
        65..=179 => {
            let name = NAMES[n - 65];
            match REGISTERS.get(name) {
                Some((Register::Special(i), mask)) => {
                    access(cpu, *i, Some(v as u32 & mask));
                }
                Some((Register::Word(name), mask)) => put(cpu, name, v as u32 & mask),
                _ => {
                    if let Some(r) = cpu.arch.sleigh.get_varnode(name) {
                        cpu.write_var(r, v as u32);
                    }
                }
            }
        }
        _ => (),
    }
}
