# Known Limitations & Honest Boundaries

Drawplate aims to be brutally honest about what it proves and what it cannot see from a sliced file alone.

## What Drawplate Does NOT Model

1. **Custom Klipper Macro Bodies (`INCOMPLETE` Verdict):**
   Drawplate inspects the G-code file, not your printer's `printer.cfg`. If a file invokes an unrecognized macro or unknown numbered G/M command, Drawplate flags `incompleteCoverage: true` (`verdict: "INCOMPLETE"`, CLI exit code `2`) rather than pretending it verified hidden motion inside that macro.
2. **Physical Spool Identity and Loaded Bay State (`SM_PRINT_AUTO_FEED`):**
   When using `--profile auto`, Drawplate reads `; filament_type =` and `; nozzle_diameter =` from slicer comments and accepts `SM_PRINT_AUTO_FEED` as a recognized U1 macro. A `PASS` covers the G-code file, not whether filament physically reached each nozzle or matches your slicer slots. In our own live U1 test, Head 3 paused for filament runout during startup while its bay reported `preload_finish` rather than `load_finish`. Confirm physical spools and loaded bay states on the printer (or in `/watch`), or pass explicit `--nozzle` and `--polymers`.
3. **Thermal Warping, Adhesion, and Filament Moisture:**
   Drawplate verifies commanded temperatures and bed-softening ceilings, not PEI plate cleanliness, wet PETG/TPU, or ambient room drafts.
4. **Junction Acceleration / Input Shaper Kinematics:**
   Volumetric flow is computed against commanded steady-state feedrate $F \cdot s_{\text{M220}}$. Very short moves may be acceleration-limited on hardware, so Drawplate's flow check is conservatively upper-bounded.
5. **External Slicer Tool-Change Parking Geometry:**
   Dock/wipe sequences inside Snapmaker U1 firmware macros (`T0..T3`, `MOVE_TO_XY_IDLE_POSITION`) are modeled using conservative Z-clearance bounds rather than full CAD collision checking of the toolchanger carriage against tall prints.
6. **Large-File Browser Preview Decimation & Finding Sample Caps:**
   The layer explorer draws with WebGL 2, or on a plain 2D canvas in a browser without it. To keep it responsive and bounded (`<= 5.04 MB` of typed-array memory), Drawplate hard-caps retained visual segments at `180,000` (prioritizing violation segments within the cap) and samples finding details at `8 per code` / `48 total` in reports and receipts while counting **100% of verified lines and violations** in `totalViolationCount`. Browser FPS is not benchmarked in CI.
7. **Read-Only Cockpit Scope:**
   Printer access is strictly read-only (zero write or control commands sent to the printer); the optional local Orca bridge writes local project files on your computer. If you want to pause, cancel, or upload G-code, use Snapmaker Orca, Mainsail, Fluidd, or the U1 touchscreen directly.
   The cockpit camera, telemetry, and flight-recorder routes have been validated against both a mock U1 (`cockpit/test/*.test.mjs`) and a live physical Snapmaker U1 (`docs/u1-wire-schema.md` + `fixtures/hardware_proof/print1_closed_loop_receipt.json`), with these remaining operational boundaries:
   - **Firmware:** offline, browser, CLI, converter and splitter tools work with any stock Snapmaker U1 and need no printer changes. Live camera (`/webcam/*`) and touchscreen (`/screen/snapshot`) capture were verified on a U1 running **Extended Firmware (`2.1.2-paxx12-25`)** and may be unavailable on unmodified stock firmware.
   - **CoreXY drift:** monitoring needs TMC2240 stepper telemetry. On `mclib` v2 hardware it is unavailable (`corexy.driftStatus: "unavailable"`), and Drawplate does not estimate it from assumed steps per mm.
   - **Sentinel seal:** `VERIFIED` needs a passing file, loaded spools that match it, a confirmed bed mesh under Layer 1, hardware counters and no alert. A gap gives `INCOMPLETE` and a failure gives `FAILED`. The spools are read once, when the print starts, so a head that is still loading then counts as not ready.
   - **Printer fields:** live U1 `filament_feed left/right` (`extruder0..3`), `filament_motion_sensor e0..3_filament`, and `extruder` telemetry schemas are confirmed against physical hardware (`docs/u1-wire-schema.md`). Future firmware revisions that rename fields fall back to unknown rather than guessing.
   - **Swap stopwatch:** times are measured by polling (from the last poll that saw the old head extruding to the first that saw the new one), so they carry `±plusMinusS` polling resolution. Swaps with a pause, error or polling gap are counted but not timed. Dock-to-dock mechanical pin timestamps are not exposed by Moonraker. On our live 0.6 mm Snapmaker U1 showdown print (`100` layers, `3,751` telemetry rows), `10` PLA/PETG swaps measured `11.3 s` median (`9.0` to `15.6 s`, `0` errors, `0` retries; recorded in historical receipt `fixtures/hardware_proof/print1_closed_loop_receipt.json`, raw telemetry rows not in repo). On Print #2, `45` swaps between the same two heads measured `8.1 s` median (`6.0` to `10.2 s`, one row every 2 s). We do not know why the two prints differ.
   - **Camera proxy:** it keeps one request to the webcam open at a time, but cannot stop other computers from opening their own. A second cockpit on the same computer shows no picture while the first uses the camera. Calm mode depends on the printer reporting channel movement.
   - **Drawing over the camera:** `/watch` can draw the sliced file you choose over the camera picture. It shows where the print should be. It does not check the print, and it never stops one.
     - The built-in camera position comes from two pictures of one U1. The two back corners of the plate are hard to see or hidden in them, so those come from a fit, and two versions of that fit differ by up to 5 pixels. If the outline of the plate is off on your printer, use **Calibrate 4 corners**.
     - The drawing appears only while a layer is printing, because only then is the plate at the height of the print. Single lines cannot be judged.
     - **Compare with empty bed** works only within 0.3 mm of the height at which the empty plate was saved, so on the first layers. A parked toolhead can still leave a mark.
     - It was built from saved pictures. It has not been tried during a live print, on a second U1, or in Safari or Firefox.
   - **Touchscreen mask:** a PNG has its top rows removed; a JPEG is not altered and relies on the viewer to mask it. The mask is a fixed percentage and does not detect where private text is.
   - **Flight recorder:** stills follow polled changes, so a very short layer can be missed (listed in `missedLayers`), and a slow camera can delay or skip stills. Nothing is recorded while the cockpit or printer connection is down.
