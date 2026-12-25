# Changelog

All notable changes to **Drawplate for Snapmaker U1** are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.0] - 2026-12-25

### Changed

- `docs/accuracy.md`: one measurement on a sealed set of 544 test files (seed `exam-v5-20261225`), right on 495 of 512 counted (96.68%). All 140 planted defects were found; 355 of 372 healthy slices passed, with 32 unclear files left out. Sensitivity measured on 96 files.
- `drawplate-3mf` & `drawplate-wasm`: WebAssembly `convert`, `plate_split`, and `claim_u1_printer` now strip incompatible fixed-mm `*_line_width` settings (preserving `"0"` and `"%"` relative widths) so foreign `0.4 mm` `.3mf` projects convert and split cleanly for `0.6 mm` U1 profiles while CLI `convert` keeps strict dual-nozzle fixed-width validation.

### Fixed

- `drawplate-u1-core`: fixed spiral vase-mode `PRINTS_IN_AIR` same-turn height masking (`footing.rs`, caught by `exam-v4-20261225`), preserved `M221` flow factor and `M82` per-head extrusion origins across `T<head>` switches (`finish_the_part`), bounded triangle-slice/BVH/visual-sheet mesh indexing against OOB and non-finite inputs, enforced `SET_GCODE_OFFSET MOVE=1` Z-homing checks and `ACTIVATE_EXTRUDER` / `PICK_EXTRUDER` swap-state parity, handled UTF-8 BOMs and print-by-object Layer-1 step-downs, and hardened `BlackBox` connection-gap and back-to-back print lifecycle tracking.
- `drawplate-3mf`, `drawplate-cli`, & `drawplate-wasm`: canonicalized case-insensitive `3D/3dmodel.model` and `Metadata/*` ZIP entries while rejecting unsafe relative paths and LFH/CD mismatches, stripped unreferenced `<vertex>` nodes and preserved sub-bed painted/mesh Z extents in `fit-check`, bounded line reading and `,`/`;` list parsing, cleared stale filament overrides on `--polymers` swaps in `split`, hardened `pair-orca` path/account resolution, and enforced finite-float and mesh-size caps in `buildMultibody3mf`.

## [0.2.1] - 2026-12-25

### Added

- Pre-packaged `drawplate-cockpit.tar.gz` (macOS/Linux) and `drawplate-cockpit.zip` (Windows) release archives (`scripts/package-cockpit.mjs`) containing the zero-dependency Cockpit server and compiled WebAssembly workbench (`web/dist`), verified on Node 20.11+ and Windows PowerShell 5.1 (`Expand-Archive`).
- Zero-build `/watch#connect` OS switcher (`Mac | Windows | Linux`) with version-pinned commands that upgrade in place when a newer release command is run, browser OS preselection, hidden PIN prompts that do not leak to shell history or parent shells, and direct `"On your phone:"` LAN URLs printed at server startup when `--host 0.0.0.0` is used.
- `drawplate_fit_check` (`cockpit/cli-tools.mjs` & `cockpit/mcp.mjs`): exposes path-vs-mesh `.gcode.3mf` fit checking as the eighth assistant MCP file tool.

### Changed

- `cockpit/server.mjs`: enforces an 8-character minimum PIN when binding a non-loopback `--host`, prints each detected LAN IPv4 `/watch` address alongside `http://127.0.0.1:<port>/watch`, streams static assets with RFC 9110 `Range` end clamping, and rejects cross-origin `POST /auth` requests with `403` before counting PIN lockout attempts.
- `cockpit/cli-tools.mjs`: falls back to a pre-built `drawplate` / `drawplate.exe` binary unpacked beside `cockpit/` when `target/` is absent.
- `cockpit/zip.mjs`, `cockpit/orca-slicing.mjs`, `cockpit/u1-camera.mjs`, and `web/dist/package.json`: added Node 20.0+ CRC-32 fallback and explicit ES-module marker so unpacked bundles run cleanly across Node 20.0+ and 22+.

### Fixed

