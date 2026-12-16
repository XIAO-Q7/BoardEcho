# Virtual Flash · single board

**Pause first.** Reset is not reload. No automatic disk writes or saving on tab close. Save explicitly before closing, applying wiring, importing a recording, switching boards or loading firmware. A fresh session never inherits storage by target name.

| Action | Result |
|---|---|
| Reset | Rebuild the current board at position zero with committed Flash. Not a CPU snapshot. |
| Export experiment → Include Flash changes | Browser, built-in STM32 only. `.tb.json` v2 with current storage, not the input recording. Embedding firmware is a separate, optional choice. Open experiment verifies the matching build, firmware and Flash in an independent worker. |
| Debug & Inspect → Flash map → Export Flash changes | Download `.tbflash.json`. Reload the identical source image and use Import Flash to restore. For ESP32-S3 use Flash boot with the original ROM, same NOR base image, profile and chip recipe. ROMs are never bundled. RAM ELF has no NOR. |
| Reflash firmware | STM32: overlay only physical ELF load spans, HEX records or BIN bytes from the currently loaded image. Other bytes, including holes in a sparse image, survive. This is a virtual programmer operation, not a guest write. An S3 NOR image covers the medium: use Factory restore instead. |
| Erase unit | Restore **one entire physical** F4 sector, U5 page or writable NOR sector to FF. Check the address; this can erase executable code. Protected units are refused. Use Factory restore to recover. |
| Factory restore | Return all Flash to the original loaded image (including pre-existing data). Does not delete saved files. |
| Reload / Apply & reload / load another file | Start with original media and new wiring or firmware. Unsaved changes are lost. |

Media replacements reset volatile state, time, inputs, and debugger context; they do not execute guest code. Stop signal capture and detach GDB first. Busy or partially staged operations must finish by running the firmware; a save does not advance the clock. Firmware writes and hardware reset requests continue through the hardware models. No RAM, PSRAM, cache, option bytes, eFuse, OTP or controller state is serialized. No power-loss modeling or new filesystem implementation is implied.

The experiment default remains v1 without Flash or binary. Input recordings describe a factory start and cannot be exported from a modified boot. Restoring a v1 recording starts from the original firmware. Use a matching kernel build for experiment files. Files with raw BIN data from the range viewer are not media documents.

## Public host API

Use `host.exportFlash({ generation, position })` and `host.applyFlash(point, change)` with the stopped snapshot and explicit user consent. Actions: `restore` with `media`, `erase` with `offset` relative to the physical base, `reflash` and `factory`. After replacement discard old points. Shared kernel operation `flash` validates the current generation and position, the target, source digest, placement and medium identity. `twinbench.flash` v1 stores only changed 4096-byte chunks, ordered and aligned, base64 encoded, plus the SHA-256 of the reconstructed **entire** medium. Chunk size is not erase granularity. The read-only SPI NOR profile cannot receive changed bytes. No per-instruction dirty tracking is needed.

**Private by default:** even if firmware embedding is off, a changed page may include code, keys or application data. These files are unencrypted. Digests detect corruption, not authorship. Trust imported firmware and media equally. The local Bridge transports media to its backend; standalone browser mode runs locally.
