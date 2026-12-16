//! Co-compile adjacent, already hot LX7 instructions instead of recompiling
//! the cache. The original blocks (including LOOP edges, hooks, fuel and exit
//! checks) remain intact. No code pointers or observations outlive the VM.
use super::*;
use icicle_vm::cpu::{
    lifter::{BlockExit, Target},
    BlockKey,
};

const MAX_ENTRIES: usize = 12;
const MAX_BLOCKS: usize = 32;
const MAX_OPS: usize = 160;

struct Site {
    group: BlockGroup,
    end: u64,
    falls_through: bool,
    ops: usize,
}

/// Only the common one-instruction groups. In particular a JX may be
/// followed by a disconnected LOOP epilogue with a *constant* successor.
/// Never follow that edge: walk only blocks reachable from the entry.
fn site(vm: &Vm, key: BlockKey, pc: u64) -> Option<Site> {
    if pc >> 12 != key.vaddr >> 12 || vm.jit.entry_points.contains_key(&pc) {
        return None;
    }
    if pc != key.vaddr {
        let threshold = vm.jit_hot_threshold;
        if vm.jit_heat(pc) < threshold - threshold / 16 {
            return None;
        }
    }
    let group = *vm.code.map.get(&BlockKey { vaddr: pc, ..key })?;
    if group.range().len() > MAX_BLOCKS {
        return None;
    }
    let members = &vm.code.blocks[group.range()];
    let mut ops = 0;
    for (i, b) in members.iter().enumerate() {
        ops += b.pcode.instructions.len();
        if ops > MAX_OPS || b.has_breakpoint() || b.entry != (i == 0).then_some(pc) {
            return None;
        }
    }
    let mut markers = members.iter().flat_map(|b| b.instructions());
    let (addr, len) = markers.next()?;
    if addr != pc || !(2..=3).contains(&len) || markers.next().is_some() {
        return None;
    }
    let end = addr.checked_add(len)?;
    if (end - 1) >> 12 != pc >> 12 {
        return None;
    }
    let mut falls_through = false;
    let mut pending = vec![group.blocks.0];
    let mut visited = 0u32;
    while let Some(id) = pending.pop() {
        let bit = 1u32 << (id - group.blocks.0);
        if visited & bit != 0 {
            continue;
        }
        visited |= bit;
        let exit = vm.code.blocks[id].exit;
        let (first, other) = match exit {
            BlockExit::Jump { target } => (target, None),
            BlockExit::Branch {
                target,
                fallthrough,
                ..
            } => (target, Some(fallthrough)),
            _ => return None,
        };
        for edge in [Some(first), other].into_iter().flatten() {
            match edge {
                Target::Internal(i) if group.range().contains(&i) => pending.push(i),
                Target::External(Value::Const(to, _)) => falls_through |= to == end,
                Target::External(_) => (),
                _ => return None,
            }
        }
    }
    Some(Site {
        group,
        end,
        falls_through,
        ops,
    })
}

/// A budget cut can make the middle of a sequence reach the threshold
/// first. Grow in both directions, requiring a real edge at every join.
pub(super) fn extend(vm: &Vm, key: BlockKey, blocks: &mut Vec<usize>) {
    let Some(seed) = site(vm, key, key.vaddr) else {
        return;
    };
    let mut ops = seed.ops;
    let mut start = key.vaddr;
    let mut next = seed.falls_through.then_some(seed.end);
    for _ in 1..MAX_ENTRIES {
        let left = [2, 3].into_iter().find_map(|size| {
            let pc = start.checked_sub(size)?;
            let prev = site(vm, key, pc)?;
            (prev.falls_through && prev.end == start).then_some((pc, prev))
        });
        let candidate = if let Some((pc, prev)) = left {
            start = pc;
            prev
        } else if let Some(right) = next.and_then(|pc| site(vm, key, pc)) {
            next = right.falls_through.then_some(right.end);
            right
        } else {
            break;
        };
        ops += candidate.ops;
        let range = candidate.group.range();
        if ops > MAX_OPS || blocks.len() + range.len() > MAX_BLOCKS {
            break;
        }
        blocks.extend(range);
    }
}
