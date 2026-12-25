# Drawplate for Snapmaker U1

![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)

**Drawplate tells you the truth about a file before you waste a print on it, and it has been used for a real print on a Snapmaker U1.**

It is a free companion to Snapmaker Orca for the 4-head U1. Give it a sliced file and it answers `PASS`, `FAIL` with what is wrong and where, or `INCOMPLETE` when it cannot finish the check. Independent community project, not affiliated with or endorsed by Snapmaker.

## Try it in 60 seconds

**[Open it in your browser](https://drawplate.dirstein.dev).** There is nothing to install and nothing is uploaded. Press **Try failing demo slice**, then **Show the fix**. If the page does not open, [run the same app on your own computer](JUDGE_60S_PROOF.md#5-run-the-browser-app-locally-zero-install-for-end-users).

### Or on the command line (pre-built binary, no compiler needed)

From a `git clone` (or `main`-branch ZIP download) of this repository, unpack the latest pre-built CLI from [GitHub Releases](https://github.com/johnathondirstein/drawplate/releases) into `scratch/bin` (which git ignores, keeping your working tree clean) and run four checks right away:

**Windows (PowerShell):**

```powershell
New-Item -ItemType Directory -Force scratch\bin | Out-Null
Remove-Item scratch\bin\drawplate.exe -ErrorAction SilentlyContinue
curl.exe -fLo scratch\bin\drawplate.zip https://github.com/johnathondirstein/drawplate/releases/latest/download/drawplate-windows-x86_64.zip
if ($LASTEXITCODE -eq 0) { $ProgressPreference = 'SilentlyContinue'; Expand-Archive -Force scratch\bin\drawplate.zip scratch\bin; Remove-Item scratch\bin\drawplate.zip }
.\scratch\bin\drawplate.exe verify fixtures/gcode/stock-pla-cube-pass.gcode
.\scratch\bin\drawplate.exe verify fixtures/gcode/tpu-spike-06.gcode
.\scratch\bin\drawplate.exe passport fixtures/judge_kit/bushing_clean.gcode.3mf
.\scratch\bin\drawplate.exe fit-check fixtures/judge_kit/bushing_tight_hole.gcode.3mf --project fixtures/judge_kit/bushing_plate.3mf
```

**macOS (Apple Silicon):**

```bash
mkdir -p scratch/bin && rm -f scratch/bin/drawplate && curl -fLo scratch/bin/drawplate.tgz https://github.com/johnathondirstein/drawplate/releases/latest/download/drawplate-macos-arm64.tar.gz && tar -xzf scratch/bin/drawplate.tgz -C scratch/bin && rm -f scratch/bin/drawplate.tgz
./scratch/bin/drawplate verify fixtures/gcode/stock-pla-cube-pass.gcode
./scratch/bin/drawplate verify fixtures/gcode/tpu-spike-06.gcode
./scratch/bin/drawplate passport fixtures/judge_kit/bushing_clean.gcode.3mf
./scratch/bin/drawplate fit-check fixtures/judge_kit/bushing_tight_hole.gcode.3mf --project fixtures/judge_kit/bushing_plate.3mf
```

**Linux (`x86_64`):**

```bash
mkdir -p scratch/bin && rm -f scratch/bin/drawplate && curl -fLo scratch/bin/drawplate.tgz https://github.com/johnathondirstein/drawplate/releases/latest/download/drawplate-linux-x86_64.tar.gz && tar -xzf scratch/bin/drawplate.tgz -C scratch/bin && rm -f scratch/bin/drawplate.tgz
./scratch/bin/drawplate verify fixtures/gcode/stock-pla-cube-pass.gcode
./scratch/bin/drawplate verify fixtures/gcode/tpu-spike-06.gcode
./scratch/bin/drawplate passport fixtures/judge_kit/bushing_clean.gcode.3mf
./scratch/bin/drawplate fit-check fixtures/judge_kit/bushing_tight_hole.gcode.3mf --project fixtures/judge_kit/bushing_plate.3mf
```

<details>
<summary>Or compile from source with Rust 1.89+</summary>

```bash
cargo build --locked --release -p drawplate-cli
./target/release/drawplate verify fixtures/gcode/stock-pla-cube-pass.gcode
./target/release/drawplate verify fixtures/gcode/tpu-spike-06.gcode
```

</details>

- `stock-pla-cube-pass.gcode` is a 30 mm cube sliced in Snapmaker Orca 2.4.3 with stock presets and neutral start/end commands (`PASS`, exit `0`).
- `tpu-spike-06.gcode` trips the melt-flow gate (`FAIL`, exit `1`).
- `bushing_clean.gcode.3mf` passes all `21/21` `.gcode.3mf` package rules (`PASS`, exit `0`).
- `bushing_tight_hole.gcode.3mf` has legal temperatures and speeds (`verify` says `PASS`), yet `fit-check` exits `1` (`PROBLEM`) because its inner-wall toolpaths narrow the `6.00 mm` mounting socket to `5.20 mm` (clean-room fixture; software-proven path-vs-mesh check; details in [`fixtures/judge_kit/`](fixtures/judge_kit/README.md)):

```
[PASS] stock-pla-cube-pass.gcode | ... violations=0

[FAIL] tpu-spike-06.gcode | ... violations=3
    L6749 [VOLUMETRIC_OVERFLOW]: Head 4 volumetric flow 12.82 mm^3/s exceeds qualified cap 4.20 mm^3/s.

[PASS] bushing_clean.gcode.3mf | rules=21 passed=21 failed=0 warnings=0 skipped=0

Plate 1: 1 problem found.
  [PROBLEM] The 6.0 mm square socket is drawn 6.00 mm wide, but the paths leave 5.20 mm, from 0.2 to 4.0 mm up.
```

## What is proven, and what is not

- **Measured once on 544 sealed test files:** Drawplate was right on `495 of 512` counted files (96.68%). It failed all 140 files with a planted defect and passed 355 of 372 healthy Snapmaker Orca slices. The 17 it got wrong are good plates that mix two materials: 14 with one material stacked on another, where the nozzle travels past the back edge of the area Drawplate allows without printing there (4 of those also go over a flow limit), and 3 with PLA beside TPU, where stock prime-tower ramming goes over Drawplate's TPU flow limit. The other 32 were left out as unclear before measuring. We made and measured the set ourselves, with one slicer and simple shapes, and the files are not in the repository. [How it was measured](docs/accuracy.md).
- **Measured on a real U1:** 10 head swaps in one 100-layer print, `11.3 s` median, 0 errors (a saved summary; the raw telemetry is not in the repository). A photo of the printed undersides is in the repository; what is measured on it is image contrast only.
- **Second real print, predicted first:** `46/46` layers and `45` head changes, on the layers and in the order Drawplate predicted, with `0` new head errors. The median head change was `8.1 s`, in a log of `3,173` rows, one every 2 s. Drawplate's print time was wrong: it said `100.3` minutes, the slicer said `95.6`, and it took `96.0`. The receipt says `INCOMPLETE` because the log has no measurement of layer alignment, and the parts have not been inspected yet. [Details](fixtures/hardware_proof/README.md).
- **Reported, you cannot replay it from here:** the move counts from that print, and a TPU flow spike caught before printing on a four-material plate. Their source files are not in the repository.
- **Not done:** peel force and surface roughness are not measured. Finish the Part has never been printed. A `PASS` means the file passed these checks, not that the print will succeed: see [what it cannot see](docs/limitations.md).

**Every step with its expected result:** [the judge guide](JUDGE_60S_PROOF.md).

---

## What It Does (Before and After Snapmaker Orca)

- **Before slicing (3D Underside Scar Map + Easy-Peel `.3mf` prep):** Open any `.stl` or `.3mf` (including Bambu / MakerWorld projects). Drawplate separates bed-grounded overhangs from model-grounded ones, assigns a spare incompatible head (such as PETG for a PLA part, or PLA for PETG) as a 0 mm release interface layer, and writes a ready-to-slice U1 `.3mf` with an 8 mm prime-tower brim.
- **After slicing (Pre-flight G-code verifier + `.gcode.3mf` repacker):** Drop any `.gcode` or sliced `.gcode.3mf` from Snapmaker Orca. Drawplate checks every move for TPU volumetric flow spikes (honoring stock `Snapmaker TPU 95A HF` 9 / 12 mm³/s caps while guarding standard TPU at 3.5 / 4.2 mm³/s), cold extrusion, bed temperature traps, nozzle collisions, and 0.4 vs. 0.6 mm mismatches, audits `;TYPE:` extrusion per head to prove `0.0 mm³` release-filament model contamination, and exports a patched `*-fixed.gcode.3mf` with updated `Metadata/plate_N.gcode.md5`.
- **Matched A/B Peel Test generator (`drawplate peel-test`):** Creates an identical overhang bridge pair (Part A with normal PLA supports vs. Part B with a spare-head PETG release layer) so any U1 owner can test both on their own machine.
- **Plate splitter (`drawplate split`):** Catches multi-material Textured PEI bed temperatures that cannot both be met (such as `PETG-CF [70..85 °C]` with `TPU [40..65 °C]` on Layer 1) and splits the `.3mf` into plates that can each be printed, in the browser or the command line.
- **Print log check (`drawplate audit-run`):** Binds the sliced G-code, a live Moonraker log and the underside photo evidence into one tamper-evident SHA-256 chain. The saved summary from our print is [`print1_closed_loop_receipt.json`](fixtures/hardware_proof/print1_closed_loop_receipt.json). Its `VERIFIED` comes from the earlier 6-check audit, which had no XY layer-alignment check. Print #2 has today's 11-check audit and stays `INCOMPLETE` without a physical XY drift measurement.
- **Answers about one file (CLI):** `surface-promise` shows which plastic lies under each roof, `swap-bill` shows what causes the head changes, `passport` checks a `.gcode.3mf` against 21 rules, `asked-vs-got` finds settings the slicer changed, `my-u1-fit` compares the file with your own U1, and `shrink` cuts a bug report down to a few lines without your names or paths.
- **Path-vs-mesh fit check (`drawplate fit-check`, software-proven, NOT physically print-tested):** `drawplate fit-check <file.gcode|file.gcode.3mf> [--project <model.3mf>] [--plate 1] [--json]` compares sliced toolpaths against the 3MF mesh before printing: flags narrowed or closed openings (`OPENING_TIGHT`), overfilled thin walls (`THIN_WALL_OVERFILLED`), vanished geometry or painted details (`DETAIL_LOST`), and brim laid inside openings (`BRIM_IN_OPENING`). Exits `0` (`clear` or `caution`), `1` (`problem`), `2` (`notChecked`, missing model/plate, or bad input), or `3` (unreadable input). It is a software-proven path-vs-mesh check and never claims physical print fit.
- **Finish the Part (`drawplate finish-part`, software-proven, NOT yet physically print-tested):** When one head dies mid-print, it writes a new file that finishes the job on the heads that still work. A separate checker compares every remaining path with the original, and the normal G-code check has to pass too. No such plan has ever been printed, so treat it as an experiment.
- **One local Rust/WASM engine everywhere:** the same code answers in the browser, the command line, the local HTTP API and the MCP server.

### Failures it looks for

Multi-material printing across four independent toolheads fails in ways single-nozzle workflows rarely catch before you press Print:

1. **Hidden TPU flow spikes.** Fast prime-tower moves, mismatched filament profiles, or `M220` speed overrides can push TPU past safe melt-flow limits.
2. **Cold-nozzle extrusion.** Printing after an `M104` with no `M109` wait and too little time to heat up.
3. **Active-head bed softening.** An 80 °C bed is right for single-head PETG, even with idle PLA in another bay, but warps an active PLA+PETG hybrid print.
4. **Nozzle collisions in flight.** Low travels or arc plunges crossing already-deposited beads on the 270×270 mm build plate.
5. **0.4 mm vs. 0.6 mm firmware mismatches.** Stock Snapmaker U1 firmware Error 14 traps on mismatched or mixed nozzle diameters.
6. **Pressure Advance mistakes.** Loading the saved calibration with `FLOW_APPLY_CALIBRATE_K` and then replacing it with `SET_PRESSURE_ADVANCE`, or printing on after a prime tower set it to zero. Orca's stock `SM_PRINT_FLOW_CALIBRATE` line is fine next to `SET_PRESSURE_ADVANCE`, because the U1 firmware obeys only one of them.
7. **Archive, binary and locale traps.** Renamed `.3mf` archives uploaded as G-code (`BINARY_OR_ARCHIVE_INPUT`) or European comma decimals (`X10,5`).
8. **Bambu / MakerWorld `.3mf` migration.** Strips single-nozzle AMS flush macros safely (without corrupting `M620 S255` or `M620 S10`), maps up to four heads, verifies the reopened geometry fits the 270×270×270 mm build volume, and renders a 6-panel X-ray PNG.

A `PASS` can come with notes that are worth reading. Reports list a sample in `advisories` and the full totals in `advisoryCountsByCode`. Of the six that came with ruleset 3, `FLOW_LIMIT_NOT_IN_FILE` and `TOOL_HEAD_NOT_KNOWN` mean the file leaves out something Drawplate needs, so it cannot pass. Four can come with a pass: `PA_SENT_WHILE_OFF`, `FLOW_AT_LIMIT`, `BED_HOT_FOR_LATER_MATERIAL` and `NO_BED_HEAT`. Newer still are three about what holds the first layer down: `PRIME_TOWER_OUTSIDE_MESH`, `PRIME_TOWER_PAST_EDGE` and `MANY_SMALL_PARTS_NO_BRIM`. [What each one means](docs/api.md#notes-in-a-report).

Drawplate **never silently rewrites your G-code**. When it flags a volumetric flow spike, it names the exact line, and the browser app also shows the layer, the spot on the plate and a safe speed to set in Snapmaker Orca. Patch proposals are separate output, and the only change to an input file is the receipt comment you request with `--stamp` (the Orca post-processing scripts request it).

---

## Quick Start

### Prerequisites

- Rust stable, 1.89 or newer, **installed with [rustup](https://rustup.rs/)**
- Node.js 22.18 or newer (the cockpit server itself needs 20 or newer)

```bash
# Use rustup's Rust for this terminal window. A Homebrew Rust earlier on PATH cannot build
# WebAssembly and stops with: error[E0463]: can't find crate for `core`
export PATH="$HOME/.cargo/bin:$PATH"

rustup target add wasm32-unknown-unknown
cargo install --locked wasm-bindgen-cli --version 0.2.130
```

### 1. Browser Workbench

A fresh clone contains no build output, so build the WebAssembly engine and the web app first. Run these from the repository root:

```bash
# Build the engine into web/public/pkg
cargo build --locked --target wasm32-unknown-unknown --profile wasm-release -p drawplate-wasm
wasm-bindgen --target web --out-dir web/public/pkg \
  target/wasm32-unknown-unknown/wasm-release/drawplate_wasm.wasm

# Build the web app into web/dist
(cd web && npm ci && npm run build)

# Serve it
node cockpit/server.mjs --demo
# Open http://127.0.0.1:7894
```

A few build warnings are expected. [Step 0 of the judge guide](JUDGE_60S_PROOF.md#step-0-set-up-a-fresh-clone-only-for-the-local-steps-below) lists them.

`web/dist` is a static site, so you can also host it elsewhere (set `VITE_BASE` when building if it lives under a sub-path). The included GitHub Pages workflow does this. The local server uses the built verifier in `web/dist/pkg` alongside the built page. If the engine or the page is not built yet, the server stops and names the missing build step. Rebuild the page after changing the engine.

**One file for a computer with no internet:** after the build, `node scripts/build-offline.mjs drawplate-offline.html` packs the page, the engine, the fonts and the pictures into a single HTML file of about 7.2 MB. Open it from a folder or a USB stick. It cannot load anything from the network, and the printer link does not work in it. It needs a browser with `DecompressionStream`. Tested in Chrome on macOS.

### 2. Command Line (`drawplate`)

From a built repository checkout (`cargo build --locked --release -p drawplate-cli`, or replace `./target/release/drawplate` with `./scratch/bin/drawplate` from [Try it in 60 seconds](#try-it-in-60-seconds)), run these from the repository root. Every file named here is in the repository or is written by an earlier line, and everything goes into `scratch/`, which git ignores.

```bash
mkdir -p scratch

# A bad file with the loaded materials named, answered as JSON (CI or slicer hook). Exit code 1.
./target/release/drawplate verify fixtures/gcode/mixed-06.gcode \
  --nozzle 0.6 --polymers PLA,PETG,PLA,TPU --json

# Convert a .3mf for the U1, with easy-peel supports. A Bambu / MakerWorld project works the same way.
# Keeps the project's own nozzle size. It refuses another size when the line widths are in millimetres.
./target/release/drawplate convert fixtures/peel_test/peel_test_A_pla_supports.3mf --out scratch/u1_ready.3mf \
  --polymers PLA,PETG,PLA,TPU --enable-supports --promote-support

# Render a 6-panel X-ray PNG of the converted project
./target/release/drawplate preview scratch/u1_ready.3mf --out scratch/xray.png

# Generate the matched A/B Overhang Peel Test pair (Part A normal supports vs Part B PETG release).
# fixtures/peel_test/ holds the archived files: leave it alone.
./target/release/drawplate peel-test --out-dir scratch/peel-test --nozzle 0.6 --polymers PLA,PETG,PLA,TPU

# See what causes the head changes
./target/release/drawplate swap-bill fixtures/gcode/mixed-06.gcode

# Install or check Snapmaker Orca U1 presets + post-slice verification hook
./target/release/drawplate pair-orca --status

# Check a bundled .gcode.3mf package against 21 container/header rules, then run path-vs-mesh fit-check
./target/release/drawplate passport fixtures/judge_kit/bushing_clean.gcode.3mf
./target/release/drawplate fit-check fixtures/judge_kit/bushing_clean.gcode.3mf --project fixtures/judge_kit/bushing_plate.3mf
./target/release/drawplate fit-check fixtures/judge_kit/bushing_tight_hole.gcode.3mf --project fixtures/judge_kit/bushing_plate.3mf

# Run all 18 offline proofs
./target/release/drawplate prove --offline
```

See [`fixtures/judge_kit/README.md`](fixtures/judge_kit/README.md) for the bundled `.3mf` + `.gcode.3mf` test pair (`bushing_clean.gcode.3mf` exits `0`; `bushing_tight_hole.gcode.3mf` exits `1` on `OPENING_TIGHT`). `drawplate fit-check <file.gcode|file.gcode.3mf> [--project <model.3mf>] [--plate 1] [--json]` compares sliced toolpaths against a 3MF mesh before printing (exit `0` clear/caution, `1` problem, `2` `notChecked`, `3` unreadable input; software-proven path-vs-mesh check, never claims physical print fit). [All commands](docs/api.md#4-cli-drawplate).

**CLI exit codes:**

- `0`: `PASS` (verified with complete modeled coverage)
- `1`: `FAIL` (one or more physics or safety violations)
- `2`: `INVALID` or `INCOMPLETE` (bad flags, binary or archive file, or unmodeled custom macro)
- `3`: I/O or runtime error

The CLI reads `.gcode`, `.gcode.3mf`, and `.3mf` projects. Open `.stl` files in the browser workbench, local HTTP API, or MCP server.

### 3. LAN Cockpit (Optional)

**No-build setup (Node.js 20+ only — downloads pre-built `cockpit` + `web/dist` into `~/drawplate` or `$HOME\drawplate`; a newer command from this page upgrades it in place):**

- **macOS or Linux (`bash` or `zsh`):**
  ```bash
  mkdir -p ~/drawplate && cd ~/drawplate && ([ -f web/dist/.cockpit-v0.3.0 ] || (curl -fLo .cockpit.tgz https://github.com/johnathondirstein/drawplate/releases/download/v0.3.0/drawplate-cockpit.tar.gz && tar -xzf .cockpit.tgz && rm -f .cockpit.tgz)) && [ -f web/dist/.cockpit-v0.3.0 ] && node cockpit/server.mjs --printer 192.168.1.50
  ```
- **Windows (PowerShell):**
  ```powershell
  New-Item -ItemType Directory -Force "$HOME\drawplate" | Out-Null; Set-Location -ErrorAction Stop "$HOME\drawplate"; if (-not (Test-Path "web\dist\.cockpit-v0.3.0")) { curl.exe -fLo drawplate-cockpit.zip https://github.com/johnathondirstein/drawplate/releases/download/v0.3.0/drawplate-cockpit.zip; if ($LASTEXITCODE -eq 0) { $ProgressPreference = 'SilentlyContinue'; Expand-Archive -Force drawplate-cockpit.zip .; Remove-Item drawplate-cockpit.zip } }; if (Test-Path "web\dist\.cockpit-v0.3.0") { node cockpit/server.mjs --printer 192.168.1.50 }
  ```

Or from a built repository checkout, watch your U1's four toolheads from this computer:

```bash
node cockpit/server.mjs --printer 192.168.1.50
```

To watch from your phone on the same Wi-Fi, prompt for a PIN of 8 or more characters without saving it in shell history or your parent shell (required for any non-loopback `--host`):

```bash
# macOS or Linux (bash / zsh)
(printf 'PIN, 8 or more characters: '; read -rs DRAWPLATE_PIN; echo; DRAWPLATE_PIN="$DRAWPLATE_PIN" exec node cockpit/server.mjs --printer 192.168.1.50 --host 0.0.0.0)
```

```powershell
# Windows (PowerShell)
$s = Read-Host -AsSecureString 'PIN, 8 or more characters'; $env:DRAWPLATE_PIN = [Net.NetworkCredential]::new('', $s).Password; try { node cockpit/server.mjs --printer 192.168.1.50 --host 0.0.0.0 } finally { Remove-Item Env:DRAWPLATE_PIN -ErrorAction SilentlyContinue }
```

Replace `192.168.1.50` with your printer's address. The cockpit never sends commands to your printer. Besides `GET`, `HEAD` and `POST /auth`, it accepts three local processing routes (`POST /v1/verify`, `/v1/patch`, `/v1/convert`), the recorder switch (`POST /v1/recorder`) and five link routes (`POST /v1/link`, `/v1/sentinel/retry`, `/v1/orca/config`, `/v1/orca/open`, `/v1/orca/slice-verify`), which work only from the computer running it. The Orca routes can open Snapmaker Orca and write project files on that computer. The server uses plain HTTP, so use it only on a network you trust. See [SECURITY.md](SECURITY.md).

The cockpit server also exposes these read-only camera, screen, and recording routes (wire fields verified against a live Snapmaker U1 in [docs/u1-wire-schema.md](docs/u1-wire-schema.md); `/watch` renders live video, touchscreen capture, recorded stills playback, and Undersides camera capture, while recorder arming stays CLI/loopback API-only):

- **Camera proxy** (`/api/camera/snapshot`, `/api/camera/stream`): up to 12 viewers share one connection to the printer's webcam. `--camera-port` defaults to `80`.
- **Calm mode:** while a filament channel reports it is loading or unloading, the live stream is replaced by one still every 2 seconds.
- **Touchscreen capture** (`/api/camera/screen`): PNG captures have the top `12%` cut off on the server (`--screen-mask`). JPEG captures are **not** cut on the server, see [limitations](docs/limitations.md).
- **Flight recorder:** stills at each layer, head swap and pause, plus a telemetry log, in a new folder per print. Start it with `--record <dir>`, or switch it on later with `POST /v1/recorder` (saves to `~/drawplate-recordings`, or `--record-dir`). It never deletes files and stops below 2 GB free.

**Converting and archives through the local API:** `/v1/convert`, the JavaScript SDK and the MCP tool keep the nozzle size a project was saved for, and say which size they used. `convert()` needs a file, or `useShowcase: true` for the built-in sample. `/v1/verify` and `/v1/patch` check one plate at a time and list the plates nobody checked. `/v1/patch?emit=gcode` sends back a file only when the result passes. See [docs/api.md](docs/api.md#5-local-http-api-cockpitservermjs).

If Moonraker disconnects or returns invalid data, the UI shows that it is disconnected and never substitutes recorded demo data.

### 4. MCP Server (Optional)

`cockpit/mcp.mjs` lets an MCP client (an AI assistant) verify, patch, convert, analyze bed topography, translate `.3mf` placement, evaluate 4-head contracts, and audit closed-loop runs over stdio (including a 6-panel X-ray PNG image block on `drawplate_convert_3mf`), plus read live cockpit telemetry via `drawplate_live_snapshot` (read-only, from this computer). It has no file access unless you set `--workspace <dir>` or `DRAWPLATE_MCP_OUT_DIR`.

- **Eight more file tools that never change your file or contact a printer:** `drawplate_surface_promise`, `drawplate_swap_bill`, `drawplate_passport`, `drawplate_asked_vs_got`, `drawplate_fit_check`, `drawplate_my_u1_fit`, `drawplate_shrink` and `drawplate_finish_part`. The last two can save a new file if you ask. They all run the command line program, so build it with `cargo build --locked --release -p drawplate-cli`, unpack a pre-built release binary beside `cockpit/`, or point `DRAWPLATE_CLI` at it.
- **Run audits:** pass `missingRows` when the recorder dropped readings. The audit is then never `VERIFIED`. Start recording before the print: for a job of 10 minutes or more, a log that starts over 2 minutes in, or has a hole that long, is `INCOMPLETE`.

> **Warning:** either setting lets the connected assistant **read and write** files inside that directory, so use a dedicated export folder. See [SECURITY.md](SECURITY.md#mcp-server-cockpitmcpmjs) and [docs/api.md](docs/api.md#6-mcp-server-cockpitmcpmjs).

---

## Live Snapmaker U1 Hardware Proof (Printed & Measured)

![Real Snapmaker U1 underside photo: stock PLA supports left vs Drawplate PETG easy-peel right](web/public/media/peel-real-ab-underside.jpg)

![6x G-code strand cross-section parsed from 78,373 real moves](docs/media/peel-gcode-macro.jpg)

Both bridges above were printed side-by-side on the same Textured PEI plate on a live **Snapmaker U1** (`0.6 mm` hardened steel nozzle, `0.24 mm` layer height, `100` layers, Snapmaker Orca `2.4.3`, Ivory White PLA with Signal Orange PETG HF easy-peel on the right). The `78,373`-move showdown counts below are reported measurements from that live print (source G-code not archived in the repo, and the retained copy's hash differs from the one in the historic receipt) and come from a separate print from the archived A/B `.3mf` fixtures:

| From the live U1 print | Stock Orca (`PLA` on `PLA`) | Drawplate Easy-Peel (`PETG HF` on `PLA`) |
|---|---|---|
| Interface passes & spacing | `2` passes (`Z = 11.52, 11.76 mm`) | `3` solid passes (`Z = 11.52..12.00 mm`, `0.72 mm`) |
| Actual sliced air gap | **`0.24 mm`** (`0.20 mm` setting rounds to 1 empty layer) | **`0.00 mm`** (direct contact on solid PETG shelf) |
| Bridge moves, all layers (`78,373` moves) | `127` `;TYPE:Bridge` moves (`83` on L51, `44` on L84; `240` `Internal Bridge` per side) | **`0` `;TYPE:Bridge` moves** (pure `;TYPE:Bottom surface`; `240` `Internal Bridge`) |
| Live SnapSwap tool changes | `0` | **`10` swaps**, **`11.3 s` median** (`9.0 to 15.6 s`), **`0` errors, `0` retries** |
| Undersides (real underside photo, `9 mm` leg-shadow inset, `1 mm` bead cutoff) | `5.79%` optical image-contrast relief, `65.94%` optical ridge edges | **`3.22%` optical image-contrast relief** (`1.80×` calmer), **`7.16%` optical ridge edges** (`89.1%` lower on same photo*), **`0` orange specks (`0.00 mm²`)** |

*\*Note: Stock and Drawplate raster paths run 90° apart under directional indoor lighting, so edge-score contrast also reflects lighting angle; Undersides opens on this exact photograph at `/watch?view=peel` (`Photo`, `Close-up` 4×, and `Texture` under `What to show`, with the full numeric table under `How we measured this`).*

- **Live Snapmaker Orca 2.4.3 pre-flight catch (4-material PETG-CF + PETG + TPU 95A HF plate; reported live print prep, source slices not archived in repo):** Before printing, Drawplate caught a **`13.18 mm³/s`** TPU volumetric flow spike and a **`70 °C`** bed temperature above the `65.0 °C` TPU softening ceiling. The corrected slice (`PlateB_FINAL_PASS`) cleared both: **`3.99 mm³/s`** (`69.7%` lower peak flow) and **`65 °C`**. That did not solve everything: PETG-CF needs a `70 °C` bed or more on Layer 1 and TPU at most `65 °C`, so the mixed plate still had to be split with `drawplate split`. Testing live slices in Orca 2.4.3 also surfaced a prime-tower shell trap; Drawplate now pins both `wipe_tower_filament` and `prime_tower_wall_extruder` to the model head.

---

## Verified Against Snapmaker Orca 2.4.2

Drawplate's easy-peel `.3mf` exports and G-code verifier are tested against real headless **Snapmaker Orca 2.4.2** (`0.6 mm` Snapmaker U1 profile, `0.24mm Standard @Snapmaker U1 (0.6 nozzle)` base preset overridden to `0.20 mm` layer height, `120` actual layers—archived pre-fix report recorded `121`) on `fixtures/peel_test/`. The saved proof numbers are from Snapmaker Orca 2.4.2 (weight and head-change counts are under [Where it stops](#where-it-stops-honest-boundaries)). A later re-check on 2.4.3 is reported only: its slices are not in the repository.

<details>
<summary>Archived Orca 2.4.2 Part A / Part B fixture breakdown &amp; receipt notes</summary>

- **Part A (`peel_test_A_pla_supports.3mf`, 0.6 mm, `3 mm` prime-tower brim):** `verdict: PASS`, `0` violations. Head 1 PLA prints both the model (`15,169.0 mm³`) and `368.2 mm³` of same-material support interface.
- **Part B (`peel_test_B_petg_release.3mf`, 0.6 mm):** `verdict: PASS`, `0` violations. `;TYPE:` audit proves **Head 2 PETG printed `0.0 mm³` of model features** (`697.3 mm³` support interface, `144.9 mm³` prime tower, `181.9 mm³` prime/brim moves; `isolatedReleaseHeads: [2]`, `contaminatedReleaseHeads: []`), with a `97.9%` PLA prime tower (`8 mm` brim).
- **These are archived results.** The 2.4.2 Part B fixture sets `237 °C` on Head 2, which passes generic PETG verification (`220–270 °C`) but is below the `240 °C` easy-peel PETG release-interface preset / `240–260 °C` RFID spool tag range.
- **Existing `.3mf` with supports off (`--enable-supports --promote-support`):** `verdict: PASS`, `0` violations, Head 2 PETG isolated to support interface (`697.3 mm³` interface, `0.0 mm³` model).

</details>

Snapmaker Orca supports multi-material support interfaces manually across several menus. Drawplate automates overhang inspection, free-head selection from your loaded U1 spools, 0 mm interface profile setup, and post-slice G-code verification (plus `.gcode.3mf` repacking when Direct Send skips post-processing hooks).

---

## Where It Stops (Honest Boundaries)

- **Drawplate never slices and never sends motion commands to your printer.** Keep slicing and sending in Snapmaker Orca.
- **What stays local:** Browser checks run on your computer: no accounts, no cloud uploads, no telemetry. Optional desktop integration transfers files to your local Drawplate server and Snapmaker Orca.
- **Easy-peel trade-off (measured in Snapmaker Orca 2.4.2, 0.6 mm nozzle, 0.20 mm layer height):** On the included bridge test, Part B (PETG release layer) uses **36.0 g** of filament and **6 tool changes** vs. **23.3 g** and **0 tool changes** for Part A (normal PLA supports), driven by the prime tower and its 8 mm brim (`~8.5 g`) plus a larger support body (`5,809` vs. `3,187 mm³`, `~3.3 g`).
- **Model-grounded overhangs:** Supports that land on top of the model itself (highlighted in pale red) should still be checked in Snapmaker Orca before printing.
- **Physical world & peel force:** Drawplate verifies geometry and toolpaths deterministically and measures optical pixel-contrast texture on underside photos in Undersides (not stylus Ra/Rz or physical peel force); real-world bed adhesion, wet filament, clogged nozzles, and physical peel force still depend on live printing. See [docs/limitations.md](docs/limitations.md) for the complete boundary list.
- **Any stock Snapmaker U1, with zero printer changes:** the browser app, CLI, `.3mf` converter and plate splitter. They only read files and never need the printer.
- **Live camera (`/webcam/*`) and touchscreen capture (`/screen/snapshot`):** verified on a U1 running **Extended Firmware (`2.1.2-paxx12-25`)**. They may be unavailable on unmodified stock firmware.
- **CoreXY drift monitoring:** needs TMC2240 stepper telemetry. It is unavailable on `mclib` v2 hardware, and the cockpit says so instead of guessing.

---

## API Surface

Full reference: [`docs/api.md`](docs/api.md).

| Layer | Entrypoint | Use Case |
|---|---|---|
| **Rust crates** | `drawplate-u1-core`, `drawplate-3mf`, `drawplate-contracts` | Embed in slicers, desktop apps, and print-farm tooling |
| **WebAssembly and JavaScript SDK** | `drawplate-wasm`, `web/public/sdk/drawplate.js` | Browser apps |
| **CLI** | `drawplate verify --json` and exit codes `0/1/2/3` | Slicer post-processing hooks, CI gates |
| **Local HTTP API** | `POST /v1/verify`, `/v1/patch`, `/v1/convert`, `GET /v1/printer/status` | Local tools and dashboards |
| **MCP** | `cockpit/mcp.mjs` | AI assistants |

---

## Workspace Layout

```
crates/
  drawplate-contracts/   Shared integer-micron types, 10-polymer limits, U1 hardware specs
  drawplate-3mf/         ZIP/DEFLATE, .3mf, .gcode.3mf and .stl input, 4-head conversion
  drawplate-u1-core/     G-code verifier, closed-loop run auditor, toolpath extractor, X-ray renderer, 18 proofs
  drawplate-wasm/        WebAssembly bindings
  drawplate-cli/         Native CLI (`drawplate`)
cockpit/                 Node.js server, MCP server and tests (no npm dependencies)
web/                     Browser workbench (React, with its own WebGL 2 view)
scripts/                 Snapmaker Orca post-processing hooks, truth gate, offline bundle
fixtures/                Regression fixtures
docs/                    Physics, limitations, API, provenance, maintainer guide
```

---

## Documentation

- [`docs/physics.md`](docs/physics.md): motion semantics, volumetric flow equations, occupancy grid, and 10-polymer limits
- [`docs/api.md`](docs/api.md): SDK, WebAssembly, Rust, CLI, HTTP and MCP reference
- [`docs/limitations.md`](docs/limitations.md): what Drawplate models and does not model
- [`docs/accuracy.md`](docs/accuracy.md): the sealed test of 544 files, what it got wrong, and what it does not show
- [`docs/provenance.md`](docs/provenance.md): licensing and provenance notes
- [`docs/MAINTAINER_GUIDE.md`](docs/MAINTAINER_GUIDE.md): releases, commits, and running the repository
- [`CONTRIBUTING.md`](CONTRIBUTING.md), [`SECURITY.md`](SECURITY.md), [`CHANGELOG.md`](CHANGELOG.md)

---

## License and Trademarks

Dual-licensed under either of:

- **Apache License, Version 2.0** ([LICENSE-APACHE](LICENSE-APACHE))
- **MIT License** ([LICENSE-MIT](LICENSE-MIT))

at your option. Bundled fonts and other third-party components keep their own licenses. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

*Independent community project for Snapmaker U1 owners. Not affiliated with, endorsed, or sponsored by Snapmaker.*
