//! Execute only the leading supported operations of a certified prefix.
//! Never extend the grant: the first unsupported instruction and the entire
//! suffix go to Icicle, including branches and hardware loop endpoints.
use super::*;
use icicle_vm::cpu::ExceptionCode;

#[derive(Clone, Copy)]
pub(super) enum Action {
    Vm,
    Const(u8, u32),
    Mov(u8, u8),
    Add(u8, u8, u8, u8),
    Sub(u8, u8, u8),
    AddImm(u8, u8, u32),
    Or(u8, u8, u8),
    And(u8, u8, u8),
    Xor(u8, u8, u8),
    Left(u8, u8, u8),
    Field(u8, u8, u8, u32),
    // Data register, unmodified base, byte displacement, access kind.
    Data(u8, u8, u16, Access),
}

#[derive(Clone, Copy)]
pub(super) enum Access {
    Byte,
    Half,
    Word,
    StoreWord,
}

impl Action {
    pub(super) fn decode(text: &str, op: Op) -> Option<Self> {
        if op.terminal {
            return None;
        }
        let (mn, args) = text.trim().split_once(char::is_whitespace)?;
        let mut args = args.trim_end_matches(',').split(',').map(str::trim);
        let ar = |s: &str| s.strip_prefix('a')?.parse::<u8>().ok().filter(|&i| i < 16);
        let unsigned = |s: &str| {
            s.strip_prefix("0x")
                .map_or_else(|| s.parse::<u8>().ok(), |v| u8::from_str_radix(v, 16).ok())
        };
        let d = ar(args.next()?)?;
        if let Some((base, disp, width, store)) = op.memory {
            // Reuse the exact addressing operands certified by prefix().
            let access = match (mn, width, store) {
                ("l8ui", 1, false) => Access::Byte,
                ("l16ui", 2, false) => Access::Half,
                ("l32i" | "l32i.n", 4, false) => Access::Word,
                ("s32i" | "s32i.n", 4, true) => Access::StoreWord,
                _ => return None,
            };
            return Some(Self::Data(d, base as u8, disp.try_into().ok()?, access));
        }
        let a = args.next()?;
        let action = match mn {
            "movi" | "movi.n" => Self::Const(d, poll::movi_value(a, mn == "movi.n")?),
            "mov.n" => Self::Mov(d, ar(a)?),
            _ => {
                let x = ar(a)?;
                let b = args.next()?;
                match mn {
                    "add" | "add.n" => Self::Add(d, x, ar(b)?, 0),
                    "addx2" => Self::Add(d, x, ar(b)?, 1),
                    "addx4" => Self::Add(d, x, ar(b)?, 2),
                    "addx8" => Self::Add(d, x, ar(b)?, 3),
                    "sub" => Self::Sub(d, x, ar(b)?),
                    "addi" | "addi.n" => {
                        // Both constructors produce signed byte-range values;
                        // ADDI.N uses the all-ones 32-bit constant for -1.
                        let v = match b {
                            "0xffffffff" | "0xffffffffffffffff" => u32::MAX,
                            _ => poll::movi_value(b, true)?,
                        };
                        Self::AddImm(d, x, v)
                    }
                    "or" => Self::Or(d, x, ar(b)?),
                    "and" => Self::And(d, x, ar(b)?),
                    "xor" => Self::Xor(d, x, ar(b)?),
                    "slli" => Self::Left(d, x, unsigned(b).filter(|&n| n < 32)?),
                    "srli" | "extui" => {
                        let shift = unsigned(b).filter(|&n| n < 32)?;
                        let mask = if mn == "srli" {
                            u32::MAX
                        } else {
                            let width = unsigned(args.next()?).filter(|n| (1..=16).contains(n))?;
                            (1u32 << width) - 1
                        };
                        Self::Field(d, x, shift, mask)
                    }
                    _ => return None,
                }
            }
        };
        args.next().is_none().then_some(action)
    }
}

impl Proof {
    pub(in crate::chip::esp32s3) fn execute_prefix(
        &self,
        vm: &mut Vm,
        pcs: &[u32],
        stats: &mut BatchStats,
    ) -> Result<u64, String> {
        use Action::*;
        let c = &mut vm.cpu;
        if c.pending_exception.is_some()
            || !matches!(
                ExceptionCode::from_u32(c.exception.code),
                ExceptionCode::None | ExceptionCode::InstructionLimit
            )
            || c.mem.exit_request
            || self.shapes.has_hooks()
            || c.read_var::<u32>(self.ps) & 0x40010 == 0x40000
        {
            return Ok(0);
        }
        let lend = c.read_var::<u32>(self.lend);
        let mut next = c.read_pc() as u32;
        let mut done = 0;
        let mut ram = 0;
        for (&pc, &(action, end)) in pcs.iter().zip(&self.direct) {
            if pc != next || end == lend {
                break;
            }
            let r = |i: u8| c.read_var::<u32>(self.ar[i as usize]);
            let write = match action {
                Vm => break,
                Const(d, v) => Some((d, v)),
                Mov(d, x) => Some((d, r(x))),
                Add(d, x, y, n) => Some((d, (r(x) << n).wrapping_add(r(y)))),
                Sub(d, x, y) => Some((d, r(x).wrapping_sub(r(y)))),
                AddImm(d, x, v) => Some((d, r(x).wrapping_add(v))),
                Or(d, x, y) => Some((d, r(x) | r(y))),
                And(d, x, y) => Some((d, r(x) & r(y))),
                Xor(d, x, y) => Some((d, r(x) ^ r(y))),
                Left(d, x, n) => Some((d, r(x) << n)),
                Field(d, x, n, mask) => Some((d, (r(x) >> n) & mask)),
                Data(d, base, disp, access) => {
                    // No cached host address. The aligned operand has already
                    // passed mapping, permissions and code dependency checks.
                    // In particular, staging stores and status reads stay in the VM.
                    let a = r(base).wrapping_add(u32::from(disp));
                    if !(D1..END_D).contains(&a) {
                        break;
                    }
                    let addr = u64::from(a);
                    let read = perm::READ | perm::INIT;
                    let err = |e| format!("certified RAM access pc={pc:#x} addr={a:#x}: {e:?}");
                    ram += 1;
                    match access {
                        Access::Byte => {
                            Some((d, u32::from(c.mem.read::<1>(addr, read).map_err(err)?[0])))
                        }
                        Access::Half => Some((
                            d,
                            u16::from_le_bytes(c.mem.read(addr, read).map_err(err)?) as u32,
                        )),
                        Access::Word => {
                            Some((d, u32::from_le_bytes(c.mem.read(addr, read).map_err(err)?)))
                        }
                        Access::StoreWord => {
                            let bytes = r(d).to_le_bytes();
                            c.mem.write(addr, bytes, perm::WRITE).map_err(err)?;
                            if c.mem.exit_request {
                                return Err(format!(
                                    "unexpected certified RAM exit pc={pc:#x} addr={a:#x}"
                                ));
                            }
                            None
                        }
                    }
                }
            };
            if let Some((dst, value)) = write {
                c.write_var(self.ar[dst as usize], value);
            }
            next = end;
            done += 1;
        }
        if done != 0 {
            c.write_pc(next.into());
            c.icount += done;
            stats.compact_alu += done - ram;
            stats.compact_ram += ram;
        }
        Ok(done)
    }
}
