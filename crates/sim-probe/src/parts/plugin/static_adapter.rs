use super::{abi::*, *};
use crate::adapters::json::obj;
use std::{
    mem::{offset_of, size_of},
    ptr,
};
type D = TbPartV1Descriptor;
struct Backend {
    d: D,
    _owner: Arc<dyn Send + Sync>,
}
// Registration requires immutable descriptor/port storage retained by owner.
unsafe impl Send for Backend {}
unsafe impl Sync for Backend {}
pub struct StaticPartPlugin;
impl StaticPartPlugin {
    /// # Safety
    /// All referenced data and callbacks must satisfy tb-part/1 for the program lifetime.
    pub unsafe fn load(d: &'static D, sha: &str) -> Result<Arc<PartPlugin>, String> {
        unsafe { load(d, sha, Arc::new(())) }
    }
}
pub(super) unsafe fn load(
    raw: *const D,
    sha: &str,
    owner: Arc<dyn Send + Sync>,
) -> Result<Arc<PartPlugin>, String> {
    if raw.is_null() {
        return Err("null descriptor".into());
    }
    let prefix = offset_of!(D, on_input);
    let size = unsafe { (*raw).size } as usize;
    if size < prefix || unsafe { (*raw).abi } != 1 {
        return Err("incompatible descriptor prefix".into());
    }
    // Never form a reference to a full descriptor before checking the size.
    let mut d: D = unsafe { std::mem::zeroed() };
    unsafe {
        ptr::copy_nonoverlapping(
            raw.cast::<u8>(),
            (&mut d as *mut D).cast(),
            if size >= size_of::<D>() {
                size_of::<D>()
            } else {
                prefix
            },
        )
    };
    if d.create.is_none()
        || d.destroy.is_none()
        || d.reset.is_none()
        || d.snapshot.is_none()
        || d.restore.is_none()
        || d.view_json.is_none()
    {
        return Err("missing required plugin callback".into());
    }
    let string = |b: Bytes| -> Result<V, String> {
        if b.ptr.is_null() || b.len > 65536 {
            return Err("invalid descriptor span".into());
        }
        Ok(V::String(
            std::str::from_utf8(unsafe { std::slice::from_raw_parts(b.ptr, b.len as usize) })
                .map_err(|_| "invalid descriptor UTF-8")?
                .into(),
        ))
    };
    if d.port_count > 256 || (d.port_count != 0 && d.ports.is_null()) {
        return Err("invalid port table".into());
    }
    let mut ports = vec![];
    for i in 0..d.port_count {
        let p = unsafe { &*d.ports.add(i as usize) };
        ports.push(obj([
            ("name", string(p.name)?),
            ("kind", V::Uint(p.kind.into())),
            ("direction", V::Uint(p.direction.into())),
        ]));
    }
    let descriptor = obj([
        ("abi", V::Uint(1)),
        ("id", string(d.id)?),
        ("state_version", V::Uint(d.state_version.into())),
        ("params_schema_json", string(d.params_schema_json)?),
        ("ports", V::Array(ports)),
    ]);
    Ok(PartPlugin::new(
        PartPluginMeta::parse(&descriptor.to_json_string(), sha)?,
        Arc::new(Backend { d, _owner: owner }),
    ))
}
extern "C" fn digital(ctx: Instance, p: u32, v: u32) -> i32 {
    drive(ctx as usize as u32, p, v)
}
extern "C" fn analog(_: Instance, _: u32, _: i32) -> i32 {
    -3
}
extern "C" fn serial(_: Instance, _: u32, _: Bytes) -> i32 {
    -3
}
extern "C" fn timer(ctx: Instance, k: u32, t: u64) -> i32 {
    arm(ctx as usize as u32, k, t)
}
extern "C" fn stop(ctx: Instance, k: u32) -> i32 {
    cancel(ctx as usize as u32, k)
}
struct Live {
    d: D,
    ptr: Instance,
    _host: Box<Host>,
    _owner: Arc<dyn Send + Sync>,
}
// The simulator moves unique instances between workers; no simultaneous calls.
unsafe impl Send for Live {}
impl PartPluginBackend for Backend {
    fn create(&self, ctx: u32, params: &[u8]) -> R<Box<dyn PluginInstance>> {
        let host = Box::new(Host {
            abi: 1,
            size: size_of::<Host>() as u32,
            ctx: ctx as usize as Instance,
            drive_digital: digital,
            drive_analog: analog,
            send_serial: serial,
            arm_timer: timer,
            cancel_timer: stop,
        });
        let mut ptr = ptr::null_mut();
        if unsafe { self.d.create.unwrap()(&*host, params.into(), &mut ptr) } != 0 || ptr.is_null()
        {
            return Err("plugin create failed");
        }
        Ok(Box::new(Live {
            d: self.d,
            ptr,
            _host: host,
            _owner: self._owner.clone(),
        }))
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        unsafe { self.d.destroy.unwrap()(self.ptr) }
    }
}
impl PluginInstance for Live {
    fn event(&mut self, t: u64, e: Event) -> i32 {
        let p = self.ptr;
        unsafe {
            match e {
                Event::Reset => self.d.reset.unwrap()(p, t),
                Event::Digital(k, v) => self.d.on_digital.map_or(0, |f| f(p, t, k, v)),
                Event::Timer(k) => self.d.on_timer.map_or(-3, |f| f(p, t, k)),
                Event::Input(b) => self.d.on_input.map_or(-3, |f| f(p, t, b.into())),
            }
        }
    }
    fn output(&self, view: bool) -> R<Vec<u8>> {
        let f = if view {
            self.d.view_json
        } else {
            self.d.snapshot
        }
        .unwrap();
        output(|o| unsafe { f(self.ptr, o) })
    }
    fn restore(&mut self, b: &[u8]) -> i32 {
        unsafe { self.d.restore.unwrap()(self.ptr, b.into()) }
    }
}
