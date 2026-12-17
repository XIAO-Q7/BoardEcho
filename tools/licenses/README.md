# Third-party licence sources

`Rust-runtime.txt` concatenates Rust's LICENSE-MIT, LICENSE-APACHE, COPYRIGHT and library/compiler-builtins/LICENSE.txt. The originals match across the audited [Rust 1.99.1](https://github.com/rust-lang/rust/tree/58cf8f9c35b355199727627d07ae34a4e2846d67) and [Rust 1.100.1](https://github.com/rust-lang/rust/tree/20ddd01716a87c0fcf06ae4752d85a4abc15bcdf) trees. Each engine build also takes `share/doc/rust/COPYRIGHT-library.html` from its own rustc sysroot, served as plain text, not executable HTML.

`WASI-runtime.txt` contains the upstream notices for the [SDK 33](https://github.com/WebAssembly/wasi-libc/tree/161b3195fc2558d2b1ba3eb9ffae3b2b47407623) and [SDK 34](https://github.com/WebAssembly/wasi-libc/tree/2e6fb9d8ee0cdf9e431fbcabe8af3115de000a13) wasi-libc revisions used by these Rust builds. Both musl COPYRIGHT versions are included. The other recorded licence texts match. Check the Rust distribution's `dist-various-2/Dockerfile` and the corresponding wasi-sdk `src/wasi-libc` revision on upgrades. This conservative collection is not a list of linked symbols.

These texts belong to the projects below, not to BoardEcho. They supplement the per-package files. The versions are pinned by Cargo.lock, package-lock.json and tools/dependencies.lock.json. Check licence changes before updating a pin.

| Local text | Original and scope |
| --- | --- |
| Ghidra-LICENSE.txt, Ghidra-NOTICE.txt | [Ghidra 918acd7](https://github.com/NationalSecurityAgency/ghidra/tree/918acd744d17e3b95fbde44ec6ab3e59b6dbd45f) — upstream material in the ARM and Xtensa patches. See the root NOTICE. |
| Icicle-MIT.txt | [Icicle 638508b](https://github.com/icicle-emu/icicle-emu/blob/638508b72f480f9be6fe2e267ef09de8f1541f9a/LICENCE-MIT) — MIT option for the Icicle patches. |
| wasmi.txt | [Wasmi 2.0.6](https://github.com/wasmi-labs/wasmi/blob/73043945031ca07ab283bcad9d0d45c0c01cb4c7/LICENSE-APACHE) — Apache-2.0 option, including the collections, core and IR crates. |
| wasm-tools.txt | [wasmparser 0.228.0](https://github.com/bytecodealliance/wasm-tools/blob/e66235859a6ec0502bf6f9dcc358953eda4cafcc/LICENSE-APACHE) — Apache-2.0 option. |
| wasmtime.txt | [Wasmtime 42.0.2 / Cranelift 0.129.2](https://github.com/bytecodealliance/wasmtime/blob/403f9929d4e13ed87c76471d4f4bc8d381c876eb/LICENSE) and [34.0.2](https://github.com/bytecodealliance/wasmtime/blob/ed0d2fec1990469bff2b0346a3ba929f77a663bd/LICENSE) — same text, Apache-2.0 WITH LLVM-exception. |

See [QEMU and OpenCores source boundaries](QEMU-OpenCores.md) for the OpenETH BSD notice and file-level comparisons that distinguish model reuse from interface and behavior references.

The web application also carries the [Marked 14.0.0 licence](https://github.com/markedjs/marked/blob/v14.0.0/LICENSE.md), [DOMPurify 3.4.15](https://github.com/cure53/DOMPurify/tree/3.4.15) attribution and the exact `monaco-editor` third-party notices. Verify embedded versions and update static notices before upgrading Monaco. The CLA paragraph in Marked's upstream text concerns Marked contributions only.