8. **Easy-Peel Support Verification vs. Physical Print Testing:**
   The archived Orca 2.4.2 Part B fixture sets `237 °C` on Head 2 (valid under generic PETG `220–270 °C`, below the `240 °C` easy-peel release-interface preset / `240–260 °C` RFID spool tag range), and `fixtures/hardware_proof/print1_closed_loop_receipt.json` is a non-replayable historical hardware receipt. On our mixed PETG-CF + TPU plate (reported live prep; source slices not archived in repo), a corrected slice cleared the flow spike (`13.18` to `3.99 mm³/s`) and the TPU bed limit (`70` to `65 °C`), but the Layer-1 bed windows still did not overlap, so it had to be split with `drawplate split`.
   On the Part B fixture, Drawplate's post-slice `;TYPE:` G-code audit verifies zero PETG extrusion classified as model features (`0.0 mm³` model, alongside disclosed prime tower and prime/brim moves: Head 2 PETG puts `697.3 mm³` into support interface, `144.9 mm³` into the prime tower, and `181.9 mm³` into prime/brim moves). Digital verification cannot guarantee underside surface finish, hand peel effort, or prime-tower bed adhesion on every spool brand:
   - Overhangs whose supports land on printed model geometry (highlighted in pale red) can misbehave with incompatible release filaments; always inspect those regions in Snapmaker Orca's preview.
   - Multi-material PLA+PETG prime towers bond weakly between alternating layers, so Drawplate sets an `8 mm` prime-tower brim, but plate cleanliness and dry filament still matter.
   - The PLA + PETG easy-peel workflow is physically verified on a live 0.6 mm Snapmaker U1 (`web/public/media/peel-real-ab-underside.jpg`, `1.80x` lower optical pixel-contrast relief—not stylus Ra/Rz or physical peel force—`0` orange specks, historical receipt `fixtures/hardware_proof/print1_closed_loop_receipt.json`). Additional engineering polymer pairings (ABS/ASA/PA/PC) remain queued for physical peel testing.
9. **Finish the Part (`drawplate finish-part`) Has Never Been Printed:**
   It is software-proven only. The checker shows that the new G-code prints every remaining path of the original, apart from the head change or the work you agreed to leave out. It cannot see where the nozzle really stopped, whether the part moved, whether the U1 is still homed, how its macros behave at that height, or how strong the seam is. One model wrote both the planner and the checker, so it still needs an outside review and real test prints.
10. **Timed Heat-Up Rests on Two Printer Logs:**
   Some Orca profiles start heating a parked head early and never wait for it. Drawplate accepts that when enough time has passed, using a line slower than all 17 heat-ups in two public U1 logs. A weak heater or a cold room could be slower still, so the report adds a note.
11. **The File Commands Read Files Only:**
   `surface-promise` shows which plastic lies under a roof, not how well it bonds or peels. `swap-bill` times are estimates unless you pass a measured value. For Print #2, which took 96.0 minutes, it said 100.3, and the slicer's own 95.6 was closer. `my-u1-fit` checks X and Y, and cannot see moves inside firmware macros. `passport` follows our own reading of Snapmaker's public draft, which can change. `shrink` output is a software test case and must not be printed.
   `audit-run` compares a log with the file by name, size, layers, heads, filament, time and temperature settings. It cannot prove that the printer ran these exact bytes. A job the slicer times at under 10 minutes, or gives no time for, may start late in the log or have holes in it and still be `VERIFIED`. The cockpit recorder writes no bed or nozzle targets, so a wrong target shows only in raw Moonraker logs.
