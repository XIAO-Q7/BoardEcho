//! Core memory spans go only to JS; plugin and instance handles are integers.
use super::{abi::output, *};
#[link(wasm_import_module = "tb_part_v1")]
unsafe extern "C" {
    fn tb_part_host_create(plugin: u32, ctx: u32, p: *const u8, n: u32) -> i32;
    fn tb_part_host_destroy(h: u32);
    fn tb_part_host_reset(h: u32, t: u64) -> i32;
    fn tb_part_host_on_digital(h: u32, t: u64, p: u32, v: u32) -> i32;
    fn tb_part_host_on_timer(h: u32, t: u64, k: u32) -> i32;
    fn tb_part_host_on_input(h: u32, t: u64, p: *const u8, n: u32) -> i32;
    fn tb_part_host_snapshot(h: u32, p: *mut u8, n: u32, u: *mut u32) -> i32;
    fn tb_part_host_restore(h: u32, p: *const u8, n: u32) -> i32;
    fn tb_part_host_view_json(h: u32, p: *mut u8, n: u32, u: *mut u32) -> i32;
}
pub struct WasmBackend(pub u32);
struct Live(u32);
impl PartPluginBackend for WasmBackend {
    fn create(&self, ctx: u32, b: &[u8]) -> R<Box<dyn PluginInstance>> {
        let h = unsafe { tb_part_host_create(self.0, ctx, b.as_ptr(), b.len() as u32) };
        if h <= 0 {
            Err("sibling plugin create failed")
        } else {
            Ok(Box::new(Live(h as u32)))
        }
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        unsafe { tb_part_host_destroy(self.0) }
    }
}
impl PluginInstance for Live {
    fn event(&mut self, t: u64, e: Event) -> i32 {
        unsafe {
            match e {
                Event::Reset => tb_part_host_reset(self.0, t),
                Event::Digital(p, v) => tb_part_host_on_digital(self.0, t, p, v),
                Event::Timer(k) => tb_part_host_on_timer(self.0, t, k),
                Event::Input(b) => tb_part_host_on_input(self.0, t, b.as_ptr(), b.len() as u32),
            }
        }
    }
    fn output(&self, view: bool) -> R<Vec<u8>> {
        let f = if view {
            tb_part_host_view_json
        } else {
            tb_part_host_snapshot
        };
        output(|o| unsafe { f(self.0, o.ptr, o.cap, o.used) })
    }
    fn restore(&mut self, b: &[u8]) -> i32 {
        unsafe { tb_part_host_restore(self.0, b.as_ptr(), b.len() as u32) }
    }
}
