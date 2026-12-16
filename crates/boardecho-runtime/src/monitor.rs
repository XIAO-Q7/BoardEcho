//! On-demand immutable inspections shared by the browser and the native host.
use super::wire::*;
use addr2line::{gimli, Context};
use sim_probe::{harness, runtime::Runtime};

type Lines<'a> = Context<gimli::EndianSlice<'a, gimli::LittleEndian>>;

// Borrow the loaded image only during inspection. No filesystem access, no
// supplementary files and no implicit extraction of compressed sections.
fn lines<'a>(rt: &Runtime, image: &'a [u8]) -> Option<Lines<'a>> {
    let symbols = rt.symbols();
    symbols.section_by_name(".debug_line")?;
    let dwarf = gimli::Dwarf::load(|id| {
        let bytes = symbols.section_by_name(id.name()).and_then(|section| {
            let len = usize::try_from(section.size).ok()?;
            let end = section.offset.checked_add(len)?;
            image.get(section.offset..end)
        });
        Ok::<_, ()>(gimli::EndianSlice::new(
            bytes.unwrap_or_default(),
            gimli::LittleEndian,
        ))
    })
    .ok()?;
    Context::from_dwarf(dwarf).ok()
}

fn location(lines: Option<&Lines<'_>>, pc: u64) -> Option<V> {
    let loc = lines?.find_location(pc).ok()??;
    let file = loc.file?.rsplit(['/', '\\']).next()?;
    let line = loc.line.filter(|v| *v > 0)?;
    Some(obj([
        ("file", s(file.chars().take(240).collect::<String>())),
        ("line", n(line.into())),
    ]))
}

pub fn faults(rt: &Runtime, generation: u64, image: &[u8]) -> V {
    let history = rt.fault_history();
    let lines = (!history.events.is_empty())
        .then(|| lines(rt, image))
        .flatten();
    let events = history.events.iter().map(|f| {
        let pc = u64::from(f.registers.pc);
        let symbol = rt.symbols().func_at(pc);
        obj([
            ("sequence", n(f.sequence)),
            ("position", n(f.position)),
            ("seconds", V::Float(f.seconds)),
            ("cause", n(f.cause as u64)),
            ("target", n(f.target as u64)),
            ("flags", n(f.flags.into())),
            ("registers", harness::registers_to_json(&f.registers)),
            ("cfsr", n(f.cfsr.into())),
            ("hfsr", n(f.hfsr.into())),
            ("mmfar", f.mmfar.map_or(V::Null, |x| n(x.into()))),
            ("bfar", f.bfar.map_or(V::Null, |x| n(x.into()))),
            (
                "mpu_interval",
                f.mpu_interval.map_or(V::Null, |(a, b)| array([n(a), n(b)])),
            ),
            ("symbol", s(symbol.chars().take(240).collect::<String>())),
            ("source", location(lines.as_ref(), pc).unwrap_or(V::Null)),
        ])
    });
    obj([
        ("generation", n(generation)),
        ("position", n(rt.position())),
        ("total", n(history.total)),
        (
            "dropped",
            n(history.total.saturating_sub(history.events.len() as u64)),
        ),
        ("events", array(events)),
    ])
}

pub fn serial(rt: &Runtime, generation: u64) -> V {
    let machine = rt.peripherals();
    let hz = machine.clock_hz();
    let ports = machine.uart_status().map(|(name, u, routes)| {
        let parity = match (u.cr1 >> 9) & 3 {
            2 => "E",
            3 => "O",
            _ => "N",
        };
        let width = match ((u.cr1 >> 28) & 1, (u.cr1 >> 12) & 1) {
            (0, 0) => 8,
            (0, 1) => 9,
            (1, 0) => 7,
            _ => 0,
        };
        let stop = ["1", "0.5", "2", "1.5"][((u.cr2 >> 12) & 3) as usize];
        let format = if width == 0 {
            V::Null
        } else {
            s(format!(
                "{}{}{}",
                width - i32::from(parity != "N"),
                parity,
                stop
            ))
        };
        let baud = if u.clock && u.brr != 0 && hz != 0 && u.bit_cycles != 0 {
            n((hz as f64 / u.bit_cycles as f64).round() as u64)
        } else {
            V::Null
        };
        let routes = routes.map_or(V::Null, |routes| {
            array(routes.into_iter().map(|r| {
                obj([
                    ("pin", s(r.pin)),
                    ("af", n(r.af.into())),
                    ("direction", s(if r.tx { "TX" } else { "RX" })),
                    ("level", s(format!("{:?}", r.level).to_ascii_lowercase())),
                ])
            }))
        });
        obj([
            ("component", s(name)),
            ("model", s(u.model)),
            ("clock", V::Bool(u.clock)),
            ("enabled", V::Bool(u.enabled)),
            ("te", V::Bool(u.cr1 & 8 != 0)),
            ("re", V::Bool(u.cr1 & 4 != 0)),
            ("half_duplex", V::Bool(u.cr3 & 8 != 0)),
            ("baud", baud),
            ("format", format),
            ("tx", n(u.traffic.tx)),
            ("rx", n(u.traffic.rx)),
            ("overruns", n(u.traffic.overruns)),
            ("routes", routes),
            ("status", n(u.status.into())),
            ("brr", n(u.brr.into())),
            ("cr1", n(u.cr1.into())),
            ("cr2", n(u.cr2.into())),
            ("cr3", n(u.cr3.into())),
            ("presc", n(u.presc.into())),
            ("bit_cycles", n(u.bit_cycles)),
            (
                "rx_frame_cycles",
                machine.uart_rx_period(name).map_or(V::Null, n),
            ),
        ])
    });
    obj([
        ("generation", n(generation)),
        ("position", n(machine.position())),
        ("clock_hz", n(hz)),
        ("ports", array(ports)),
    ])
}
