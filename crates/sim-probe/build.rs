//! Build Berkeley SoftFloat 3e (BSD-3-Clause) with the ARM VFPv2 specialisation (ARM NaN
//! propagation, ARM saturation values for float->int) plus a small shim for its global state.
//! Source: tools/softfloat-3 (github.com/ucb-bar/berkeley-softfloat-3, pinned commit in README).
use std::path::PathBuf;

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/softfloat-3");
    println!("cargo:rerun-if-changed={}", root.join("source").display());
    let src = root.join("source");
    let spec = src.join("ARM-VFPv2");
    let plat = root.join("build/Linux-x86_64-GCC");
    let mut b = cc::Build::new();
    b.include(&plat).include(&spec).include(src.join("include"));
    for (k, v) in [
        ("SOFTFLOAT_FAST_INT64", None),
        ("SOFTFLOAT_ROUND_ODD", None),
        ("INLINE_LEVEL", Some("5")),
        ("SOFTFLOAT_FAST_DIV32TO16", None),
        ("SOFTFLOAT_FAST_DIV64TO32", None),
        ("THREAD_LOCAL", Some("_Thread_local")),
    ] {
        b.define(k, v);
    }
    b.opt_level(2).warnings(false);
    // Use exactly the object list of the official Makefile (the source directory also contains
    // variants for non-FAST_INT64 builds that must not be compiled together).
    let mk = std::fs::read_to_string(plat.join("Makefile")).expect("softfloat Makefile");
    let lists: Vec<&str> = vec!["OBJS_PRIMITIVES", "OBJS_SPECIALIZE", "OBJS_OTHERS"];
    let wasm = std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32");
    let mut n = 0;
    for list in lists {
        let start = mk.find(&format!("{list} =")).expect("object list");
        let body = &mk[start..];
        let end = body.find("\n\n").unwrap_or(body.len());
        for tok in body[..end].split_whitespace() {
            if let Some(name) = tok.strip_suffix("$(OBJ)") {
                let dir = if list == "OBJS_SPECIALIZE" {
                    &spec
                } else {
                    &src
                };
                let p = dir.join(format!("{name}.c"));
                if wasm && name.to_ascii_lowercase().contains("bf16") {
                    continue;
                }
                if !p.exists() {
                    // Upstream lists bf16 NaN helpers that only exist for the 8086 variants.
                    println!("cargo:warning=softfloat: skip {name} (not in ARM-VFPv2)");
                    continue;
                }
                b.file(p);
                n += 1;
            }
        }
    }
    b.file("csrc/sf_shim.c");
    b.file("csrc/xt_sf_shim.c");
    println!("cargo:rerun-if-changed=csrc/xt_sf_shim.c");
    b.compile("softfloat");
    println!("cargo:rerun-if-changed=csrc/sf_shim.c");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:warning=softfloat: {n} source files");
}