12. **Notes Do Not Fail a File:**
   A `PASS` can carry notes, so read them. One example is `SWAP_TRAVEL_NOT_LIFTED`: the nozzle moves at a head change without lifting first and could scratch the part, but the file still passes.
13. **More Than Four Filaments:**
   A job that uses a filament above `T3` never gets a `PASS`. You choose its head on the printer, so the file cannot show which spool it will use.
14. **Parts That Shift Sideways:**
   A part that shifts sideways in the middle of a print fails when more than a fifth of a layer ends up beside the part. On a filled 100 mm part that takes a slip of about 23 mm. If overhang wall detection is off in Orca, it takes half a layer.
15. **Other Nozzle Sizes:**
   Drawplate has limits for 0.4 and 0.6 mm nozzles only. A file for a 0.2 or 0.8 mm nozzle reads `INCOMPLETE` because it was not checked. Snapmaker Orca can still export it: the export script lets `INCOMPLETE` through with a warning.
16. **Extra Length on Restart:**
   It fails when it adds more than 3% to the filament of the whole print. On a big print with few restarts, a large value can stay under that and still leave blobs.
17. **Too Much Plastic on One Layer:**
   Drawplate compares each line with the width and height that Snapmaker Orca writes above it. A layer fails when at least 20 mm of its lines hold over 2.5 times that plastic, and at least 2 mm³ too much. In 1,624 good files no layer went over 1.10 times, which is the filament's flow ratio. In 17 test files with one layer at five times its filament, that layer read 4.69 to 5.00 times.
   - Less than that passes, unless another check catches it. With a flow ratio of 0.95, a layer has to get about 2.6 times its sliced filament before it fails. A layer at twice its filament can pass.
   - A file whose `;WIDTH:` and `;HEIGHT:` labels were removed is not judged, and neither is one from a slicer that writes them another way, such as Bambu Studio's `; LINE_WIDTH:`.
   - The prime tower, tool changes, purges and start G-code are left out. Too little plastic is not looked for here.
18. **Very Large Files:**
   The command line checks every plate of a sliced archive when all its files together unpack to at most 2 GB. For a larger one, check one plate at a time with `--plate N`. Above 128 MB the whole archive, with all its plates, may unpack to no more than 100 times its own size, and never to more than it says it holds. A small file that says it holds more is refused before any of it is unpacked, with `--plate` too. Loose `.gcode` has no such limit.
   `--stamp` writes the archive again and needs far more time and memory than the check. An archive that unpacks to more than 2 GB cannot be stamped, not even one plate of it.
   The web page opens one plate at a time and stops at 256 MB of G-code in it, packed or not. It then says "Check not finished" and gives the command to run. On a phone or an old computer memory can run out sooner. If that happens with more than 64 MB of G-code, the page says the same.
   The local server and the assistant tools take files of up to 16 MiB. Each plate may unpack to 256 MB, and the limit of 100 times holds for the whole file. The eight assistant file tools also refuse an archive whose files together unpack to more than 256 MB. Check that one on the command line.
   Measured on 24 December 2026 on one Apple silicon Mac with 10 cores, with the same program as the [sealed test set](accuracy.md). Each value is the middle one of 7 runs:

   | File | Where | Time | Peak memory |
   |---|---|---|---|
   | 50.2 MB of loose G-code, 1.76 million lines | Command line | 158.7 ms (316.3 MB/s) | 7.5 MB |
   | The same G-code in a `.gcode.3mf` | Command line | 195.2 ms (257.1 MB/s) | 16.4 MB |

   These larger files were measured on one Mac with an Apple M5, on an earlier build, and not again since. The engine and the page have changed, so your times will differ:

   | File | Where | Time | Peak memory |
   |---|---|---|---|
   | 28.5 MB archive with 161 MB of G-code, 5.7 million lines | Command line | 2.6 to 2.9 s | 197 MB |
   | The same file | Page engine in Node.js | 8.0 s | 539 MB |
   | The same file | Web page in a desktop browser | 7.6 s | not measured |
   | A test archive with 246 MB of G-code | Web page in a desktop browser | 11.9 s | not measured |
   | The same as loose `.gcode` | Web page in a desktop browser | 6.1 s | not measured |
   | A test archive with 968 MB of G-code, 34 million lines | Command line | 17 s | 1.2 GB |
   | A test archive with 15 plates of 112 MB each, 1.7 GB in all | Command line | 22 s | 149 MB |
   | A test archive with 6 plates of 112 MB each, 0.7 GB in all | Command line | 8 s | 159 MB |
   | The same with `--stamp` | Command line | 40 s | 4.6 GB |

