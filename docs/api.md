# Drawplate API Reference

One Rust engine sits behind every surface below. It contains no `unsafe` code.

| Input | CLI | WASM and SDK | Browser workbench | HTTP API | MCP |
|---|---|---|---|---|---|
| `.gcode` | verify, audit-run, and the file commands in section 4 | verify, patch, audit-run | yes | verify, patch | verify, patch, audit-run, and the file tools in section 6 |
| `.3mf` project | convert, split, preview, fit-check (`--project`) | convert, split, move in XY | yes | convert | convert, move in XY, fit-check (`projectPath`) |
| `.gcode.3mf` sliced archive | verify, and the file commands in section 4 | inspect, extract and repack a plate | yes | verify, patch (`plate`) | verify, patch, audit-run (`plate`), and the file tools in section 6 |
| `.stl` (binary or ASCII) | no | convert | yes | convert (`head`, `scale`) | convert (`targetHead`, `unitScale`) |

The CLI `verify` command accepts plain-text `.gcode` and U1 `.gcode.3mf` sliced archives (other
binary or archive inputs return `verdict: "INVALID"` with `BINARY_OR_ARCHIVE_INPUT`). The browser
workbench, `/v1/verify`, `/v1/patch`, and MCP also accept U1 `.gcode.3mf` sliced archives directly.

