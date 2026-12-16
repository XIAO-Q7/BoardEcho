//! Architectural debug names. Helpers, physical window storage and lifter
//! temporaries have no register numbers in this protocol.
pub(crate) mod gdb;
use super::*;
use std::collections::{BTreeMap, BTreeSet};

enum Register {
    Pc,
    Special(u32),
    Word(String),
}
type Registers = BTreeMap<String, (Register, u32)>;
static REGISTERS: std::sync::LazyLock<Registers> = std::sync::LazyLock::new(|| {
    let mut r = BTreeMap::new();
    for i in 0..=255 {
        if let Some((name, mask)) = sreg(i) {
            r.insert(name.to_ascii_uppercase(), (Register::Special(i), mask));
        }
    }
    for (name, mask) in [("THREADPTR", u32::MAX), ("FSR", 0xf80), ("FCR", 0x7f)] {
        r.insert(name.into(), (Register::Word(name.into()), mask));
    }
    for prefix in ["a", "f"] {
        for i in 0..16 {
            let name = format!("{prefix}{i}");
            r.insert(name.clone(), (Register::Word(name), u32::MAX));
        }
    }
    r.insert("BR".into(), (Register::Special(4), 0xffff));
    r.insert("PC".into(), (Register::Pc, u32::MAX));
    r
});
impl Register {
    fn value(&self, cpu: &Cpu) -> u32 {
        match self {
            Self::Pc => cpu.read_pc() as u32,
            Self::Special(4) => logical_br(cpu),
            Self::Special(i) => get(cpu, sreg(*i).unwrap().0),
            Self::Word(n) => get(cpu, n),
        }
    }
}
pub(crate) fn value(cpu: &Cpu, name: &str) -> Option<u32> {
    let key = match name {
        "WindowBase" => "WINDOWBASE",
        "WindowStart" => "WINDOWSTART",
        n => n,
    };
    REGISTERS.get(key).map(|(r, _)| r.value(cpu))
}
pub(crate) fn read(cpu: &Cpu) -> BTreeMap<String, u32> {
    REGISTERS
        .iter()
        .map(|(n, (r, _))| (n.clone(), r.value(cpu)))
        .chain(pie::debug_words(cpu))
        .collect()
}
pub(crate) fn write(cpu: &mut Cpu, updates: &[(&str, u32)]) -> Result<(), String> {
    let regs = &*REGISTERS;
    let mut seen = BTreeSet::new();
    for &(n, v) in updates {
        let (_, mask) = regs
            .get(n)
            .ok_or_else(|| format!("unknown LX7 register {n}"))?;
        if n == "PRID"
            || n == "INTERRUPT" && v & !0x20000080 != 0
            || v & !mask != 0
            || !seen.insert(n)
        {
            return Err(format!("invalid LX7 register write {n}={v:#x}"));
        }
    }
    // Logical a-registers refer to the newly selected window regardless of wire order.
    if let Some(&(_, v)) = updates.iter().find(|(n, _)| *n == "WINDOWBASE") {
        rotate(cpu, v);
    }
    for &(n, v) in updates {
        match &regs[n].0 {
            Register::Pc => cpu.write_pc(v.into()),
            Register::Special(72) => (),
            Register::Special(i) => {
                access(cpu, *i, Some(v));
            }
            Register::Word(name) => put(cpu, name, v),
        }
    }
    Ok(())
}
