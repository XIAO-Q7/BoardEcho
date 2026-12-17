# BoardEcho Circuit Workbench

Original code: Apache-2.0. Original documentation: CC BY 4.0. See `LICENSE.txt` and `dist/notices/LICENSING.md` inside the extension. Third-party terms are in `dist/notices`, `dist/webview/notices` and `dist/kernel/notices`.

Open a **trusted** firmware workspace in VS Code and use **BoardEcho: Open Circuit Workbench**. Select **Load firmware** or configure `boardecho.json` with a board and `firmwarePath`. A project with only `twinbench.json` keeps using that manifest. Existing circuit paths and `.tb.json` formats are preserved.

The extension runs the portable single-board WASM engine. The separate `boardecho-board` native host is available via the local bridge, not via the extension's embedded engine. Use an ELF with debug information for source-level debugging. The ARM adapter requires Cortex-Debug (`marus25.cortex-debug`). ESP32-S3 uses the C/C++ extension (`ms-vscode.cpptools`) and `xtensa-esp32s3-elf-gdb`.

Build from the repository root following the [project instructions](../../README.md). The extension is a development build; no marketplace installation or publishing is required for the repository checks.