- `cockpit/sentinel.mjs`: opens a tracked run even when a new print is first observed in `paused` state within the idle polling window, latching immediate toolhead-detach faults (`0002-0523-*-0046`) so a resumed run cannot mint a false `VERIFIED` seal.
- `cockpit/orca-bridge.mjs`: resolves active signed-in and signed-out Snapmaker Orca accounts from `Snapmaker_Orca.conf` (`app.preset_folder`), enforces Windows `.exe`/`.cmd`/`.bat` executable checks, and searches `PATH` for bare `DRAWPLATE_BIN` commands.
- `cockpit/u1-camera.mjs`: normalizes DNS and IP printer targets to a canonical `<ip>:<port>` webcam lock with atomic stale-lock takeover, preventing double-streaming when two local cockpits target the same U1 under different host spellings without colliding across separate U1 printers.
- `web/`: stops the `HeroPlate` shadow animation loop once the prime-tower move finishes, keeps `ToolpathViewport` 3D fault pins and behind-camera callout tweens synchronized, keys `BedMeshPanel` placement offsets to the active part and mesh, aligns `/developers` heated-core overflow verdicts with Studio and Watch, and differentiates synthetic demo bays from captured real U1 hardware facts.

## [0.2.0] - 2026-12-24

### Added

- `drawplate fit-check` (`drawplate.fit-check/v1`, exit codes `0`/`1`/`2`/`3`): compares sliced G-code paths against a 3MF mesh before printing to flag narrowed or closed openings (`OPENING_TIGHT`), overfilled thin walls (`THIN_WALL_OVERFILLED`), lost geometry or painted details (`DETAIL_LOST`), and brim laid inside openings (`BRIM_IN_OPENING`). Software-proven path-vs-mesh check only, not physically print-tested, and does not claim physical print fit.

### Changed

- `docs/accuracy.md`: one measurement on a sealed set of 544 test files (seed `exam-v3-20261224`), right on 501 of 511 counted (98.04%). All 140 planted defects were found; 361 of 371 healthy slices passed, with 33 unclear files left out. Sensitivity measured on 96 files.

### Fixed

- `drawplate pair-orca`: resolves the active signed-in Snapmaker Orca cloud-account profile (`preset_folder` in `Snapmaker_Orca.conf`) so presets install into and verify against the active user folder instead of assuming `default`.

## [0.1.2] - 2026-12-24

### Added

- The front page opens on a real plate: our own fit gauge, with its prime tower 14.8 mm outside the probed area, and the same plate
  with the tower moved in. The moved copy has not been printed.
- That slice is a built-in example in Studio, "Prime tower outside" (`/app?sample=fit-gauge`).
- One command that downloads the local tool on a Mac with an Apple chip and pairs it with Orca.
- A preview picture for shared links.

### Changed

- New colors and type. Graphite and cool grey, with color kept for the four heads, a problem and a pass.
- The front page keeps one idea to a section. Every limit it named is under "How we measured this".
- Studio, Watch and Developers open on the same lit plate, with the one reading that matters pinned to its spot.
- Studio shows the answer, the fix and one main button first. The per-head readings and the Orca steps follow below.
- Watch plays a demo print on the plate until a printer is connected.
- Undersides shows the measured photo large. Its table and limits are under "How we measured this".
- Developers is less than half as long. The live check runs on the plate, before and after the fix.
- Overhangs that need support from the part itself are marked in pale red instead of amber.
- The one-file offline copy is about 10.1 MB instead of about 7.7 MB, because the fit gauge is in it.

## [0.1.1] - 2026-12-24

### Fixed

- Pinned the CI lint job to Rust `1.100.1` so a new stable Rust release cannot break `cargo clippy -- -D warnings` on unchanged engine code.

## [0.1.0] - 2026-12-24

### Added

- CLI commands `surface-promise`, `swap-bill`, `passport`, `asked-vs-got`, `my-u1-fit`, `shrink` and
  `finish-part`. Finish the Part is software-proven and has not been print-tested.
- Print receipt card in the Studio and on the Watch page.
- The overview page says what Drawplate adds to Snapmaker Orca, shows the measured numbers and links to three repairs. The
  developers page lists both logged U1 prints, with what their logs could not show.
- The card for a moved prime tower draws what your model prints on layer 1, and marks the outline from the file as an outline.
- `scripts/build-offline.mjs` packs the built web app into one HTML file that works without a network.
- Seven assistant (MCP) tools for the same file commands. None changes your file or contacts a printer: `drawplate_surface_promise`,
  `drawplate_swap_bill`, `drawplate_passport`, `drawplate_asked_vs_got`, `drawplate_my_u1_fit`,
  `drawplate_shrink` and `drawplate_finish_part`. `DRAWPLATE_CLI` names the program they run.
- `missingRows` on `drawplate_audit_run`. A run with missing readings is never `VERIFIED`.
- `advisoryCountsByCode` in reports: the full count of each note, because `advisories` is a sample.
- Notes `PA_SENT_WHILE_OFF`, `FLOW_AT_LIMIT` and `BED_HOT_FOR_LATER_MATERIAL`, which can come with a
  `PASS`, and `FLOW_LIMIT_NOT_IN_FILE` and `TOOL_HEAD_NOT_KNOWN`, which cannot.
