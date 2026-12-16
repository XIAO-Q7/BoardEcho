//! C ABI (include/tb_part_v1.h); all spans are borrowed for one call.
use super::{LIMIT, R};
use std::ffi::c_void;
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Bytes {
    pub ptr: *const u8,
    pub len: u32,
}
impl From<&[u8]> for Bytes {
    fn from(s: &[u8]) -> Self {
        Self {
            ptr: s.as_ptr(),
            len: s.len() as u32,
        }
    }
}
#[repr(C)]
pub struct Out {
    pub ptr: *mut u8,
    pub cap: u32,
    pub used: *mut u32,
}
#[repr(C)]
pub struct Port {
    pub name: Bytes,
    pub kind: u32,
    pub direction: u32,
}
pub type Instance = *mut c_void;
#[repr(C)]
pub struct Host {
    pub abi: u32,
    pub size: u32,
    pub ctx: Instance,
    pub drive_digital: extern "C" fn(Instance, u32, u32) -> i32,
    pub drive_analog: extern "C" fn(Instance, u32, i32) -> i32,
    pub send_serial: extern "C" fn(Instance, u32, Bytes) -> i32,
    pub arm_timer: extern "C" fn(Instance, u32, u64) -> i32,
    pub cancel_timer: extern "C" fn(Instance, u32) -> i32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct TbPartV1Descriptor {
    pub abi: u32,
    pub size: u32,
    pub state_version: u32,
    pub id: Bytes,
    pub params_schema_json: Bytes,
    pub ports: *const Port,
    pub port_count: u32,
    pub create: Option<unsafe extern "C" fn(*const Host, Bytes, *mut Instance) -> i32>,
    pub destroy: Option<unsafe extern "C" fn(Instance)>,
    pub reset: Option<unsafe extern "C" fn(Instance, u64) -> i32>,
    pub on_digital: Option<unsafe extern "C" fn(Instance, u64, u32, u32) -> i32>,
    pub on_analog: Option<unsafe extern "C" fn(Instance, u64, u32, i32) -> i32>,
    pub on_serial: Option<unsafe extern "C" fn(Instance, u64, u32, Bytes) -> i32>,
    pub on_timer: Option<unsafe extern "C" fn(Instance, u64, u32) -> i32>,
    pub snapshot: Option<unsafe extern "C" fn(Instance, Out) -> i32>,
    pub restore: Option<unsafe extern "C" fn(Instance, Bytes) -> i32>,
    pub view_json: Option<unsafe extern "C" fn(Instance, Out) -> i32>,
    pub on_input: Option<unsafe extern "C" fn(Instance, u64, Bytes) -> i32>,
}
pub(super) fn output(mut f: impl FnMut(Out) -> i32) -> R<Vec<u8>> {
    let mut used = 0;
    let rc = f(Out {
        ptr: std::ptr::null_mut(),
        cap: 0,
        used: &mut used,
    });
    if !(0..=1).contains(&rc) || used as usize > LIMIT {
        return Err("invalid plugin output size");
    }
    let mut buf = vec![0; used as usize];
    let cap = used;
    if f(Out {
        ptr: buf.as_mut_ptr(),
        cap,
        used: &mut used,
    }) != 0
        || used != cap
    {
        return Err("invalid plugin output");
    }
    Ok(buf)
}
