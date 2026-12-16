//! Only the external part is interpreted. The native CPU, nets and clock stay in
//! sim-probe. As in the JS host, one registered module owns multiple local slots.
use sim_probe::parts::plugin::{self, Event, PartPluginBackend, PluginInstance, LIMIT, R};
use std::sync::{Arc, Mutex};
use wasmi::{Engine, Instance, Linker, Memory, Module, Store, WasmParams, WasmResults};

struct Vm {
    store: Store<()>,
    instance: Instance,
    memory: Memory,
}
struct Backend(Arc<Mutex<Vm>>);
struct Live {
    vm: Arc<Mutex<Vm>>,
    slot: u32,
}

pub(super) fn dispatch(kernel: &mut super::Kernel, q: &super::V) -> super::Result<super::V> {
    use super::{base64, obj, string, PartPlugin, PartPluginMeta, V};
    if string(q, "op")? != "register_wasm_part" {
        return kernel.dispatch(q, sim_probe::AccelerationConfig::transaction_fast());
    }
    let bytes = base64(string(q, "module_base64")?)?;
    let (descriptor, backend) = load(&bytes)?;
    let digest = sim_probe::adapters::json::sha256_hex(&bytes);
    let meta = PartPluginMeta::parse(&descriptor, &digest)?;
    if kernel.part_plugins.contains_key(&meta.id) || kernel.part_plugins.len() >= 256 {
        return Err("duplicate plugin or registry full".into());
    }
    let part = meta.catalog();
    kernel
        .part_plugins
        .insert(meta.id.clone(), PartPlugin::new(meta, backend));
    Ok(obj([("ok", V::Bool(true)), ("part", part)]))
}