19. **Four-Head Slices Whose Prime Tower Crosses the Edge:**
   The prime tower of an untouched stock slice for four heads can print past the printable area that the file itself declares. The edge in these files is Y = 271 mm, at the back. Up to 2.5 mm past it the file can pass, with the note `PRIME_TOWER_PAST_EDGE`. Further out, or past another side, it fails with `OUT_OF_ENVELOPE`. The travel to the tower goes further back than the tower itself and gets no such margin, so a file can still fail when its tower is less than 2.5 mm past. In the [sealed test set](accuracy.md) 3 of 18 four-head slices with one type of filament went past the back edge, by up to 1.9 mm. Drawplate failed 0 of them. In the first sealed set it was 6 of 19, and in three practice sets 16 of 80, by up to 4.3 mm. Whether this harms a real print has not been measured. Moving the prime tower a few millimetres toward the front in Snapmaker Orca should clear it. We have not tested that.
20. **Notes About What Holds the First Layer:**
   - `PRIME_TOWER_OUTSIDE_MESH` compares the tower with the box around the parts named in the file. The slicer's file does not hold the mesh itself, so Drawplate cannot say how uneven the bed is there. A file that gives the mesh its own limits, or names no parts, gets no note.
   - `MANY_SMALL_PARTS_NO_BRIM` counts the outer walls that start on Layer 1. The outline of a hole can count too, so one part with many holes may get the note. It does not measure how large each part is.
   - `RFID_FIRST_LAYER_TEMP_UNDERSHOOT` needs a loaded spool with a readable tag that names a first-layer temperature. A file checked without the printer never gets it.
21. **The One-File Offline Copy:**
   `node scripts/build-offline.mjs` packs the web app into one HTML file of about 10.1 MB. Most of it is compressed, and the browser unpacks it with its built-in `DecompressionStream`. A browser without that shows a message that it is too old. The printer link does not work in this copy.
22. **Good Stacked Plates Can Fail (Known False Alarm):**
   When one material is stacked on another, Drawplate can fail a good file. In the [sealed test set](accuracy.md#the-17-wrong-answers) this happened to 14 of 23 such plates: PETG or PETG-CF on PLA, and TPU on PETG, with `wipe_tower_filament = 1`. Snapmaker Orca 2.4.3 sends the nozzle behind the prime tower before it starts a line there, to Y = 275.2 to 288.4 mm, without printing. Drawplate allows travel only up to Y = 271 mm and says `OUT_OF_ENVELOPE`. Our U1 reports a Y range up to 335 mm, so it should be able to make that move, but we have not printed such a file.
   In 4 of the 14 the prime tower also went over a flow limit (`VOLUMETRIC_OVERFLOW`), so the travel is not the only reason. Among counted plates with two materials side by side, 31 of 34 passed; the other 3 (PLA beside TPU) failed with `VOLUMETRIC_OVERFLOW` because stock tool-change ramming pushed TPU out at 20 to 30 mm³/s on the prime tower, above the 15 mm³/s Drawplate allows.
23. **Small Faults Can Pass:**
   In [our graded test](accuracy.md#how-small-a-fault-can-be) a first layer 0.15 mm too low or 0.2 mm too high passed without a note. So did 5 mm³ of filament pushed out on one spot, and in most cases a nozzle 5 °C outside its preset's range.
24. **A Moved Prime Tower Has Never Been Printed:**
   Studio can move the prime tower in a separate copy of your file. This is software-proven and not yet physically print-tested. Two separate readers check that no part changed and that each head pushes out the same amount of filament, and the normal check runs again. Look at the copy in Snapmaker Orca's preview before you print it.
25. **Path-vs-Mesh Fit Check (`drawplate fit-check`) Does Not Promise Physical Fit:**
   `drawplate fit-check` is software-proven and not physically print-tested; it does not promise physical fit. It compares commanded plastic paths against one build item's mesh at a time and does not simulate thermal shrinkage, die swell or bulge, or physical mating fit between separate build items.
   - Spiral vase slices and prints on a raft are refused under `notChecked`.
   - Touching or overlapping separate build items, negative-volume cuts (where only brim is checked), fuzzy skin (where narrowed openings and overfilled walls are skipped), and torn or unsound mesh regions are reported under `notChecked` rather than guessed.
   - Every run also skips the first layer (except brim and painted colors), raised details under `0.3 mm` tall, single-layer steps, tapering tips, short narrowing or overfill bands under `0.5 mm` or three layers of height, walls thicker than two lines, thin walls with no opening beside them, side-open gaps wider than `12 mm`, openings wider than `60 mm`, and corners beside openings wider than `12 mm`.
