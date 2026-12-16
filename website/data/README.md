# BoardEcho public compatibility data

`catalog.mjs` renders the hardware inventory and the historical test notes in `records.mjs`. A model row lists only the named interfaces, not every register, mode or product in a family. Historical evidence belongs to its stated configuration, not necessarily the demo binaries in the current build. Do not publish raw bench exports, user firmware or private links here.

`sample-report.json` is an observation of the bundled images, not a list of expectations. Regenerate from the product root after building the kernel and assets with `node tools/measure-samples.mjs`. Review changed or failed rows before committing. The site checks the archived image hashes and engine version before using these results. Re-run the observations for any change of engine, recipe, or sample; never silently update a passing claim by editing a hash.