- `/v1/verify` and `/v1/patch` say which plate of an archive was checked and which were not.
- ZIP64 packages open.
- Failure `FILAMENT_AMOUNT_MISMATCH`: the moves push out over 3% more or less filament than the slicer counted, in total or on one head.
- Failure `NOZZLE_ON_BED`: the file prints with the nozzle on the bed plate.
- Failure `PRINTS_IN_AIR`: a print starts or continues in the air, with nothing under more than a fifth of a layer, or its walls step
  further to the side on every layer.
- Failure `BLOB_ON_PART`: more than 3 mm of new filament is pushed out on one spot of the part.
- Failure `PRINTS_AFTER_JOB_END`: the file keeps printing after `CANCEL_PRINT`, `PRINT_END`, `M84` or a similar command.
- Failure `LAYER_FLOW_EXCESS`: a layer gets over 2.5 times the plastic that its own line widths and heights call for.
- Note `NO_BED_HEAT`: a sliced file never heats the bed.
- Note `STRAY_SETTING_LINE`: a setting split from its command by a line break in the start G-code. Such a file can pass. It used to be `INCOMPLETE`.
- `fixtures/gcode/stock-pla-cube-pass.gcode`, a cube sliced in Snapmaker Orca 2.4.3 that passes, so you can see both a PASS and a FAIL right away.
  Snapmaker's macro blocks in it are replaced by neutral commands.
- `drawplate receipt verify` says when a receipt for the same file was written under older rules.
- Every command accepts `--help` and `-h`.
- `split` lists every print setting it changes.
- `/v1/patch` accepts `allowFullBed` and `allowHighSwaps`, as `/v1/verify` does.
- `/v1/convert` says when a model does not fit the U1.
- The Developers page lists every printer read, and `docs/u1-wire-schema.md` lists every printer object and field the cockpit reads.
- `docs/physics.md` lists the limits of each named filament preset.
- `docs/accuracy.md`: one measurement on a sealed set of 544 test files, right on 504 of 520 counted, with the result table, hashes and scripts in `fixtures/accuracy/`.
  All 140 planted defects were found. The 16 wrong answers are false alarms on good plates with one material stacked on another. An earlier
  sealed set of 400 files without mixed materials was right on 392 of 392 counted.
- `docs/accuracy.md` also shows how small a fault can be before Drawplate sees it, from 96 more files.
- Studio can move the prime tower in a separate copy of a file that passed with a note about its tower, and checks that copy again.
  This is software-proven and not yet physically print-tested.
- `/watch` can draw your sliced file over the camera picture. It shows where the print should be and does not check it.
- `fixtures/hardware_proof/` holds the receipt of a second real print, with the predictions we got wrong.

### Changed

- **Receipts now use ruleset 5**, so the same file gets a new receipt ID. Older receipts belong to
  ruleset 4 or older and do not match a new check.
- The 3D views are Drawplate's own WebGL 2 code. Three.js is no longer used.
- The one-file offline copy is about 7.7 MB instead of about 12 MB. It needs a browser with `DecompressionStream`.
- An event stream client that takes nothing for 60 seconds is disconnected.
- The command line checks sliced archives of up to 2 GB, all plates together, and the page plates of up to 256 MB. Both
  stopped at 128 MB for each plate. A small archive with many large plates is now refused before it is unpacked.
- Files for 0.2 and 0.8 mm nozzles now read `INCOMPLETE`, "not checked", instead of `FAIL`.
- Arcs are checked in the 0.5 mm steps the U1 uses.
- A part that slips sideways mid-print fails once more than a fifth of a layer hangs beside it. Before, it took half.
- "Extra length on restart" fails when it adds more than 3% to the filament of the print.
- `split` exits 1 for a plate with no shared bed temperature and no longer puts a temperature in its name.
- `asked-vs-got` exits 2 when it could compare nothing.
- `verify` prints the first layer of each head as a plain number, and `swap-bill` says "1 head change".
- Converting through the SDK, HTTP API or MCP keeps the nozzle size the project was saved for. The
  answer says which size was used and why. A project that names mixed sizes is refused until you choose.
- `convert()` in the SDK and `window.Drawplate` needs a file, or `useShowcase: true` for the built-in
  sample. Calling it with nothing used to convert the sample.
- Rigid filament may go up to 3% over its flow limit, which covers slicer rounding. TPU gets no margin.
- A move whose start and end round to the same X and Y is judged, and reported, by the longest
  distance that text allows (1.4 thousandths of a millimetre). One such move at the end of a wall
  running exactly at its limit used to fail the whole file.
