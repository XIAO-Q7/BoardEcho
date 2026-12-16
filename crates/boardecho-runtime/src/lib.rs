//! Public WASI reactor ABI. Input spans belong to the caller until tb_free;
//! response and RGB888 frame spans belong to the reactor until the next update.
mod board;
mod kernel;
mod monitor;
mod wire;
use kernel::{Kernel, Result};
use sim_probe::{adapters::json::parse_json, debug::gdb::GdbPacketOutcome::*};
use std::{cell::RefCell, collections::BTreeMap};
use wire::{obj, s};

// Fail closed if a workspace build accidentally unifies the native feature set.
#[cfg(target_arch = "wasm32")]
const _: () = {
    let caps = sim_probe::session::Capabilities::compiled();
    assert!(!caps.acceleration && !caps.coverage && !caps.fork_checkpoint);
};

thread_local! {
    static KERNEL:RefCell<Kernel>=RefCell::new(Kernel::default());
    static RESPONSE:RefCell<Vec<u8>>=const{RefCell::new(Vec::new())};
    static INPUTS:RefCell<BTreeMap<usize,Box<[u8]>>>=const{RefCell::new(BTreeMap::new())};
}

#[no_mangle]
pub extern "C" fn tb_alloc(len: usize) -> *mut u8 {
    if len == 0 || len > 64 * 1024 * 1024 {
        return std::ptr::null_mut();
    }
    let mut data = vec![0; len].into_boxed_slice();
    let ptr = data.as_mut_ptr();
    INPUTS.with_borrow_mut(|m| m.insert(ptr as usize, data));
    ptr
}
#[no_mangle]
pub extern "C" fn tb_free(ptr: *mut u8, len: usize) {
    INPUTS.with_borrow_mut(|m| {
        if m.get(&(ptr as usize)).is_some_and(|b| b.len() == len) {
            m.remove(&(ptr as usize));
        }
    });
}
fn with_input<T>(ptr: *const u8, len: usize, f: impl FnOnce(&[u8]) -> Result<T>) -> Result<T> {
    INPUTS.with_borrow(|m| {
        f(m.get(&(ptr as usize))
            .and_then(|b| b.get(..len))
            .ok_or("invalid request span")?)
    })
}
fn reply(msg: String) {
    RESPONSE.with_borrow_mut(|b| *b = msg.into_bytes());
}
fn finish(r: Result<i32>) -> i32 {
    r.unwrap_or_else(|e| {
        reply(obj([("error", s(e.to_string()))]).to_json_string());
        -1
    })
}
#[no_mangle]
pub extern "C" fn tb_resp_ptr() -> *const u8 {
    RESPONSE.with_borrow(|b| b.as_ptr())
}
#[no_mangle]
pub extern "C" fn tb_resp_len() -> usize {
    RESPONSE.with_borrow(|b| b.len())
}
#[no_mangle]
pub extern "C" fn tb_call(ptr: *const u8, len: usize) -> i32 {
    finish(with_input(ptr, len, |bytes| {
        let req = parse_json(std::str::from_utf8(bytes)?)?;
        let v = KERNEL.with_borrow_mut(|k| k.call(&req))?;
        reply(v.to_json_string());
        Ok(0)
    }))
}
#[no_mangle]
pub extern "C" fn tb_frame_load(ptr: *const u8, len: usize) -> i32 {
    finish(with_input(ptr, len, |bytes| {
        KERNEL.with_borrow_mut(|k| {
            let name = std::str::from_utf8(bytes)?;
            let Some(frame) = k.part_frame(name)? else {
                k.frame = None;
                return Ok(0);
            };
            if k.frame
                .as_ref()
                .is_some_and(|(n, f)| n == name && *f == frame)
            {
                return Ok(0);
            }
            k.frame = Some((name.into(), frame));
            Ok(1)
        })
    }))
}
#[no_mangle]
pub extern "C" fn tb_frame_width() -> u32 {
    KERNEL.with_borrow(|k| k.frame.as_ref().map_or(0, |(_, f)| f.width as u32))
}
#[no_mangle]
pub extern "C" fn tb_frame_height() -> u32 {
    KERNEL.with_borrow(|k| k.frame.as_ref().map_or(0, |(_, f)| f.height as u32))
}
#[no_mangle]
pub extern "C" fn tb_frame_ptr() -> *const u8 {
    KERNEL.with_borrow(|k| {
        k.frame
            .as_ref()
            .map_or(std::ptr::null(), |(_, f)| f.rgb.as_flattened().as_ptr())
    })
}
#[no_mangle]
pub extern "C" fn tb_frame_len() -> usize {
    KERNEL.with_borrow(|k| k.frame.as_ref().map_or(0, |(_, f)| f.rgb.len() * 3))
}
#[no_mangle]
pub extern "C" fn tb_gdb_packet(ptr: *const u8, len: usize) -> i32 {
    finish(with_input(ptr, len, |bytes| {
        KERNEL.with_borrow_mut(|k| {
            let outcome = if bytes.starts_with(b"X") {
                k.with_gdb(
                    |g| g.handle_packet_bytes(bytes),
                    |g| g.handle_packet_bytes(bytes),
                )?
                .map_or(NoReply, Reply)
            } else {
                let pkt = std::str::from_utf8(bytes)?;
                k.with_gdb(
                    |g| g.handle_packet_async(pkt),
                    |g| g.handle_packet_async(pkt),
                )?
            };
            Ok(match outcome {
                NoReply => 0,
                Reply(r) => {
                    reply(r);
                    1
                }
                StartedRunning => 2,
                Detached | Quit => {
                    reply(
                        if matches!(outcome, Detached) {
                            "OK"
                        } else {
                            ""
                        }
                        .into(),
                    );
                    k.detach()?;
                    3
                }
            })
        })
    }))
}
fn stop(r: Result<Option<String>>) -> i32 {
    finish(r.map(|msg| {
        msg.map_or(0, |r| {
            reply(r);
            1
        })
    }))
}
#[no_mangle]
pub extern "C" fn tb_gdb_poll(inst_budget: u32) -> i32 {
    stop(KERNEL.with_borrow_mut(|k| k.poll(inst_budget)))
}
#[no_mangle]
pub extern "C" fn tb_gdb_interrupt() -> i32 {
    stop(KERNEL.with_borrow_mut(|k| k.interrupt()))
}

