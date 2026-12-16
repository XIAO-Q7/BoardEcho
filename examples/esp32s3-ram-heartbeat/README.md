# ESP32-S3 — RAM-ELF Long-run Heartbeat

Select **ESP32-S3 → Built-in demo → RAM-ELF Long-run Heartbeat** in the web workbench and click **Run**. The bundled Xtensa ELF and circuit need neither a compiler nor a boot ROM. For the local bridge, use this example directory as the workspace.

- Green **LED1** (GPIO2) toggles every 80 million CPU cycles. It takes two toggles for one blink.
- Hold **BTN** (active-low GPIO0) to light cyan **LED2** (GPIO5). The firmware samples once per 160,000 cycles.
- **UART → usb_serial** shows `[S3] uptime=10s BTN=up` and subsequent reports. The label is a firmware counter, not an independent measure of virtual time.

This single-core RAM example does not change the clock. It advances a wrapping CCOUNT deadline by 160,000 cycles per tick. A report takes 1,000 ticks. In the browser's default 40 MHz download mode, that is **four simulated seconds** per report. In 160 MHz direct RAM mode it is **one simulated second**. The program services the watchdogs as it runs. A busy or detached USB host may miss a report.

## Measuring speed

Use the same boot mode in each run. Choose **1×** to check pacing or **Max** to measure throughput. In a foreground tab, divide the increase in Virtual time by elapsed wall time over a fixed window. Record the startup cost separately. This is a lightweight GPIO and console workload, not a general performance score.

## Rebuild

With `xtensa-esp32s3-elf-gcc` on PATH, run `make` here, or `make CC=/path/to/xtensa-esp32s3-elf-gcc`. To update the built-in copy after editing, run `./examples/build-all.sh` from the repository root with both cross-compilers installed, then rebuild the web app. Keep `../common` beside this directory for the shared RAM startup, linker script and register definitions.