- The bed limit follows the materials that print near the bed. One that starts higher up gets a note.
- New dependency: `sha2` 0.11.3 (MIT OR Apache-2.0), with seven small helper crates under the same terms.
- Stamping or patching a `.gcode.3mf` now adds a missing checksum file, and refuses a file whose
  checksum does not match its G-code.
- Files that heat a head early instead of waiting get a note, not a cold-nozzle failure, when the
  lead time is long enough.
- A file's own flow limit counts for rigid filaments, up to Snapmaker's highest published value.
- A small detail on its own head is now a note instead of a failure.
- The note about many head changes says what they cost in plain words, and that nothing needs changing if you want them.
- Stock Snapmaker PEBA 90A, PVA and PLA Starlight slices now pass, judged by Snapmaker's own preset numbers:
  a 100 °C bed and 5 or 15 mm³/s for PEBA 90A (0.4 or 0.6 mm nozzle), up to 240 °C and a 70 °C bed for PVA,
  and 22 mm³/s for PLA Starlight on the 0.6 mm nozzle.
- `verify` checks every plate of a sliced archive. One failing plate fails the file.
- Commands that answer about one plate ask for `--plate` when an archive has several.
- `audit-run` reads `INCOMPLETE` when the log shows less than half of the filament in the file, or more than 10% over it
  plus 150 mm for each head used.
- `audit-run` and `finish-part` exit with 2, not 1, when a check could not be finished.
- `convert` keeps the project's nozzle size and refuses line widths made for another. It also prints what it
  changed, what G-code it removed and any warnings.
- `peel-test` names its files for the materials in them and refuses spools that leave no release material.
- `passport` prints its verdict first and says when a file is not a package.
- Printed reports count heads 1 to 4.
- An overflow under a material you chose also shows the file's own limit, and says why it does not count.
- A nozzle set too cool for its material is reported as too cool.
- `verify` and `swap-bill` count head changes the same way. Warm-up pickups and parking do not count.
- `/v1/patch?emit=gcode` and the assistant's patch tool give back a file only when the result passes. Otherwise they say why.
- `/v1/convert` refuses options it does not know.
- Demo data says demo on badges, the desk totem, WLED, events and the recorder.
- Each check result in the Studio has its own badge, color and icon, with one clear next step.
- Every problem has a plain name and one thing to do. Cut-off files and files for another printer are named as such.
- A project whose filaments need different beds leads to split plates.
- A successful fix shows the fixed copy at once.
- Watch names the problem in your file, and shows heads as unknown when the printer is out of reach.
- The current page and tab are filled instead of underlined, and filament limits fit a phone.
- The landing page shows the measured underside photo and says what each figure rests on.
- The front page shows the answer first and the measured proof second. It says the fixed copy passed with notes, and names the note, the same as Studio.
- Watch calls its built-in print a demo, says why a check is unfinished, and sends a faulty file to Studio.
- Developers is a third shorter on a phone, and long commands wrap.
- The preview shows the whole plate.
- When filament is pushed too fast, the Orca steps sit higher and nothing is said twice.
- Clearer wording for four of the newer checks, and commas instead of dots, also in the copied print summary.
- The README starts with a three-command try-out and says what is measured on a U1, what is only reported and what is not done.
- The licence notice says which sample files had Snapmaker's macros replaced. The truth gate fails if one holds a vendor macro name.
- Undersides says "image texture", not "rougher".
- Developers says the easy-peel print is reported from one live print, and the archived slice has no green `PASS`.

### Fixed

- Sliced `.gcode.3mf` files with several filaments are checked against each head's own flow limit, read from the archive when the
  G-code leaves it out. The command line, the web app, the SDK and the cockpit give the same answer.