The WASM API, SDK, HTTP API and MCP server need the WebAssembly module built first. See the
[Quick Start](../README.md#quick-start).

---

## 1. JavaScript SDK (`web/public/sdk/drawplate.js`)

A small ES module over the WebAssembly build, for browser apps served from the same site.

```js
import { verify, patch, convert, convertStl, split, move, auditRun, inspectUpload,
  inspectSliced3mf, extractSlicedPlate, repackSlicedPlate } from '/sdk/drawplate.js';

const { receipt, report } = await verify(gcodeBytes);

const { kind } = await inspectUpload(fileBytes);
// "gcode" | "project_3mf" | "sliced_3mf" | "stl_binary" | "stl_ascii" | "unknown"

if (kind === 'sliced_3mf') {
  const { plates } = await inspectSliced3mf(fileBytes);
  const { gcode } = await extractSlicedPlate(fileBytes, plates[0].entryName);
  await verify(gcode);
}
```

It also exports `version`, `sample` and `proofs`. `convert` accepts `.stl` input too, and
`convertStl` takes only that. Both accept `targetHead` (1 to 4) and `unitScale` for it.

```js
const { nozzle } = await convert(projectBytes);
// nozzle: { mm: 0.6, source: 'project' }

await convert(null, { useShowcase: true }); // the built-in sample, only when you ask for it
```

- `convert` needs a file, `useShowcase: true` or `useSupportShowcase: true`. With none of them it
  throws. So does `window.Drawplate.convert({ bytes })` on the web pages, which takes `.3mf` only.
- [The nozzle rule](#which-nozzle-a-conversion-uses) applies to both.

### Which nozzle a conversion uses

The SDK, `window.Drawplate`, `/v1/convert` and `drawplate_convert_3mf` share one rule, and answer with
`nozzle: { mm, source, warning? }`:

| `source` | When | `mm` |
|---|---|---|
| `requested` | You named a size | Yours. `warning` is set if the project was saved for the other size |
| `project` | You named none, and the project has one U1 size | The project's own, 0.4 or 0.6 |
| `assumed` | The file names no size, as with every `.stl`. `window.Drawplate` also says this for its built-in samples | 0.4, always with a `warning` |

A project that lists mixed or unknown sizes is refused until you choose 0.4 or 0.6. The CLI is
different: `drawplate convert` keeps the project's own nozzle size, and uses 0.4 mm only when the file names no
size. When the line widths are in millimetres it also refuses a `--nozzle` size the project does not have, because
it does not rescale them.

---

## 2. WebAssembly API (`drawplate-wasm`)

```js
import init, {
  verify_gcode_bytes,
  extract_gcode_preview_bytes,
  convert_and_inspect_3mf,
} from './pkg/drawplate_wasm.js';

await init();

// 1. Verify (nozzles and polymers are read from slicer headers)
const report = JSON.parse(
  verify_gcode_bytes(gcodeUint8Array, JSON.stringify({ preset: 'auto' }))
);
// report.verdict: "PASS" | "FAIL" | "INCOMPLETE" | "INVALID"

// 2. Verify and extract the toolpath in one call. A spatial check may replay the file.
const preview = extract_gcode_preview_bytes(
  gcodeUint8Array,
  JSON.stringify({ nozzleMm: 0.6, polymers: ['PLA', 'PETG', 'PLA', 'TPU'] })
);
const meta = JSON.parse(preview.metadataJson());
const receipt = JSON.parse(preview.receiptJson());
const segments = preview.takeSegments(); // Float32Array, stride 7
preview.free();

// 3. Convert a Bambu/MakerWorld .3mf to a Snapmaker U1 .3mf
const conv = convert_and_inspect_3mf(
  input3mfUint8Array,
  JSON.stringify({ nozzleMm: 0.6, preserveSourceLoadout: true, renderXray: true })
);
const convReport = JSON.parse(conv.reportJson());
const u1Bytes = conv.take3mfBytes(); // Uint8Array
const xrayPng = conv.takeXrayPng(); // Uint8Array | undefined
conv.free();
```

| Group | Exports |
|---|---|
| Upload & archive plates | `inspect_upload_kind`, `inspect_sliced_3mf`, `extract_sliced_plate`, `repack_sliced_plate`, `sanitize_project_3mf` |
| Verification | `verify_gcode_bytes`, `verify_gcode_json`, `verify_gcode_receipt_json`, `extract_gcode_preview_bytes`, `suggest_safe_gcode_patch_json` |
| Conversion & Splitting | `convert_and_inspect_3mf`, `analyze_and_split_3mf_plates`, `prepare_stl_for_u1`, `buildMultibody3mf`, `render_preview_sheet_png` |
| Closed-loop Run Audit | `audit_print_run_json` |
| Bed and head solvers | `analyze_bed_topography_json`, `translate_3mf_xy`, `evaluate_head_contract_json` |
| Samples and self-test | `generate_reference_3mf`, `generate_showcase_3mf`, `generate_showcase_support_3mf`, `sample_peel_test_stl`, `generate_showcase_gcode`, `run_offline_proofs_json`, `api_version` |

A plate taken out with `extract_sliced_plate` can leave out facts that only its archive holds. Pass them on in the
options as `sourceArchive`: `nozzlesMm`, `polymers` and `flowLimitsMm3S`, from `archiveNozzlesMm`, `archivePolymers` and
`archiveFlowLimitsMm3S` of `inspect_sliced_3mf`. The plate's own values win. The SDK, the web app and the cockpit do this for you.

### Notes in a report

`advisories` holds notes that are not violations. It is a sample: at most 8 for each code, and 48
in all. `advisoryCountsByCode` has the full count of each code, as `violationCountsByCode` does for violations:

```json
{ "advisoryCountsByCode": { "REDUNDANT_M109_WAIT": 31, "FLOW_AT_LIMIT": 1 } }
```

These notes came with ruleset 3:

| Code | Meaning | Can the file still `PASS`? |
|---|---|---|
| `PA_SENT_WHILE_OFF` | The filament preset turns pressure advance off, but the file sets it anyway. Check the Flow Calibration switch before you print | Yes |
| `FLOW_AT_LIMIT` | A head of rigid filament goes over its flow limit by no more than 3%, which slicer rounding can cause | Yes |
| `BED_HOT_FOR_LATER_MATERIAL` | The bed is up to 20 °C too warm for a filament that only prints higher up | Yes |
| `NO_BED_HEAT` | The file never sets a bed temperature. Set it in Orca and slice again | Yes |
| `FLOW_LIMIT_NOT_IN_FILE` | Neither the G-code nor its archive gives the flow limit of a head that prints faster than Drawplate's usual limit | No, at best `INCOMPLETE` |
| `TOOL_HEAD_NOT_KNOWN` | The job uses a filament above `T3`, and the file does not say which head prints it | No, at best `INCOMPLETE` |

These notes came with ruleset 4:

| Code | Meaning | Can the file still `PASS`? |
|---|---|---|
| `UNSUPPORTED_NOZZLE_DIAMETER` | The file is for a nozzle other than 0.4 or 0.6 mm, so it was not checked. It was a failure before | No, at best `INCOMPLETE` |
| `STRAY_SETTING_LINE` | A setting stands alone on a line, split from its command. The printer skips it | Yes |
| `PHANTOM_MULTI_EXTRUDER_VOLUME` | A very small part has its own head. If that is what you want, nothing needs changing. It was a failure before | Yes |

These notes came with ruleset 5, about what holds the first layer down:

| Code | Meaning | Can the file still `PASS`? |
|---|---|---|
| `PRIME_TOWER_OUTSIDE_MESH` | The printer probes only the area of the parts, and on Layer 1 the prime tower reaches more than 1 mm outside it | Yes |
| `PRIME_TOWER_PAST_EDGE` | The prime tower reaches up to 2.5 mm past the back edge of the bed, Y = 271 mm. Further out it is an `OUT_OF_ENVELOPE` failure | Yes |
| `MANY_SMALL_PARTS_NO_BRIM` | Layer 1 starts 20 or more separate outer walls, and the brim is turned off | Yes |

`WEAK_PEI_SQUISH` now appears when the first-layer line width is under 119% of the nozzle size.

Older notes about missing or conflicting facts, such as `MISSING_NOZZLE`, also stop a `PASS`.

One warning comes from the [loaded spools](#files-stored-on-the-printer) and never from the file alone.
`RFID_FIRST_LAYER_TEMP_UNDERSHOOT` means that the file prints its first layer more than 5 °C cooler than the spool's
tag recommends. Raise the first-layer nozzle temperature of that filament in Orca, then slice again. It does
not stop a `PASS`.

### Newest failure codes

Each of these gives `FAIL`:

| Code | What it catches |
|---|---|
| `FILAMENT_AMOUNT_MISMATCH` | The moves push out over 3% more or less filament than the slicer's own `filament used [mm]` total. When the file gives a total for each head, each head is held to its own. An `M221` line can cause this. One that stands in the file's own start G-code settings (80 to 120%) is taken into account. So can a large "Extra length on restart". With no clear total, only that extra is checked |
| `NOZZLE_ON_BED` | A printing move lower than a quarter of the layer height, or lower than 0.05 mm |
| `PRINTS_IN_AIR` | More than a fifth of a layer's part lines have nothing under them. Lines the slicer labels as bridge or overhang do not count, nor does the gap the file sets over a raft or support, up to 0.6 mm. With overhang wall detection off it takes half of the layer, and without any labels 95%. Three layers in a row with more than 30% of their lines set to the side of what is below them also fail. A layer with less than 5 mm of part lines fails only when all of it hangs in the air and none of it is labeled as bridge or overhang. Under 1 mm it is not judged. Only sliced files are judged |
| `BLOB_ON_PART` | More than 3 mm of new filament pushed out on one spot of the part, away from the prime tower. A push on Layer 1 that the part is printed through later counts too |
| `PRINTS_AFTER_JOB_END` | The file goes on printing the part after `CANCEL_PRINT`, `PRINT_END`, `M84` or another command that ends the job or turns the motors off |
| `LAYER_FLOW_EXCESS` | At least 20 mm of lines on one layer hold over 2.5 times the plastic that the slicer's own `;WIDTH:` and `;HEIGHT:` labels call for. The prime tower, tool changes and purges do not count. A file without these labels is not judged |

A receipt names its rules in `claim.ruleset`, now `5`. The number is part of the receipt ID, so a
receipt made under ruleset 4 or older never matches a new check of the same file. For the same
G-code, `drawplate receipt verify` then says that the rules are older, and `--json` puts that in `olderRules`.

### Segment buffer (`Float32Array`, stride 7)

- `[0..3]`: `x0, y0, x1, y1` in millimeters
- `[4]`: physical head index (`0.0` to `3.0` for Heads 1 to 4)
- `[5]`: flow ratio `Q / Q_cap` (above `1.0` exceeds the polymer flow limit)
- `[6]`: move flag (`0.0` extrude, `1.0` travel, `2.0` violation)

---

## 3. Rust crates (`drawplate-u1-core`, `drawplate-3mf`)

The crates are not published to crates.io. Use them by path or Git dependency.

```rust
use drawplate_u1_core::{auto_policy_from_gcode, verify_u1_gcode_bytes};

let policy = auto_policy_from_gcode(gcode_str);
let report = verify_u1_gcode_bytes(gcode_str.as_bytes(), &policy);
assert_eq!(report.verdict, "PASS");
```

---

## 4. CLI (`drawplate`)

```bash
drawplate verify print.gcode --profile auto --json
drawplate verify print.gcode --receipt receipt.json
drawplate receipt verify print.gcode receipt.json
drawplate convert input.3mf --out u1.3mf [--nozzle 0.4|0.6] [--enable-supports] [--promote-support]
drawplate split input.3mf --out-dir split_plates --nozzle 0.6 [--polymers PETG-CF,PETG,PLA,TPU]
drawplate audit-run print.gcode --telemetry telemetry.jsonl [--peel-receipt peel.json] --json
drawplate pair-orca [--status|--unpair] [--profile-dir <abs-path>] [--hook <path>] [--json]
drawplate peel-test --out-dir scratch/peel-test --nozzle 0.6 --polymers PLA,PETG,PLA,TPU
drawplate preview u1.3mf --out xray.png
drawplate reference-3mf --out reference.3mf
drawplate ripcord-test-plate --out-dir scratch/ripcord
drawplate prove --offline

drawplate surface-promise plate.gcode.3mf --interface PETG [--forbid PLA] [--layer 41] [--support-heads 2]
drawplate swap-bill plate.gcode.3mf [--materials PLA,PETG,-,-] [--swap-seconds 11.3]
drawplate passport plate.gcode.3mf [--fix fixed.gcode.3mf]
drawplate asked-vs-got plate.gcode.3mf [--project original.3mf]
drawplate fit-check plate.gcode.3mf [--project model.3mf] [--plate 1] [--json]
drawplate my-u1-fit plate.gcode.3mf --machine moonraker-status.json [--head-map 1,2,3,4]
drawplate shrink print.gcode --code VOLUMETRIC_OVERFLOW --out small.gcode
drawplate finish-part print.gcode --failed-head 2 --stop-layer 24 --spools spools.json --out finish.gcode
```

`drawplate --help` lists every flag, and `drawplate <command> --help` shows one command. The last
eight commands take `--json`, read `.gcode` or `.gcode.3mf` (`passport` needs the archive), and never write over an input.

**Plates.** `verify` checks every plate of a `.gcode.3mf`, and the worst plate decides the answer. `--plate N`
checks that one only. `surface-promise`, `swap-bill`, `fit-check`, `my-u1-fit`, `shrink`, `finish-part` and `audit-run` answer
about one plate, so they need `--plate` when the file holds more than one.

**File names.** `peel-test` names its two files for the materials in them, such as `peel_test_A_pla_supports.3mf` and
`peel_test_B_petg_release.3mf`. It refuses a set of spools that leaves no release material.

| Command | Question it answers | Exit `0` / `1` / `2` |
|---|---|---|
| `surface-promise` | Is the plastic you asked for under each roof? | kept / broken / not certain |
| `swap-bill` | Which head, material, part or height causes the head changes? | done / - / bad input |
| `passport` | Does the package follow 21 rules from Snapmaker's public draft and our own safety list? | follows them / refuse it / not fully checked |
| `asked-vs-got` | Did the slicer change a setting or drop a head? | no serious change / serious change / bad input |
| `fit-check` | Do the sliced paths narrow openings, overfill thin walls, drop details, or lay brim inside openings relative to the 3MF mesh? | `clear` or `caution` / `problem` / `notChecked` or bad input |
| `my-u1-fit` | Do the moves and nozzles fit this machine? X and Y only. | fits / does not / not enough data |
| `shrink` | Which few lines still show this finding? Names and paths are removed first. | done / - / finding not in the file |
| `finish-part` | Can the working heads finish this print? | plan written / refused / bad input, or a check that could not finish |

Swap time in `swap-bill` is an estimate unless you pass a measured `--swap-seconds`.

`my-u1-fit` reads a saved reply from
`GET /printer/objects/query?extruder&extruder1&extruder2&extruder3&toolhead&print_task_config`. It never contacts a printer.

### Snapmaker Orca Pairing (`drawplate pair-orca`)

Installs, inspects (`--status`), or removes (`--unpair`) two U1 process presets (`Drawplate Safe 0.6mm U1.json` and `Drawplate Safe 0.4mm U1.json`) wired to Drawplate's post-processing hook script. Automatically resolves the active signed-in Snapmaker Orca user profile (`app.preset_folder` in `Snapmaker_Orca.conf`) before falling back to `default`, tracks preset SHA-256 digests in `.drawplate-pair.json`, and preserves user-modified presets on `--unpair`. Pass `--json` for the structured readiness report (`paired`, `hookReady`, `verifierReady`, `activeAccount`, `pairedReady`).

### Fit Check (`drawplate fit-check`)

**Software-proven path-vs-mesh check, NOT physically print-tested; never claims physical print fit.**
Compares sliced toolpaths (`.gcode` or `.gcode.3mf`) against the 3MF mesh (`--project <model.3mf>`, or the mesh embedded in the `.gcode.3mf`).
Without a mesh, loose `.gcode` runs in `pathsOnly` mode and reports `notChecked` entries for checks that need a model.

```bash
drawplate fit-check <file.gcode|file.gcode.3mf> [--project <model.3mf>] [--plate 1] [--json]
```

- Exit codes: `0` for `clear` or `caution`, `1` for `problem`, `2` for `notChecked` (or bad flags, missing `--plate` on a multi-plate file, or non-G-code input), and `3` when a file cannot be read.
- JSON output uses schema `drawplate.fit-check/v1` (plus `seconds` from the CLI):
  - `plate`: 1-based plate number or `null`
  - `mode`: `"model"` or `"pathsOnly"`
  - `verdict`: `"clear"`, `"caution"`, `"problem"`, or `"notChecked"`
  - `lineWidthMm`: median labelled outer-wall line width in mm
  - `flowRatio`: array of per-filament flow ratios from the file settings
  - `findings`: array sorted worst first (`code`: `OPENING_TIGHT`, `THIN_WALL_OVERFILLED`, `DETAIL_LOST`, `BRIM_IN_OPENING`; `kind`: `narrowed`, `closed`, `hairline`, `wall`, `shortBand`, `corner`, `shape`, `skin`, `openingWall`, `colour`, `sideOpen`; `severity`: `problem` or `caution`; `xMm`, `yMm`, `zFromMm`, `zToMm`, `head`, `measured`, `limit`, `unit`, `places`, `opening`, `message`, `fix`)
  - `notChecked`: array of `{ what, why, count, xMm, yMm, zMm }` regions or rules skipped (non-empty sets `verdict: "notChecked"` and exit `2`)
  - `skippedSmall`: array of small edge or paint features left out without changing the exit code
  - `scope`: list of boundaries this check never covers on any file

### Finish the Part

**Software-proven, NOT yet physically print-tested.** The plan is written only if a separate checker matches
every remaining path and the plan passes with the limits of the spools you list. A later `drawplate verify` judges
by the materials the file names, so it can still fail when a loaded spool is a different material. It cannot see
where the nozzle really stopped, whether the part moved, or how strong the seam is. Read the `ownerChecklist` and `notices` it prints.

The new file's settings name the loaded spool where it differs from the source file in material or grade, or
allows less flow than the file does. A spool material Drawplate does not know is refused.

`--spools` names a file you write yourself. Nothing in it is guessed:

```json
[
  { "head": 1, "material": "PLA", "color": "white", "nozzleMm": 0.4, "tempC": [190, 230], "printTempC": 220, "bedC": [35, 65] },
  { "head": 2, "material": "PLA", "color": "red", "nozzleMm": 0.4, "tempC": [190, 230], "printTempC": 220, "bedC": [35, 65] }
]
```

Say where printing ended with `--stop-layer`, `--stop-line` or `--stop-z`. By default only a head with the same
material may take over. `--take-over-head 3 --allow-material-change` accepts another material, and
`--policy drop` leaves work out where nothing rests on it.

Exit codes:

- `0`: `PASS`
- `1`: `FAIL` (violation found), or a receipt that does not match
- `2`: `INVALID` or `INCOMPLETE` (malformed input, archive or binary file, bad flags, or
  unmodeled custom macro)
- `3`: I/O or runtime failure

`split` exits `1` when a plate has no shared bed temperature, and that file is named
`_no-shared-bed-temperature.3mf`. `asked-vs-got` exits `2` when nothing could be compared.

Two flags change this behavior. `--stamp` appends a receipt comment to the input file, only
on `PASS`. `--orca` exits `0` on `INCOMPLETE`, with a warning, so Snapmaker Orca can still
export. The scripts in `scripts/` pass both.

---

## 5. Local HTTP API (`cockpit/server.mjs`)

```bash
node cockpit/server.mjs --demo   # http://127.0.0.1:7894
```

The server never sends commands to the printer. It only makes `GET` requests, and only to the
printer you name at startup. See [SECURITY.md](../SECURITY.md).

### Access

Without `--pin`, the server answers only this computer: the `Host` header must be loopback,
or it answers `403`. With `--pin`, there are two ways in:

| Credential | How to send it | Opens |
|---|---|---|
| PIN | `POST /auth` with `{ "pin": "..." }`, then the cookie it sets | Everything |
| Read-only token | `Authorization: Bearer <token>` | Public routes and those marked **token** below, `GET` and `HEAD` only |

To let a desk display or Home Assistant on your network read telemetry:

```bash
(printf 'PIN, 8 or more characters: '; read -rs DRAWPLATE_PIN; echo; \
  DRAWPLATE_PIN="$DRAWPLATE_PIN" DRAWPLATE_RO_TOKEN="$(openssl rand -hex 24)" \
  exec node cockpit/server.mjs --printer <U1_IP> --host 0.0.0.0)
```

`--ro-token <token>` does the same as `DRAWPLATE_RO_TOKEN`, but other users of the computer
can see it in the process list.

- The token needs at least 16 printable ASCII characters without spaces, and must differ from
  the PIN. Otherwise the server does not start.
- The token does not replace the PIN. A non-loopback `--host` still requires a PIN of at least 8 characters.
- A request that sends the token gets only the token's scope, even if it also sends the PIN
  cookie. Any other route answers `403` with `code: "INSUFFICIENT_SCOPE"`.
- A token in the URL of an API route is refused with `401` and `code: "TOKEN_IN_QUERY"`.
- Wrong PINs and wrong tokens share one counter per address. Five failures lock that address
  for five minutes: `429`, `code: "LOCKED_OUT"`, with `Retry-After`. Only a correct PIN clears
  the counter early. PIN sessions that are already open keep working.
- Answers to the token leave out the printer's address, local file paths, recordings and
  touchscreen images. They do include job and file names, and the chamber camera still.
- The server speaks plain HTTP, so others on the network can read the token and the PIN.

### Read routes (`GET` / `HEAD`)

"Public" routes need no credentials. "Token" routes accept the PIN cookie or the token.
"PIN" routes need the cookie. Without a PIN, all of them are open to this computer.

| Route | Access | Returns |
|---|---|---|
| `/v1/openapi.json` | public | OpenAPI 3.1 schema |
| `/v1/health`, `/api/health` | public | `{ ok, service, apiVersion, readOnlyPrinter, readOnly, mode, authRequired, roAuth, eventsSchema }`. `roAuth` is true when a token is set |
| `/v1/printer/status`, `/api/status` | token | `mode` is `LIVE`, `RECORDED_DEMO` or `DISCONNECTED`, plus job, layer, bed, chamber (`cavityTempC`), head and feeder data, and active firmware `exceptions` as `{ code, message }` |
| `/v1/printer/totem` | token | [Compact status](#desk-totem-and-wled) for a small display, or WLED JSON |
| `/v1/printer/events` | token | [Server-Sent Events](#event-stream) |
| `/v1/integrations/homeassistant` | token | [Flat sensor values](#home-assistant) |
| `/v1/badge/{kind}.svg` | token | [Live SVG badge](#badges): `status`, `heads` or `sentinel` |
| `/api/u1/topography` | token | `defaultMesh` (saved full bed), `activeMesh`, `activeMeshFresh`, `fadeEndMm`, `safePeiBounds` |
| `/api/u1/hardware-health` | token | `corexy` origin and drift (`driftStatus` is `waiting`, `measured` or `unavailable`), `dockSummary`, `heads`, `bays` (RFID, dock pins, wear counters, pressure advance), `livePolicyHint` |
| `/api/u1/files` | token | [Newest 50 G-code files](#files-stored-on-the-printer) on the printer |
| `/api/u1/files/verify?name=...` | token | [Checks one of them](#files-stored-on-the-printer). `GET` only |
| `/api/u1/files/{path}/verify` | token | The same, with the percent-encoded path in the URL. `GET` only |
| `/api/camera/snapshot` | token | Latest chamber camera JPEG |
| `/api/camera/stream` | PIN | MJPEG stream, up to 12 viewers |
| `/api/camera/screen` | PIN | Touchscreen capture |
| `/api/recorder` | PIN | Flight recorder state and recorded runs. In demo mode it also has `mode: "RECORDED_DEMO"` |
| `/api/recorder/{run}/index.json` | PIN | Manifest of one run |
| `/api/recorder/{run}/{still}` | PIN | One recorded JPEG |
| `/api/job/sha256` | PIN | SHA-256 of the active job file, only while the printer is `idle`, `standby` or `complete`. `GET` only |
| `/v1/link` | PIN | Connection state of the U1 (`disconnectedByUser`), Snapmaker Orca bridge and Sentinel |
| `/v1/orca/status` | PIN | Snapmaker Orca bridge state (`pairedReady`, `candidates`, `selectionSource`) |
| `/v1/sentinel/status` | PIN | Sentinel check of the current job: `verdict`, `staticVerdict`, `bedMeshOk`, `headContractOk`, `coldAttached`, `coverageTruncated`, `finalOutcome` |
| `/v1/sentinel/receipt` | PIN | `drawplate.run-audit/v1` receipt of the finished job. `VERIFIED` needs a passing file, matching spools, a confirmed bed mesh, hardware counters and no alert. Otherwise it is `INCOMPLETE` or `FAILED` |
| `/v1/proofs` | PIN | Result of the 18-case proof suite |

Camera and job hash routes answer `404` in demo mode.

The webcam gets one request at a time, the stream or one still. While another Drawplate on this computer
uses it, the camera part of the status has `busyElsewhere: true` and there is no new picture.

`activeMeshFresh` is true only when the active mesh was probed for the current job. The
printer keeps an adaptive mesh active after its job ends, so an old one says nothing about the
next file.

Requests that send the token do not make the server poll the printer faster. The totem, event,
Home Assistant and badge routes never contact the printer at all. They repeat what the last
poll found.

### Desk totem and WLED

`GET /v1/printer/totem` always has the same fields, whole numbers and four heads, and stays
under 600 bytes, so a microcontroller can use a fixed buffer. This example shows one of the
four heads:

```json
{
  "schema": "drawplate.totem/v1",
  "online": true,
  "state": "printing",
  "pct": 66,
  "layer": 299,
  "totalLayers": 500,
  "bedC": 60,
  "cavityC": 34,
  "safePeel": false,
  "sentinel": "ok",
  "active": 3,
  "heads": [{ "id": 1, "rgb": [42, 45, 50], "mat": "PETG-CF", "t": 25, "tgt": 0 }]
}
```

- `safePeel` is true when no job is running, the bed is below 32 °C and the bed is not heating.
- `sentinel` is `ok`, `warn`, `stop` or `unknown`. `ok` means that there is no alert. It does not
  mean that the file was verified. `unknown` means that Sentinel is paused, its check broke, or the
  printer is out of reach. A problem found before that stays `warn` or `stop`.
- `demo` is there only in demo mode, and is then `true`.
- `active` is 1 to 4, or 0 when no head is active.
- Temperatures are `null` when unknown, and while the printer is out of reach.
- `rgb` is `[200, 200, 200]` when the spool color is unknown. `mat` is at most 16 characters.

Send the `ETag` of the last answer as `If-None-Match` to get `304` when nothing changed. The
`X-Drawplate-Mode` header tells demo data from live data.

`?format=wled` returns a state for the WLED JSON API, one segment per head in its spool color.
The active head is bright. In demo mode the state also has `"demo": true`. When Sentinel says stop, segment 0 blinks in Kiln Vermilion
`[200, 67, 18]`. Drawplate does not contact your WLED controller, so forward the state
yourself:

```bash
curl -s -H "Authorization: Bearer $DRAWPLATE_RO_TOKEN" \
  'http://<cockpit>:7894/v1/printer/totem?format=wled' |
  curl -s -X POST -H 'Content-Type: application/json' -d @- http://<wled>/json/state
```

### Event stream

```bash
curl -N -H "Authorization: Bearer $DRAWPLATE_RO_TOKEN" \
  'http://<cockpit>:7894/v1/printer/events?topics=layer,job'
```

| Event | Topic | Data |
|---|---|---|
| `status` | `status` | The totem JSON. Sent on every connection, then on each change |
| `layer.changed` | `layer` | `{ layer, totalLayers, pct, job }` |
| `swap.completed` | `swap` | The head change, with `from`, `to` and `job` |
| `sentinel.alert` | `sentinel` | `{ level, state, code, reason, detail, action, job }`. `level` is `warn` or `stop` |
| `job.milestone` | `job` | `{ milestone, job, ... }`: `started`, `paused`, `resumed`, `complete`, `cancelled`, `error` or `safe_to_peel` |

- In demo mode, the data of every event has `"demo": true`.
- Without `topics`, you get all of them. An unknown topic answers `400`.
- The server keeps the last 50 events. Reconnect with `Last-Event-ID` to get the ones you
  missed. Only the newest `status` is kept, because each one replaces the last.
- A `: ping` comment arrives every 15 seconds.
- At most 8 streams are open at once, and 3 per address. Beyond that the server answers `503`
  with `code: "EVENTS_FULL"`.
- A client that reads too slowly skips frames and catches up from the last 50 events. One that
  takes nothing for 60 seconds is disconnected, which frees its place.
- Browser `EventSource` cannot send an `Authorization` header. Use the PIN cookie there.

### Home Assistant

`GET /v1/integrations/homeassistant` returns one flat object without lists or nested objects.

| Key | Meaning |
|---|---|
| `state`, `online`, `mode` | Printer state, whether it answers, and `LIVE`, `RECORDED_DEMO` or `DISCONNECTED` |
| `job_name`, `progress_pct`, `layer`, `total_layers` | Current job |
| `bed_temp_c`, `bed_target_c`, `cavity_temp_c` | Bed and chamber, in °C |
| `safe_to_peel` | No job is running, and the bed is below 32 °C and not heating |
| `active_head` | 1 to 4, or `null` (`0` in recorded demo frames) |
| `sentinel_state`, `sentinel_outcome`, `sentinel_coverage_truncated` | Sentinel's live state (`idle`, `checking`, `pass`, `warn`, `fail`, `paused`, `error`, or `unavailable` while the printer is out of reach), final run-audit outcome (`VERIFIED`, `INCOMPLETE`, `FAILED`, `CANCELLED`, `ERROR`, or `null`), and whether the telemetry row cap truncated coverage |
| `corexy_drift_mm` | XY shift since Layer 1 of this job, or `null`. Always `null` without TMC2240 drivers |
| `dock_healthy` | Whether the tool dock sensors agree with each other, or `null` |
| `head_N_temp_c`, `head_N_target_c`, `head_N_material`, `head_N_color`, `head_N_feed`, `head_N_error_count` | One set for each head, `N` from 1 to 4 |

```yaml
# configuration.yaml, with drawplate_auth: "Bearer <token>" in secrets.yaml
rest:
  - resource: http://<cockpit>:7894/v1/integrations/homeassistant
    scan_interval: 15
    headers:
      Authorization: !secret drawplate_auth
    sensor:
      - name: U1 chamber
        value_template: "{{ value_json.cavity_temp_c }}"
        unit_of_measurement: "°C"
        device_class: temperature
    binary_sensor:
      - name: U1 safe to peel
        value_template: "{{ value_json.safe_to_peel }}"
```

### Badges

`/v1/badge/status.svg` shows the state and progress, `/v1/badge/heads.svg` the four spool
colors with a ring around the active head, and `/v1/badge/sentinel.svg` the Sentinel state.
They support `ETag` and are sent with `Cache-Control: no-cache, max-age=5`. An `<img>` tag
cannot send the token, so to embed a badge elsewhere, fetch it with the header first. In demo mode the
badges say `Demo U1`, `Demo heads` and `Demo sentinel`.

### Files stored on the printer

`GET /api/u1/files` returns `{ ok, mode, total, files }`. Each file has `path`, `size` in bytes
and `modified` in Unix seconds. Only the newest 50 are listed, and `total` counts them all. In
demo mode the list is empty and labeled.

`GET /api/u1/files/verify?name=<path>` reads one file, up to 16 MiB, and checks it against the
spools loaded now and a fresh reading of the bed mesh. Nothing on the printer changes.

```json
{
  "ok": true,
  "filename": "jobs/part.gcode",
  "verdict": "INCOMPLETE",
  "staticVerdict": "PASS",
  "receipt": { "receiptId": "sha256:..." },
  "report": { "verdict": "PASS" },
  "bedMeshCheck": { "ok": null, "reason": "missing-mesh" },
  "headContract": null,
  "headContractNote": "The file does not name a filament for every head it uses.",
  "loadout": {
    "nozzleMm": 0.6,
    "polymers": ["Snapmaker PETG-CF", "Snapmaker PETG HF", "Snapmaker PLA Matte", "Snapmaker TPU 95A HF"]
  },
  "elapsedMs": 41.2
}
```

- `ok: true` means that the check ran. The result is in `verdict`.
- `verdict` combines `report`, `bedMeshCheck` and `headContract`. An error in any of them makes
  it `FAIL`, for example a file that prints at 235 °C on a spool whose tag allows 230 °C. It is
  `PASS` only when all three passed.
- `staticVerdict` is `report.verdict`: the file alone, without the mesh or the loaded spools.
- `headContract` says whether each tool in the file matches the spool in that head. It is `null`
  when the file does not name its filaments, when the printer did not report all four heads, or
  when the WebAssembly build is older than the solver. `headContractNote` says which, and
  `verdict` is then at best `INCOMPLETE`.
- `loadout.polymers` keeps the full name of an official Snapmaker spool, because each product has
  its own flow limit. Other spools are named by family, such as `PLA`.
- An adaptive mesh from an earlier job is never used, because the printer probes a new one when
  the print starts. Unless a full-bed mesh is active, `bedMeshCheck.ok` is `null` until then
  and the verdict cannot be `PASS`.

| Status | `code` | Why |
|---|---|---|
| `400` | `INVALID_NAME` | Not a relative path to a G-code file |
| `404` | `REQUEST_FAILED` | No such file on the printer |
| `409` | `VERIFY_BUSY`, `DEMO_MODE`, `SETUP_CHANGED` | Another file is being checked, there is no printer, or the printer setup changed mid-read |
| `413` | `REQUEST_FAILED` | Over 16 MiB |
| `422` | `EMPTY_FILE`, `VERIFY_FAILED` | The file cannot be checked |
| `502` | `PRINTER_READ_FAILED`, `REQUEST_FAILED` | The printer sent an error or a redirect |
| `503` | `PRINTER_UNREACHABLE`, `ENGINE_UNAVAILABLE` | No printer connection, or no WebAssembly build |
| `504` | `REQUEST_FAILED` | The printer read or verification timed out |

### Processing routes (`POST`)

Send raw bytes as `application/octet-stream` (`text/plain` also works for G-code). These
routes require a loopback `Host`, a matching `Origin` if present, and the PIN cookie if a
PIN is set, so they are not usable from another device. The read-only token never opens them.

| Route | Body limit | Query parameters | Response |
|---|---|---|---|
| `/v1/verify` | 16 MiB | `preset`, `nozzle`, `polymers`, `plate`, `expect`, `allowFullBed`, `allowHighSwaps` | `{ receipt, report, checkedPlate, totalPlates, unverifiedPlates, elapsedMs, matched? }` (accepts `.gcode` and U1 `.gcode.3mf`) |
| `/v1/patch` | 16 MiB | `preset`, `nozzle`, `polymers`, `plate`, `allowFullBed`, `allowHighSwaps`, `emit=json\|gcode` | `{ changed, changes, afterReceipt, afterReport, checkedPlate, totalPlates, unverifiedPlates, note, notFixed?, elapsedMs }`, or patched G-code (accepts `.gcode` and U1 `.gcode.3mf`) |
| `/v1/convert` | 32 MiB | `nozzle`, `head`, `scale`, `preserveSource=true`, `enableSupports=true`, `zeroScar=true`, `emit=json\|3mf\|xray`, `sample=nozzle-caddy` | `{ report, nozzle, output3mfBytes, xrayPngBytes, elapsedMs }`, a `.3mf`, or a PNG (accepts `.3mf` and `.stl`) |

`polymers` takes four comma-separated names. All three routes refuse an option they do not know and a
choice that is not on the list, with `400` and the allowed names. On/off options take `true`, `false`, `1` or `0`.
`head` and `scale` are for `.stl` files only, and `preserveSource` is for `.3mf` projects only. The MCP tool
`drawplate_convert_3mf` calls these `targetHead`, `unitScale` and `preserveSourceLoadout`.

`/v1/verify`, `/v1/patch`, `drawplate_verify_gcode` and `drawplate_patch_gcode` share two switches. `allowFullBed=true`
turns off the `COLD_CORE_INTRUSION` note (Layer 1 outside the flat heated middle of the bed).
`allowHighSwaps=true` turns off the `EXCESSIVE_SWAP_BUDGET` note (more than 60 head swaps).

**Patched files.** Three ways to ask for a patch, one rule: a result that does not pass is never handed over as a
fixed file, and the reason comes in the same words.

| Ask with | When the result passes | When it does not |
|---|---|---|
| `POST /v1/patch` (JSON) | `200`, no `notFixed` field | `200`, `notFixed` says why (`afterReport.verdict` says which kind) |
| `POST /v1/patch?emit=gcode` | `200`, the file | `422`, no file, the reason in `error` |
| MCP `drawplate_patch_gcode` | the file in `outputPath`, or as `patchedGcode` | `notFixed` says why, no file (`outputPath` is `null`) |

A plate of a `.gcode.3mf` can leave its filaments, nozzle sizes and flow limits to the archive around it. The patched
G-code is a loose file, so Drawplate writes the missing ones into it as comments and names them in
`archiveSettingsAdded`. A value the plate gives is never replaced. `afterReport` and `afterReceipt` are about exactly
the file you get. The SDK's `patch()` does the same.

With `emit=gcode`, the header `X-Drawplate-Changed` says whether anything was changed. The `422` answer has a `code`:

- `NOT_FIXED`: the result was checked and still does not pass.
- `NOT_CHECKED`: the check could not be finished, for example because the nozzle size is missing or the file has a
  command Drawplate does not know.

**Plates.** One call checks one plate of a `.gcode.3mf`. `checkedPlate` names it, `totalPlates` counts
them all, and `unverifiedPlates` lists the ones nobody checked, such as `[2, 3]`. For an archive,
`checkedScope` is `single_plate` or `all_plates`, and `scopeNote` says the same in words when plates are
left. For loose G-code the first two are `null` and the list is empty. With `emit=gcode`, `/v1/patch`
sends the same facts for an archive as headers:

- `X-Drawplate-Checked-Plate`
- `X-Drawplate-Total-Plates`
- `X-Drawplate-Unverified-Plates` (comma-separated)

**Nozzle.** `/v1/convert` follows [the nozzle rule](#which-nozzle-a-conversion-uses). `emit=json` has it in
`nozzle`. `emit=3mf` and `emit=xray` send headers:

- `X-Drawplate-Nozzle-Mm`
- `X-Drawplate-Nozzle-Source`
- `X-Drawplate-Nozzle-Warning` (only when there is one)

The same two answers say whether the model fits the 270 x 270 x 270 mm build volume, in `X-Drawplate-Fits-Bed`
(`true` or `false`) and, when it does not, `X-Drawplate-Fit-Warning`.

```bash
curl -X POST http://127.0.0.1:7894/v1/verify \
  -H 'Content-Type: application/octet-stream' \
  --data-binary @print.gcode
```

### Local control routes (`POST`)

These change Drawplate or Snapmaker Orca on this computer, never the printer. The connection
itself must come from this computer, with a matching `Origin` if present and the PIN cookie if
a PIN is set.

| Route | Body | Does |
|---|---|---|
| `/v1/link` | JSON with any of `u1Connected`, `sentinelEnabled`, `orcaEnabled` (booleans) | Connects or pauses each part, and returns the new state |
| `/v1/recorder` | `{ "recording": true }` or `false` | Starts or stops the flight recorder |
| `/v1/orca/config` | JSON with `enabled` or `sentinelEnabled` (booleans) | Enables or pauses the Orca bridge and Sentinel |
| `/v1/orca/open?name=...` | `.3mf` bytes, up to 32 MiB (or empty body with `ref=<checkedRefId>`) | Opens a cleaned copy in Snapmaker Orca |
| `/v1/orca/slice-verify` | `.3mf` bytes, up to 32 MiB | Slices it in Snapmaker Orca and verifies the result (`checkedRefId` on PASS). Accepts `autoPatch=1`, `nozzle=0.4\|0.6`, `polymers` and `inferredMaterials=live\|archive` |
| `/v1/sentinel/retry` | `{}` (`application/json`) | Re-fetches the active job file (GET only) and re-runs Sentinel pre-flight without wiping continuity |

`POST /auth` exists only when a PIN is set.

Errors are `{ ok: false, error }`, and newer routes add a `code`. The status is `400`, `401`,
`403`, `404`, `405`, `409`, `410`, `413`, `415`, `422`, `429`, `500`, `502`, `503`, `504` or `507`.

---

## 6. MCP server (`cockpit/mcp.mjs`)

A stdio JSON-RPC server for MCP clients, with no npm dependencies. No tool controls the
printer.

```json
{
  "mcpServers": {
    "drawplate": {
      "command": "node",
      "args": [
        "/absolute/path/to/drawplate/cockpit/mcp.mjs",
        "--workspace",
        "/absolute/path/to/export-folder"
      ]
    }
  }
}
```

| Tool | Does |
|---|---|
| `drawplate_verify_gcode` | Verifies `gcode` text, a `.gcode` or U1 `.gcode.3mf` `inputPath` (with optional `plate`), or a built-in `sample` |
| `drawplate_patch_gcode` | Proposes a patch for `.gcode` or U1 `.gcode.3mf` and re-verifies it, optionally writing `outputPath`. Takes `allowFullBed` and `allowHighSwaps` like the verify tool. When the result does not pass, it writes no file and `notFixed` says why |
| `drawplate_convert_3mf` | Converts `.3mf` or `.stl` (`base64_3mf`, `inputPath`, or `useShowcase` for the built-in sample; optional `nozzleMm`, `targetHead`, `unitScale`, `preserveSourceLoadout`, `enableSupports`, `promoteZeroScarSupport`, `outputPath`) and returns both JSON and a 6-panel X-ray `image/png` block |
| `drawplate_run_proofs` | Runs the offline proof suite |
| `drawplate_analyze_bed_topography` | Finds relief, slope and the flattest position for a part, from a bed `mesh` and a Layer 1 `footprint` |
| `drawplate_translate_3mf_xy` | Moves every part of an unsliced `.3mf` (`inputPath` or `base64_3mf`) by `dxMm` and `dyMm`, up to 270 mm each way, into a new `outputPath`. Needs a workspace. Slice the result again |
| `drawplate_evaluate_head_contract` | Compares what a file needs per tool (`requirements`) with what the four heads hold (`live`), and finds tool-to-head arrangements that work. Give a head `rfidPresent` and `rfidFirstLayerC`, the first-layer temperature on its spool tag, to be warned when the file prints that layer cooler |
| `drawplate_audit_run` | Binds G-code, telemetry (`telemetryPath` to a `.jsonl` file, or `telemetry` text) and an optional `peelReceiptPath` into one `drawplate.run-audit/v1` receipt. Pass `missingRows`, the readings the recorder dropped (`omittedRows` in the Sentinel status). With any missing, the result is never `VERIFIED`. Neither is a log that shows too little filament, time or head changes for the file, another layer total, or logged temperature targets far from the file's own |
| `drawplate_live_snapshot` | Reads printer status and hardware health from the cockpit running on this computer |

### File tools

These eight run the matching [CLI command](#4-cli-drawplate) on a private copy of your file. They change
no input and never contact a printer.

| Tool | Needs, besides a file | Does |
|---|---|---|
| `drawplate_surface_promise` | At least one promise, such as `interfaceMaterial` | Checks which plastic lies under each roof |
| `drawplate_swap_bill` | Nothing more | Shows what the head changes cost, per head |
| `drawplate_passport` | A `.gcode.3mf` | Checks the package. It cannot repair one: use `passport --fix` in the CLI |
| `drawplate_asked_vs_got` | Nothing more (`projectPath` is optional) | Finds settings the slicer changed |
| `drawplate_fit_check` | Nothing more (`projectPath` and `plate` are optional) | Compares sliced paths against a `.3mf` mesh for tight openings, thin walls, lost small detail and shifted paint (**software-proven, not a physical print-fit guarantee**) |
| `drawplate_my_u1_fit` | `machinePath` or `machineStatus`, a saved Moonraker reply | Checks reach and nozzles for one real U1 |
| `drawplate_shrink` | `code` | Cuts the file down to the lines that show one finding. Never print the result |
| `drawplate_finish_part` | `failedHead`, `spools`, and one of `stopLayer`, `stopLine`, `stopZMm` | Plans how to finish a stopped print. **Software-proven, NOT yet physically print-tested** |

- The answer is `{ command, outcome, exitCode, result }`. `outcome` is `GOOD`, `PROBLEM_FOUND`,
  `NOT_ENOUGH_INFORMATION` or `ERROR`. What each exit code means for each command is in section 4.
- `drawplate_shrink` and `drawplate_finish_part` save a file only if you give a new `outputPath` ending in
  `.gcode`, inside the workspace.
- They need the CLI. Build it with `cargo build --locked --release -p drawplate-cli`, or set
  `DRAWPLATE_CLI` to the program. Without that, the newest build in `target/release` or `target/debug`
  runs, or `drawplate` (`drawplate.exe` on Windows) in the Drawplate folder.
- One runs at a time, with a limit of 30 seconds and no shell.
- An archive whose files together unpack to more than 256 MB is refused. Use the command line for it.

`drawplate_live_snapshot` sends two `GET` requests to `127.0.0.1` on `DRAWPLATE_PORT` (default
`7894`). If the cockpit has a PIN, give it a read-only token and set the same value as
`DRAWPLATE_RO_TOKEN` for the MCP server. The answer goes to the connected assistant, and it
includes the job name.

The bed, translate and head tools need a current WebAssembly build. With an older one they
answer "This engine build does not include ... yet."

> **Warning:** `--workspace` (or `DRAWPLATE_MCP_OUT_DIR`) grants both **read and write**
> access within that directory, despite the `OUT` in the variable name. The directory must
> already exist and must not be a symlink. Point it at a dedicated export folder. Without
> it, the server has no file access. Details are in [SECURITY.md](../SECURITY.md).

---

## Roadmap (not built yet)

- Published crates.io and npm packages.
- A desktop notification wrapper around the Snapmaker Orca post-processing scripts.
- A self-hosted verification service for print farms. Today's HTTP API is local only.