/// The local process owns one reactor. Reuse the same validated commands, frame
/// cache and debugger as the browser without lending any addresses to Node.
#[cfg(all(feature = "native-host", not(target_arch = "wasm32")))]
pub fn native_request(op: u8, input: Vec<u8>) -> (i32, Vec<u8>) {
    let len = input.len();
    if op == 0 {
        return (0, b"boardecho-board/1".to_vec());
    }
    RESPONSE.with_borrow_mut(Vec::clear);
    let rc = match op {
        1 => finish((|| {
            let req = parse_json(std::str::from_utf8(&input)?)?;
            // The native process has no WASI preopen boundary. Only byte media
            // from the workbench are accepted, never client-supplied paths.
            if req.get("firmware_path").is_some()
                || ["elf", "flash", "rom"]
                    .iter()
                    .any(|key| req.get(key).and_then(|v| v.get("path")).is_some())
            {
                return Err("native board requires inline media".into());
            }
            let value = KERNEL.with_borrow_mut(|k| k.call_native(&req))?;
            reply(value.to_json_string());
            Ok(0)
        })()),
        2 | 3 => {
            let bytes = input.into_boxed_slice();
            let p = bytes.as_ptr();
            INPUTS.with_borrow_mut(|m| m.insert(p as usize, bytes));
            let result = if op == 2 {
                tb_frame_load(p, len)
            } else {
                tb_gdb_packet(p, len)
            };
            INPUTS.with_borrow_mut(|m| m.remove(&(p as usize)));
            if op == 2 && result == 1 {
                return KERNEL.with_borrow(|k| {
                    let (_, f) = k.frame.as_ref().unwrap();
                    let mut data = Vec::with_capacity(f.rgb.len() * 3 + 8);
                    data.extend((f.width as u32).to_le_bytes());
                    data.extend((f.height as u32).to_le_bytes());
                    data.extend_from_slice(f.rgb.as_flattened());
                    (1, data)
                });
            }
            result
        }
        4 if len == 4 => tb_gdb_poll(u32::from_le_bytes(input.try_into().unwrap())),
        5 if len == 0 => tb_gdb_interrupt(),
        _ => finish(Err("invalid native operation".into())),
    };
    (rc, RESPONSE.with_borrow_mut(std::mem::take))
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn tb_part_cb_drive_digital(ctx: u32, p: u32, v: u32) -> i32 {
    sim_probe::parts::plugin::drive(ctx, p, v)
}
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn tb_part_cb_arm_timer(ctx: u32, k: u32, t: u64) -> i32 {
    sim_probe::parts::plugin::arm(ctx, k, t)
}
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn tb_part_cb_cancel_timer(ctx: u32, k: u32) -> i32 {
    sim_probe::parts::plugin::cancel(ctx, k)
}