- TPU printed exactly at its flow limit no longer fails over a rounded feed rate.
- TPU printed exactly at its flow limit no longer fails on the prime tower's shortest corner steps, whose positions are rounded twice.
- Orca's "Extra length on restart" no longer fails as a flow overflow. The value set on the filament counts too, not only the printer's.
- Spiral vase files no longer fail over their layer count.
- Scarf seams no longer fail as a travel through the part.
- A raft or support gap wider than usual, up to 0.6 mm, no longer reads as printing in the air.
- `M221` in the file's own start G-code no longer fails as a filament mismatch, and the message for any other `M221` names its line.
- A prime tower that runs through the part is found even when the file does not label the tower.
- A typed PEBA gets the stock PEBA 90A limit when the file was sliced with it.
- The file `finish-part` writes names the spools you loaded, so checking it again agrees.
- `split` removes Bambu-only commands from a project named for a U1, including its layer G-code, as `convert` does.
- A print too large for the page reads "Check not finished" with the command to run, instead of a file that could not be read.
- Studio no longer draws a flow limit line for a file whose nozzle size has no limits.
- A file for another printer, or one that is cut off, no longer gets a pin on the plate or a question about its filaments.
- Developers prints the convert command for the nozzle your project was saved with.
- The cockpit server and the offline packer now start when their folder is reached through a symlink, instead of exiting without a word.
- The assistant's patch tool takes the same two allow switches as verify, and the JSON patch answer says why there is no fixed file.
- `SET_PRESSURE_ADVANCE` after the stock `SM_PRINT_FLOW_CALIBRATE` line is no longer a conflict. U1
  firmware obeys only one of them. Overriding `FLOW_APPLY_CALIBRATE_K` still fails.
- A pressure advance reset after the last printed line is no longer a failure.
- `SM_PRINT_FLOW_CALIBRATE` no longer counts as undoing a pressure advance reset.
- A file that passes is no longer offered flow edits.
- Splitting a Bambu project no longer leaves Bambu commands in the plates.
- Layer heights in the preview match the file, even with a purge line or a low prime tower.
- Turning Sentinel on again during a print no longer hides an earlier problem.
- Badges and Home Assistant show Sentinel as `unavailable` when the printer cannot be reached.
- `window.Drawplate.auditRun` passes `preset` on to the engine.
- Stock PLA Silk, ASA and PLA Translucent slices no longer fail on a rounding leftover after a retraction.
- The same leftover after a wipe written in many short pieces, as at the end of a prime tower, no longer fails either.
- TPU slices no longer fail because the prime tower prints filament lengths with 4 decimals.
- Very short arcs are judged by the length of the curve.
- `audit-run` no longer says `VERIFIED` for a log that shows too little filament, time or head changes, has a long
  hole, or has another layer total or head order than the file.
- `finish-part` no longer refuses a PLA and PETG resume over the first-layer bed rule, and checks each head
  against the spool loaded on it.
- `asked-vs-got`, `swap-bill` and the other file commands exit with 2 for a file with no G-code.
- `split` says plainly when no bed temperature suits a plate.
- `my-u1-fit` fails a head map that puts two materials on one head.
- Converting a U1 project keeps its own G-code.
- "PA 0.02", "PC-look" or "flex plate" in a preset name no longer changes the material.
- The Developers page prints a convert command that runs on the file you dropped.
- A busy cockpit port or a mistyped flag gets one plain sentence, and a copy that is not built yet names the missing step.
- A broken STL is reported as a broken STL.
- The one-file offline copy builds after a plain `cargo build`.
- The judge guide gives a command and the expected output for each local step, and names the rustup requirement.
- The bundled G-code files say why they fail, and the documented peel-test command no longer overwrites the archived files.
- `SECURITY.md` lists what the browser sends to the cockpit.
- The provenance, wire schema, API and facts wording matches the files in the repo.

## [0.1.0-rc.1] - 2026-12-21

### Added

- G-code pre-flight verifier for Snapmaker U1: Klipper-style modal motion, arcs, offsets and
  state save/restore; volumetric flow limits for 10 polymers at 0.4 and 0.6 mm nozzles;
  heating, bed temperature and travel collision checks; archive, binary and comma-decimal
  rejection.
- Deterministic flight-check receipts, with a CLI command to verify them and an opt-in
  receipt stamp on passing files.
- Opt-in G-code patch proposal (feedrate clamp, `M109` wait) that is re-verified and never
  modifies the input file.
- Bambu Studio / MakerWorld `.3mf` conversion to four U1 heads, with a 6-panel X-ray PNG.
- `.stl` input (binary and ASCII) in the browser workbench, JavaScript SDK and WebAssembly API.
- Sliced `.gcode.3mf` support: list the plates and check one, in the browser workbench,
  JavaScript SDK and WebAssembly API.
- Native CLI `drawplate` with exit codes `0/1/2/3` and JSON output.
- WebAssembly bindings, a JavaScript SDK and a local browser workbench (React and Three.js).
- Cockpit server: read-only printer status, PIN lock, and a local verify/patch/convert
  HTTP API with an OpenAPI schema.
- MCP stdio server (`cockpit/mcp.mjs`) with opt-in workspace file access.
- Snapmaker Orca post-processing scripts.
- Ripcord ABCD D12 screening plate generator.
- 16-case offline proof suite and Snapmaker Orca 2.4.2 regression fixtures.
