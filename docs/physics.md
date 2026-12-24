# Drawplate Physics & Verification Specification

This document describes the exact mathematical and firmware rules enforced by `drawplate-u1-core` and `drawplate-3mf`.

## 1. Volumetric Flow Calculation

Drawplate uses a 1.75 mm filament area of $\pi (0.875\text{ mm})^2 \approx 2.4052819\text{ mm}^2$. For a moving segment of length $d$ at modal feed $F$ in mm/min, the effective speed includes the M220 multiplier $s$. The physical extrusion increment $\Delta E$ includes M221.

$$Q = \frac{\Delta E \, A_{1.75}}{d / ((F / 60) s)} \quad [\text{mm}^3/\text{s}]$$

Retraction debt determines where deposition begins. The depositing portion keeps the full commanded extrusion rate. Arc checks use the peak among depositing Klipper chords. The U1 cuts an arc into 0.5 mm steps (`fixtures/u1/u1_gcode_arcs_live.json`, read from a live U1), and Drawplate checks those same steps. An arc shorter than 1 mm is driven as one straight chord, so it is judged by the length of its curve. Stationary extrusion is accounted for separately, retaining the peak rate across batched small moves.

### Safe patch flow

Verification leaves the input unchanged. A move overflows when it exceeds the applicable cap, with the [rounding margin](#rounding-margin) for rigid filament, plus $0.0001$ mm³/s. For an overflow, the candidate uses the original modal feed, with M220 already accounted for in $Q$.

$$F_{\text{candidate}} = \left\lfloor F \times \frac{Q_{\text{cap}}}{Q} \times 0.95 \right\rfloor$$

The patcher proposes only positive, representable feed reductions. It replaces or appends the move's feed and restores the prior modal feed when a subsequent command needs it. For unconfirmed heat it can insert an M109 wait before filament motion on an active, unparked head with an in-range target. It does not invent a temperature. The patcher replays the resulting G-code and issues a new report and receipt. Check the resulting verdict even when edits were made. Bed, pressure advance and geometry findings still need review. MCP can save the proposal to a new workspace file on request.

### Rounding margin

Slicers round widths and lengths, so a move can land slightly over the limit it was sliced for. A moving extrusion of rigid filament up to 3% over its cap passes, and the report adds a `FLOW_AT_LIMIT` note with the real peak. TPU and PEBA get no margin. Neither do stationary extrusion and prime-tower unload pulses.

## 2. Unified 10-Polymer Table (`drawplate-contracts`)

Both the G-code verifier and the `.3mf` converter read from a single authoritative polymer specification:

| Polymer | Density (g/cm³) | 0.4 mm Flow Cap (mm³/s) | 0.6 mm Flow Cap (mm³/s) | Bed Softening Ceiling (°C) |
|---|---:|---:|---:|---:|
| PLA | 1.24 | 15.0 | 18.0 | 65 |
| PETG | 1.27 | 12.0 | 14.0 | 85 |
| PETG-CF | 1.29 | 12.0 | 14.0 | 85 |
| TPU | 1.21 | 3.5 | 4.2 | 65 |
| PEBA | 1.01 | 4.5 | 5.5 | 100 |
| ABS | 1.04 | 13.0 | 15.0 | 105 |
| ASA | 1.07 | 13.0 | 15.0 | 105 |
| PA | 1.14 | 11.0 | 13.0 | 105 |
| PC | 1.20 | 11.0 | 13.0 | 110 |
| PVA | 1.23 | 7.0 | 8.0 | 70 |

This table is what Drawplate uses when it knows the material but not a preset it recognizes. A recognized preset name has [its own limit](#named-preset-limits). A finite positive flow limit written in the file can always tighten the cap. For plain PLA, PETG, ABS, ASA, PA and PC it can also raise it, when Drawplate read the material from the file itself, the nozzle size is known and the preset is not in the named list. It can raise it up to the highest limit in Snapmaker's own standard-flow U1 profiles (Orca 2.4.3):

| Polymer | 0.4 mm highest declared limit (mm³/s) | 0.6 mm highest declared limit (mm³/s) |
|---|---:|---:|
| PLA | 22 | 22 |
| PETG | 20 | 20 |
| ABS, ASA | 15 | 18 |
| PC | 16 | 16 |
| PA | 12 | 12 |

A declared limit above that is ignored. If the file lists several filaments but gives a flow limit for the first one only, and the `.gcode.3mf` around it does not give the rest, a move above Drawplate's usual cap and below this table's value is missing evidence, not a failure. The report adds `FLOW_LIMIT_NOT_IN_FILE` and the verdict is at best `INCOMPLETE`. A limit written in the file never raises TPU, PEBA, PVA, PETG-CF or other filled or foaming grades, or a material you chose yourself. A material you typed by its plain name takes the file's preset limit only where Snapmaker publishes one preset for it: PEBA, PETG-CF, ABS, ASA and PVA. Conversion carries lower limits with the matching source filament.

Auto verification identifies each head from the filament type or a recognizable preset name. Density alone cannot identify a polymer. An active head without material identification makes coverage incomplete. Specify the loaded materials and nozzle, choose a matching preset, or export the material headers. Independent failures still take precedence. A flow cap of zero on an unidentified head means no qualified cap is available.

### Named preset limits

When the file names one of these presets, and the name fits the head's material, its limit replaces the table value. Some are higher than the table and some are lower. Spaces, hyphens, underscores, letter case and anything after `@` are ignored. Choosing one of these names yourself as a head's material gives that preset's limit. A preset name written in the file can raise a cap only when Drawplate also read the materials from the file. If you chose the material yourself, a name in the file can lower its cap but not raise it. Source: `named_preset_flow_limit` in `crates/drawplate-contracts/src/lib.rs`.

| Preset name | 0.4 mm (mm³/s) | 0.6 mm (mm³/s) |
|---|---:|---:|
| `Generic TPU 95A HF` | 10.5 | 10.5 |
| Any other `Generic TPU …`, and any TPU name containing `TPU 90A`, `TPU 85A` or `TPU 80A` | 3.2 | 3.2 |
| `TPU 95A HF`, `TPU HF` or `High Flow TPU`, on its own or after `Snapmaker` (includes Snapmaker's stock `Snapmaker TPU 95A HF`); `Generic High Flow TPU` counts too | 9 | 12 |
| `Snapmaker TPU` | 10.5 | 10.5 |
| `Snapmaker PLA Matte` | 22 | 20 |
| `Snapmaker PLA SnapSpeed`, `Snapmaker PLA Marble` | 20 | 20 |
| `Snapmaker PLA Gradient` | 18 | 20 |
| `Snapmaker PLA Rainbow` | 16 | 22 |
| `Snapmaker PLA Starlight` | 18 | 22 |
| `Snapmaker PLA Wood` | 18 | 18 |
| `Snapmaker PLA Glow` | 16 | 18 |
| `Snapmaker PLA CF` | 15 | 18 |
| `Snapmaker PLA Basic`, `Snapmaker PLA Full Spectrum` | 15 | 15 |
| `Snapmaker PLA Translucent`, `Snapmaker Support For PLA` | 12 | 12 |
| `Snapmaker PLA Silk` | 10 | 10 |
| `Snapmaker PLA Aero` | 6 | 6 |
| `Snapmaker PETG HF` | 20 | 20 |
| `Snapmaker PETG Translucent` | 10 | 16 |
| `Snapmaker PETG` | 12 | 12 |
| `Snapmaker PETG-CF` | 12 | 14 |
| `Snapmaker ABS`, `Snapmaker ASA` | 15 | 18 |
| `Snapmaker Nylon` | 12 | 12 |
| `PA-CF`, `PA6-CF`, `PA-GF` | 8 | 8 |
| `Snapmaker PVA` | 5 | 6 |
| `Snapmaker PEBA 90A` | 5 | 15 |

`PLA Starlight` and `PLA Aero` are also recognized after `Generic` or with no prefix, and `PA-CF`, `PA6-CF` and `PA-GF` after `Snapmaker` or `Generic`. Without `Snapmaker` in front, `PLA Starlight` gets 18 on both nozzles. PC has no named limits, and any other PEBA name uses 4.5 / 5.5. Any TPU name not listed here uses 3.5 / 4.2.

### Stock presets behind the PEBA, PVA and Starlight limits

These three filaments are judged by limits at least as open as Snapmaker's own U1 presets. The values were read from the preset files installed with Snapmaker Orca:

| Preset file | Nozzle (°C) | Bed (°C) | Flow (mm³/s) |
|---|---:|---:|---:|
| `Snapmaker PEBA 90A @U1 0.4 nozzle.json` | 235 | 100 | 5 |
| `Snapmaker PEBA 90A @U1 0.6 nozzle.json` | 240 | 100 | 15 |
| `Snapmaker PVA @U1 0.4 nozzle.json` | 240 | 70 | 5 |
| `Snapmaker PVA @U1 0.6 nozzle.json` | 230 | 70 | 6 |
| `Snapmaker PLA Starlight @U1 0.4 nozzle.json` | 220 | 65 | 18 |
| `Snapmaker PLA Starlight @U1 0.6 nozzle.json` | 220 | 65 | 22 |

PVA may therefore print at up to 240 °C on a bed of up to 70 °C, and PEBA on a bed of up to 100 °C. A Snapmaker PVA nozzle at 260 °C or a 90 °C bed still fails.

### Active-head bed limits

The effective bed ceiling is the lowest applicable limit among the Snapmaker U1 hardware ceiling of 100 °C, the policy ceiling and materials on heads used, selected or reported used. At 80 °C a PLA head that prints within 1 mm of the bed violates its limit even when PETG is also printing. A bed target used on Layer 1 only may reach 70 °C for PLA, as in Snapmaker's own PLA profile. A material that first prints higher up may sit over a bed up to 20 °C above its own limit, with a `BED_HOT_FOR_LATER_MATERIAL` note. Hotter than that is a failure. An idle PLA bay does not lower a PETG-only job's limit. The first-to-second-layer transition allows a drop up to 15 °C if the new target stays at least as high as the nominal material bed target minus 10 °C. Other mid-print drops of at least 10 °C before further model deposition trigger BED_TEMP_DROP.

## 3. Klipper Modal & Thermal Semantics

- **Confirmed heat (`M109` / `TEMPERATURE_WAIT`):** These waits confirm extrusion temperature. So does the first `SM_PRINT_PREEXTRUDE_FILAMENT` of a head the file lists as used, because the U1 firmware heats and waits there. A non-blocking `M104` never confirms heat by itself. On a head that has already been proven to heat, it counts once the file has kept the printer busy longer than a slow heat-up to within 15 °C of the target would take: 6 s, plus 1 s for every 8 °C. That line is slower than all 17 heat-ups in two public U1 logs. The report then carries a HEAT_TIMED_NOT_WAITED note. Extrusions and retractions require the applicable material minimum and confirmed temperature $\ge 170\text{ }^\circ\text{C}$.
- **Relative vs. absolute extrusion:** Follows Klipper `gcode_move.py` (`!abs_xyz || !abs_e` forces relative extrusion even under `M82`).
- **Coordinate offsets (`G92`, `SET_GCODE_OFFSET`, `SAVE_GCODE_STATE`, `RESTORE_GCODE_STATE`):** Shifts logical `base_pos` without teleporting physical coordinates out of the qualified U1 envelope (`X: 0.5..270.5`, `Y: 1.0..271.0`, `Z: 0.0..270.05 mm`).
- **Pressure advance** Stock Orca start G-code asks the U1 to calibrate (`SM_PRINT_FLOW_CALIBRATE`), and a filament preset can also write `SET_PRESSURE_ADVANCE`. These do not conflict. In U1 firmware 1.2.0 to 2.2.0, `extruder.py` ignores `SET_PRESSURE_ADVANCE` during a print when flow calibration is on, and `print_stats.py` skips the calibration when it is off. The setting covers the whole print, so with calibration on, a head left out of calibration keeps its saved value, not the file's.
  - `FLOW_APPLY_CALIBRATE_K` loads the saved calibration whatever that setting says. A manual override after it on the same head triggers PA_AUTHORITY_CONFLICT. None of the 38 public U1 slices we checked does this.
  - If the filament preset turns pressure advance off and the file sets it anyway, the report adds one `PA_SENT_WHILE_OFF` note. The file cannot show whether flow calibration will be on, so check that switch before printing.
  - A head reset to zero inside a wipe or prime tower must be restored by `FLOW_APPLY_CALIBRATE_K` or a positive `SET_PRESSURE_ADVANCE` before it prints again, or PA_TOWER_RESET is a failure. Timely restoration is advisory. Orca also resets the last head after its final line. Nothing prints with that value, and `PRINT_START` loads the saved calibration again, so that reset is not reported.
- **Firmware compatibility** Current U1 Klipper parses MINIMUM_CRUISE_RATIO. Drawplate keeps the command and reports an informational note for older builds.
- **Filaments above T3** The printer assigns filaments `T4` and up to a head when the print starts, so the file does not show which. Drawplate checks such a filament on a head that nothing else in the job uses. If every head is taken, its heat and flow are not checked. The report adds `TOOL_HEAD_NOT_KNOWN`. If the file sets the head itself with `SET_PRINT_EXTRUDER_MAP`, Drawplate follows that instead of adding the note, but the firmware refuses that command during a print. The verdict is never `PASS` in any of these cases.
- **First-layer hold** These rules add a note and never fail a file. `WEAK_PEI_SQUISH`: the first-layer line width is under $1.19 \times$ the nozzle size. `MANY_SMALL_PARTS_NO_BRIM`: Layer 1 starts 20 or more outer walls and `brim_type` is `no_brim`. `PRIME_TOWER_OUTSIDE_MESH`: `BED_MESH_CALIBRATE` has no limits of its own, so the printer probes the parts only, and the Layer 1 tower reaches more than 1 mm outside the box around them.
- **Prime tower past the back edge** The tower alone may reach up to 2.5 mm past Y = 271 mm, with a `PRIME_TOWER_PAST_EDGE` note. Any other printing there, a tower further out, or one past another side is `OUT_OF_ENVELOPE`.
- **Spool tag and first layer** With a tagged spool loaded, a first layer more than 5 °C cooler than the tag recommends gives the warning `RFID_FIRST_LAYER_TEMP_UNDERSHOOT`. If the file gives no first-layer temperature, the hottest printing temperature is used.
- **Required heads** When specified, each required physical head must deposit moving model geometry. Selection, stationary priming and tower paths alone do not count.

## 4. Spatial Deposited-Material Occupancy Grid

Drawplate maintains a `1120 × 1120` `f32` height map covering `[0..280 mm]²` at `0.25 mm` cell resolution (`5.0 MB` RAM). Depositing beads paint their nozzle half-width (`0.40 mm` for 0.4 mm nozzles; `0.55 mm` for 0.6 mm nozzles) conservatively across touched cells so sub-cell shifts (`0.01 mm`) never miss collisions. Every non-extruding travel and arc chord is ray-marched against this height map with bounded DDA iterations (`MAX_DDA_ITERS = 4480`).
