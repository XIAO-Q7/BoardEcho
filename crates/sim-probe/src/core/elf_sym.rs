//! Zero-dependency ELF32 symbol and section parser for Cortex-M images (LE and BE8).
//! Supplies symbols for firmware diagnostics and FreeRTOS thread awareness.
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolInfo {
    pub name: String,
    pub address: u64,
    pub size: u64,
    pub is_func: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElfSection {
    pub name: String,
    pub address: u64,
    pub offset: usize,
    pub size: u64,
    pub flags: u32,
    pub sh_type: u32,
}

impl ElfSection {
    pub const SHF_WRITE: u32 = 0x1;
    pub const SHF_ALLOC: u32 = 0x2;
    pub const SHF_EXECINSTR: u32 = 0x4;
    pub const SHT_PROGBITS: u32 = 1;
    pub const SHT_NOBITS: u32 = 8;

    pub fn is_exec(&self) -> bool {
        self.flags & Self::SHF_EXECINSTR != 0 && self.size > 0
    }

    pub fn is_alloc(&self) -> bool {
        self.flags & Self::SHF_ALLOC != 0 && self.size > 0
    }
}

/// Deduplicated function entry discovered from `.symtab` (including weak symbols and size-0
/// hand-written assembly symbols whose size is gap-filled up to the next code symbol).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FuncSymbolEntry {
    pub entry: u64,
    pub size: u64,
    pub primary_name: String,
    pub aliases: Vec<String>,
    pub is_weak: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ElfSymbols {
    by_name: BTreeMap<String, SymbolInfo>,
    /// Sorted (addr & !1, size, name) for function symbols (STT_FUNC or executable section).
    funcs: Vec<(u64, u64, String)>,
    sections: Vec<ElfSection>,
    func_entries: Vec<FuncSymbolEntry>,
    all_names: Vec<String>,
}

impl ElfSymbols {
    /// Parse `.symtab`, `.strtab`, and section headers from an ELF32 image. Non-ELF or stripped
    /// images cleanly return an empty (or section-only) table.
    pub fn parse(data: &[u8]) -> Self {
        let mut out = Self::default();
        if !data.starts_with(b"\x7fELF") || data.len() < 52 || data[4] != 1 {
            return out;
        }
        let big = match data[5] {
            1 => false,
            2 => true,
            _ => return out,
        };
        let u16at = |i: usize| -> Option<u16> {
            let b: [u8; 2] = data.get(i..i + 2)?.try_into().ok()?;
            Some(if big {
                u16::from_be_bytes(b)
            } else {
                u16::from_le_bytes(b)
            })
        };
        let u32at = |i: usize| -> Option<u32> {
            let b: [u8; 4] = data.get(i..i + 4)?.try_into().ok()?;
            Some(if big {
                u32::from_be_bytes(b)
            } else {
                u32::from_le_bytes(b)
            })
        };
        let Some(shoff) = u32at(32).map(|v| v as usize) else {
            return out;
        };
        let Some(shentsize) = u16at(46).map(usize::from) else {
            return out;
        };
        let Some(shnum) = u16at(48).map(usize::from) else {
            return out;
        };
        let shstrndx = u16at(50).map(usize::from).unwrap_or(0);
        if shoff == 0 || shentsize < 40 || shnum == 0 {
            return out;
        }
        let Some(end) = shoff.checked_add(shnum.saturating_mul(shentsize)) else {
            return out;
        };
        if end > data.len() {
            return out;
        }

        // Parse section header string table (.shstrtab) if present.
        let shstrtab: &[u8] = if shstrndx < shnum {
            let s = shoff + shstrndx * shentsize;
            let off = u32at(s + 16).unwrap_or(0) as usize;
            let sz = u32at(s + 20).unwrap_or(0) as usize;
            off.checked_add(sz)
                .and_then(|e| data.get(off..e))
                .unwrap_or(&[])
        } else {
            &[]
        };

        // Parse all section headers.
        let mut exec_shndx = BTreeSet::new();
        for idx in 0..shnum {
            let sh = shoff + idx * shentsize;
            let sh_name = u32at(sh).unwrap_or(0) as usize;
            let sh_type = u32at(sh + 4).unwrap_or(0);
            let sh_flags = u32at(sh + 8).unwrap_or(0);
            let sh_addr = u64::from(u32at(sh + 12).unwrap_or(0));
            let sh_offset = u32at(sh + 16).unwrap_or(0) as usize;
            let sh_size = u64::from(u32at(sh + 20).unwrap_or(0));
            let name = if sh_name < shstrtab.len() {
                let tail = &shstrtab[sh_name..];
                let nul = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
                std::str::from_utf8(&tail[..nul]).unwrap_or("").to_owned()
            } else {
                String::new()
            };
            if sh_flags & ElfSection::SHF_EXECINSTR != 0 && sh_size > 0 {
                exec_shndx.insert(idx as u16);
            }
            out.sections.push(ElfSection {
                name,
                address: sh_addr,
                offset: sh_offset,
                size: sh_size,
                flags: sh_flags,
                sh_type,
            });
        }

        // Track every function-like symbol grouped by normalized entry address (addr & !1).
        // Tuple per entry: (max_size, all_aliases, best_primary_name, best_rank, any_non_weak)
        struct EntryAcc {
            max_size: u64,
            aliases: BTreeSet<String>,
            primary: String,
            primary_rank: u8,
            all_weak: bool,
        }
        let mut entry_map: BTreeMap<u64, EntryAcc> = BTreeMap::new();
        let mut all_names_set: BTreeSet<String> = BTreeSet::new();

        for idx in 0..shnum {
            let sh = shoff + idx * shentsize;
            let sh_type = u32at(sh + 4).unwrap_or(0);
            if sh_type != 2 {
                // SHT_SYMTAB
                continue;
            }
            let sym_off = u32at(sh + 16).unwrap_or(0) as usize;
            let sym_size = u32at(sh + 20).unwrap_or(0) as usize;
            let str_idx = u32at(sh + 24).unwrap_or(0) as usize;
            let entsize = u32at(sh + 36).unwrap_or(16) as usize;
            if entsize < 16 || str_idx >= shnum {
                continue;
            }
            let str_sh = shoff + str_idx * shentsize;
            let str_off = u32at(str_sh + 16).unwrap_or(0) as usize;
            let str_size = u32at(str_sh + 20).unwrap_or(0) as usize;
            let Some(strtab) = str_off
                .checked_add(str_size)
                .and_then(|e| data.get(str_off..e))
            else {
                continue;
            };
            let count = sym_size / entsize;
            for i in 0..count {
                let off = sym_off + i * entsize;
                if off + 16 > data.len() {
                    break;
                }
                let st_name = u32at(off).unwrap_or(0) as usize;
                let st_value = u64::from(u32at(off + 4).unwrap_or(0));
                let st_size = u64::from(u32at(off + 8).unwrap_or(0));
                let st_info = data[off + 12];
                let st_shndx = u16at(off + 14).unwrap_or(0);
                if st_name == 0 || st_shndx == 0 || st_name >= strtab.len() {
                    continue;
                }
                let tail = &strtab[st_name..];
                let nul = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
                let Ok(name) = std::str::from_utf8(&tail[..nul]) else {
                    continue;
                };
                if name.is_empty() || name.starts_with('$') || name.starts_with(".L") {
                    continue;
                }
                let st_type = st_info & 0x0f;
                let bind = st_info >> 4; // 0=LOCAL, 1=GLOBAL, 2=WEAK
                if st_type == 3 || st_type == 4 {
                    // Skip STT_SECTION and STT_FILE for symbol-table lookup.
                    continue;
                }
                all_names_set.insert(name.to_owned());

                let in_exec = exec_shndx.contains(&st_shndx);
                let is_func = st_type == 2 || (st_type == 0 && in_exec && st_value != 0);
                let info = SymbolInfo {
                    name: name.to_owned(),
                    address: st_value,
                    size: st_size,
                    is_func,
                };
                // Prefer GLOBAL symbols over WEAK/LOCAL duplicates of the same name.
                let replace = match out.by_name.get(name) {
                    None => true,
                    Some(_) => bind == 1,
                };
                if replace {
                    out.by_name.insert(name.to_owned(), info);
                }
                if is_func && st_value != 0 {
                    let norm = st_value & !1;
                    // Rank: GLOBAL STT_FUNC (4) > LOCAL STT_FUNC (3) > WEAK STT_FUNC (2) > NOTYPE in exec (1)
                    let rank = match (st_type == 2, bind) {
                        (true, 1) => 4,
                        (true, 0) => 3,
                        (true, 2) => 2,
                        _ => 1,
                    };
                    let acc = entry_map.entry(norm).or_insert_with(|| EntryAcc {
                        max_size: st_size,
                        aliases: BTreeSet::new(),
                        primary: name.to_owned(),
                        primary_rank: rank,
                        all_weak: bind == 2,
                    });
                    acc.max_size = acc.max_size.max(st_size);
                    acc.aliases.insert(name.to_owned());
                    if bind != 2 {
                        acc.all_weak = false;
                    }
                    if rank > acc.primary_rank
                        || (rank == acc.primary_rank && name < acc.primary.as_str())
                    {
                        acc.primary = name.to_owned();
                        acc.primary_rank = rank;
                    }
                    if st_type == 2 {
                        out.funcs.push((norm, st_size, name.to_owned()));
                    }
                }
            }
        }

        // Fill size == 0 code entries (e.g. hand-written assembly like memchr / __aeabi_*) up to
        // the next function start within the same executable section.
        let starts: Vec<u64> = entry_map.keys().copied().collect();
        for (idx, &addr) in starts.iter().enumerate() {
            let mut sz = entry_map[&addr].max_size;
            if sz == 0 {
                let sec_end = out
                    .sections
                    .iter()
                    .find(|s| s.is_exec() && addr >= s.address && addr < s.address + s.size)
                    .map(|s| s.address + s.size);
                let next_start = starts.get(idx + 1).copied();
                let bound = match (next_start, sec_end) {
                    (Some(n), Some(e)) => Some(n.min(e)),
                    (Some(n), None) => Some(n),
                    (None, Some(e)) => Some(e),
                    (None, None) => None,
                };
                if let Some(b) = bound.filter(|&b| b > addr) {
                    // Cap gap-fill at 4 KiB to avoid swallowing trailing literal/vector padding.
                    sz = (b - addr).min(4096);
                }
            }
            let acc = &entry_map[&addr];
            out.func_entries.push(FuncSymbolEntry {
                entry: addr,
                size: sz,
                primary_name: acc.primary.clone(),
                aliases: acc.aliases.iter().cloned().collect(),
                is_weak: acc.all_weak,
            });
        }

        out.all_names = all_names_set.into_iter().collect();
        out.funcs.sort_by_key(|f| (f.0, std::cmp::Reverse(f.1)));
        out.funcs.dedup_by_key(|f| f.0);
        out
    }

    /// Inject an untyped address label. Preserve the low bit (data labels can be unaligned).
    pub fn insert(&mut self, name: String, addr: u64, size: u64) {
        if let Err(index) = self.all_names.binary_search(&name) {
            self.all_names.insert(index, name.clone());
        }
        self.by_name.insert(
            name.clone(),
            SymbolInfo {
                name,
                address: addr,
                size,
                is_func: false,
            },
        );
    }

    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    pub fn get(&self, name: &str) -> Option<&SymbolInfo> {
        self.by_name.get(name)
    }

    pub fn address_of(&self, name: &str) -> Option<u64> {
        self.by_name.get(name).map(|s| s.address)
    }

    /// Resolve `"0x..."`, decimal number, `"symbol"`, or `"symbol+offset"` / `"symbol-offset"`.
    pub fn resolve(&self, expr: &str) -> Result<u64, String> {
        let s = expr.trim();
        if s.is_empty() {
            return Err("empty address expression".into());
        }
        if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
            return u64::from_str_radix(hex, 16)
                .map_err(|e| format!("invalid hex address {s:?}: {e}"));
        }
        if s.chars().all(|c| c.is_ascii_digit()) {
            return s
                .parse::<u64>()
                .map_err(|e| format!("invalid address {s:?}: {e}"));
        }
        if let Some((base, off)) = s.split_once('+') {
            let a = self.resolve(base.trim())?;
            let d = parse_u64(off.trim())?;
            return a
                .checked_add(d)
                .ok_or_else(|| format!("address overflow in {s:?}"));
        }
        if let Some((base, off)) = s.rsplit_once('-') {
            if !base.is_empty() {
                if let Ok(d) = parse_u64(off.trim()) {
                    let a = self.resolve(base.trim())?;
                    return a
                        .checked_sub(d)
                        .ok_or_else(|| format!("address underflow in {s:?}"));
                }
            }
        }
        self.by_name
            .get(s)
            .map(|sym| sym.address)
            .ok_or_else(|| format!("unknown symbol {s:?}"))
    }

    /// Resolve a symbol to `(addr, remaining_size_if_known)` for buffer-bounds checks.
    pub fn resolve_with_room(&self, expr: &str) -> Result<(u64, Option<u64>), String> {
        let s = expr.trim();
        if let Some((base, off)) = s.split_once('+') {
            let d = parse_u64(off.trim())?;
            if let Some(sym) = self.by_name.get(base.trim()) {
                let room = (sym.size > 0).then(|| sym.size.saturating_sub(d));
                return Ok((sym.address.wrapping_add(d), room));
            }
        }
        if let Some(sym) = self.by_name.get(s) {
            let room = (sym.size > 0).then_some(sym.size);
            return Ok((sym.address, room));
        }
        Ok((self.resolve(s)?, None))
    }

    /// All `STT_FUNC` entry addresses (with Thumb bit cleared) and names.
    pub fn functions(&self) -> &[(u64, u64, String)] {
        &self.funcs
    }

    /// Complete deduplicated function entries including weak symbols and size-0 assembly functions.
    pub fn function_entries(&self) -> &[FuncSymbolEntry] {
        &self.func_entries
    }

    /// Parsed ELF section headers.
    pub fn sections(&self) -> &[ElfSection] {
        &self.sections
    }

    pub fn section_by_name(&self, name: &str) -> Option<&ElfSection> {
        self.sections.iter().find(|s| s.name == name)
    }

    /// All non-mapping symbol names (for anti-leakage scanning).
    pub fn all_symbol_names(&self) -> &[String] {
        &self.all_names
    }

    /// All parsed and injected symbols (functions, globals, and `--sym` labels).
    pub fn all_symbols(&self) -> impl Iterator<Item = &SymbolInfo> {
        self.by_name.values()
    }

    /// Best-effort function name (or `0x...`) for a code address.
    pub fn func_at(&self, addr: u64) -> String {
        let a = addr & !1;
        let idx = self.func_entries.partition_point(|f| f.entry <= a);
        if idx > 0 {
            let f = &self.func_entries[idx - 1];
            if a == f.entry || (f.size > 0 && a < f.entry + f.size) {
                return f.primary_name.clone();
            }
        }
        format!("0x{a:08x}")
    }

    /// Read-only `.rodata*` section `(vaddr, size)` ranges.
    pub fn rodata_ranges(&self) -> Vec<(u64, u64)> {
        self.sections
            .iter()
            .filter(|s| {
                s.is_alloc()
                    && s.sh_type == ElfSection::SHT_PROGBITS
                    && (s.name == ".rodata" || s.name.starts_with(".rodata."))
            })
            .map(|s| (s.address, s.size))
            .collect()
    }

    /// ELF `.data` and `.bss` address bounds if present: `(data_range, bss_range)`.
    #[allow(clippy::type_complexity)]
    pub fn data_bss_ranges(&self) -> (Option<(u64, u64)>, Option<(u64, u64)>) {
        let data = self
            .section_by_name(".data")
            .filter(|s| s.is_alloc())
            .map(|s| (s.address, s.address + s.size));
        let bss = self
            .section_by_name(".bss")
            .filter(|s| s.is_alloc())
            .map(|s| (s.address, s.address + s.size));
        (data, bss)
    }

    /// Free RAM scratch range inferred from linker symbols (`end` / `_ebss` / `_end`) up to `ram_end`.
    pub fn free_ram_start(&self) -> Option<u64> {
        for name in ["_end", "end", "_ebss", "__bss_end__"] {
            if let Some(sym) = self.by_name.get(name) {
                if sym.address != 0 {
                    return Some((sym.address + 7) & !7);
                }
            }
        }
        None
    }
}

pub fn parse_u64(s: &str) -> Result<u64, String> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).map_err(|e| format!("invalid hex {s:?}: {e}"))
    } else {
        s.parse::<u64>()
            .map_err(|e| format!("invalid integer {s:?}: {e}"))
    }
}