fn load(bytes: &[u8]) -> super::Result<(String, Arc<dyn PartPluginBackend>)> {
    if bytes.len() > 8 * LIMIT {
        return Err("part exceeds 8 MiB".into());
    }
    let engine = Engine::default();
    let module = Module::new(&engine, bytes)?;
    let mut store = Store::new(&engine, ());
    let mut linker = Linker::new(&engine);
    linker.func_wrap("tb_host", "drive_digital", plugin::drive)?;
    linker.func_wrap("tb_host", "arm_timer", plugin::arm)?;
    linker.func_wrap("tb_host", "cancel_timer", plugin::cancel)?;
    linker.func_wrap("tb_host", "drive_analog", |_: u32, _: u32, _: i32| -3i32)?;
    linker.func_wrap(
        "tb_host",
        "send_serial",
        |_: u32, _: u32, _: u32, _: u32| -3i32,
    )?;
    let instance = linker.instantiate_and_start(&mut store, &module)?;
    let memory = instance
        .get_memory(&store, "memory")
        .ok_or("missing part memory")?;
    let mut vm = Vm {
        store,
        instance,
        memory,
    };
    if vm.call::<_, u32>("tb_part_wasm_abi", ())? != 1 {
        return Err("expected tb-part/1".into());
    }
    for key in [
        "create",
        "destroy",
        "reset",
        "on_digital",
        "on_analog",
        "on_serial",
        "on_timer",
        "on_input",
        "snapshot",
        "restore",
        "view_json",
    ] {
        if instance
            .get_func(&vm.store, &format!("tb_part_wasm_{key}"))
            .is_none()
        {
            return Err(format!("missing part export {key}").into());
        }
    }
    let desc = vm.output("tb_part_wasm_descriptor_json", None)?;
    if desc.is_empty() || desc.len() > 131072 {
        return Err("invalid part descriptor size".into());
    }
    Ok((
        String::from_utf8(desc)?,
        Arc::new(Backend(Arc::new(Mutex::new(vm)))),
    ))
}
impl Vm {
    fn call<P: WasmParams, T: WasmResults>(&mut self, name: &str, args: P) -> R<T> {
        self.instance
            .get_typed_func::<P, T>(&self.store, name)
            .map_err(|_| "incompatible part export")?
            .call(&mut self.store, args)
            .map_err(|_| "part execution failed")
    }
    fn scratch<T>(&mut self, len: usize, f: impl FnOnce(&mut Self, u32) -> R<T>) -> R<T> {
        if len > LIMIT {
            return Err("part span exceeds 1 MiB");
        }
        let p: u32 = self.call("tb_wasm_alloc", len.max(1) as u32)?;
        if p == 0 {
            return Err("part scratch exhausted");
        }
        let result = f(self, p);
        self.call::<_, ()>("tb_wasm_free", p)?;
        result
    }
    fn input(&mut self, bytes: &[u8], f: impl FnOnce(&mut Self, u32, u32) -> R<i32>) -> R<i32> {
        self.scratch(bytes.len(), |vm, p| {
            vm.memory
                .write(&mut vm.store, p as usize, bytes)
                .map_err(|_| "invalid part input span")?;
            f(vm, p, bytes.len() as u32)
        })
    }
    fn output(&mut self, name: &str, slot: Option<u32>) -> R<Vec<u8>> {
        self.scratch(4, |vm, used| {
            let read = |vm: &mut Self, p: u32, cap: u32| -> R<(i32, u32)> {
                vm.memory
                    .write(&mut vm.store, used as usize, &[255; 4])
                    .map_err(|_| "invalid part size span")?;
                let rc = match slot {
                    Some(h) => vm.call(name, (h, p, cap, used))?,
                    None => vm.call(name, (p, cap, used))?,
                };
                let mut b = [0; 4];
                vm.memory
                    .read(&vm.store, used as usize, &mut b)
                    .map_err(|_| "invalid part size span")?;
                Ok((rc, u32::from_le_bytes(b)))
            };
            let (rc, n) = read(vm, 0, 0)?;
            if !(0..=1).contains(&rc) {
                return Err("invalid part output size");
            }
            vm.scratch(n as usize, |vm, p| {
                if read(vm, p, n)? != (0, n) {
                    return Err("inconsistent part output");
                }
                let mut bytes = vec![0; n as usize];
                vm.memory
                    .read(&vm.store, p as usize, &mut bytes)
                    .map_err(|_| "invalid part output span")?;
                Ok(bytes)
            })
        })
    }
}
impl PartPluginBackend for Backend {
    fn create(&self, ctx: u32, bytes: &[u8]) -> R<Box<dyn PluginInstance>> {
        let slot = self
            .0
            .lock()
            .map_err(|_| "part host unavailable")?
            .input(bytes, |vm, p, n| {
                vm.call("tb_part_wasm_create", (ctx, p, n))
            })?;
        if slot <= 0 {
            return Err("sibling plugin create failed");
        }
        Ok(Box::new(Live {
            vm: self.0.clone(),
            slot: slot as u32,
        }))
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        if let Ok(mut vm) = self.vm.lock() {
            let _ = vm.call::<_, ()>("tb_part_wasm_destroy", self.slot);
        }
    }
}
impl PluginInstance for Live {
    fn event(&mut self, t: u64, e: Event) -> i32 {
        let Ok(mut vm) = self.vm.lock() else {
            return -1;
        };
        let h = self.slot;
        match e {
            Event::Reset => vm.call("tb_part_wasm_reset", (h, t)),
            Event::Digital(p, v) => vm.call("tb_part_wasm_on_digital", (h, t, p, v)),
            Event::Timer(k) => vm.call("tb_part_wasm_on_timer", (h, t, k)),
            Event::Input(b) => {
                vm.input(b, |vm, p, n| vm.call("tb_part_wasm_on_input", (h, t, p, n)))
            }
        }
        .unwrap_or(-1)
    }
    fn output(&self, view: bool) -> R<Vec<u8>> {
        self.vm.lock().map_err(|_| "part host unavailable")?.output(
            if view {
                "tb_part_wasm_view_json"
            } else {
                "tb_part_wasm_snapshot"
            },
            Some(self.slot),
        )
    }
    fn restore(&mut self, b: &[u8]) -> i32 {
        let Ok(mut vm) = self.vm.lock() else {
            return -1;
        };
        vm.input(b, |vm, p, n| {
            vm.call("tb_part_wasm_restore", (self.slot, p, n))
        })
        .unwrap_or(-1)
    }
}
