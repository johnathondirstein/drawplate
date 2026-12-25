# Drawplate for Snapmaker U1: 60-Second Verification Walkthrough

Core verification claims are backed by runnable local code and deterministic fixtures, alongside documented live Snapmaker U1 hardware runs. No cloud account, Docker container, or file upload is required.

**Measured once on a sealed set of our own:** right on `495 of 512` counted test files (372 healthy, 140 with a planted defect), with 32 unclear files left out. It found all 140 defects. The 17 wrong answers are false alarms on good plates that mix two materials (14 stacked plates over travel behind the prime tower, and 3 side-by-side PLA-and-TPU plates over prime-tower ramming flow). The files are not in the repository, but the [result table](fixtures/accuracy/README.md) is. [How it was measured, and what it does not show](docs/accuracy.md).

## Fastest proof: your browser, nothing to install

Open [drawplate.dirstein.dev](https://drawplate.dirstein.dev) and press **Try failing demo slice**, a demo file of our own. The same Rust engine runs on your computer as WebAssembly and finds a TPU flow spike. Press **Show the fix** to see the repaired copy pass, with its note. Nothing is uploaded.

If that page does not open, nothing below depends on it: the pre-built CLI block below needs **no Rust or Node**, [step 3](#3-check-a-good-file-and-a-bad-one-on-the-cli-and-see-the-fix-in-the-browser) runs the same checks from source, and [step 5](#5-run-the-browser-app-locally-zero-install-for-end-users) runs the browser app on your own computer.

### Fast CLI proof: pre-built release binary (zero compilers)

From a `git clone` (or `main`-branch ZIP download) of this repository, unpack the latest pre-built CLI from [GitHub Releases](https://github.com/johnathondirstein/drawplate/releases) into `scratch/bin` (ignored by git, so tracked files stay untouched):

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

Expected exit codes in order (`echo $?` in bash/zsh, `$LASTEXITCODE` in PowerShell): `0` (`PASS`), `1` (`FAIL`: `VOLUMETRIC_OVERFLOW` at `12.82 mm^3/s`), `0` (`PASS`: `21/21` `.gcode.3mf` package rules), and `1` (`PROBLEM`: `OPENING_TIGHT` on the `6.00 mm` square socket narrowed to `5.20 mm`). You can also drop `fixtures/judge_kit/bushing_clean.gcode.3mf` straight onto [drawplate.dirstein.dev](https://drawplate.dirstein.dev).

## Step 0. Set up a fresh clone (only for the local steps below)

*(Skip Step 0 if you only want the browser app or the pre-built CLI binary above. Use Step 0 to compile everything from source and run the full `808` Rust + `375` Cockpit + `349` Web test suites.)*

A fresh clone holds no build output, and the first Rust build compiles every dependency. That takes minutes, not seconds, and depends on your computer. Later runs are much faster.

You need Rust 1.89 or newer **installed with [rustup](https://rustup.rs/)**, and Node.js 22.18 or newer. From the repository root:

```bash
# Use rustup's Rust for this terminal window. A Homebrew Rust earlier on PATH cannot build
# WebAssembly and stops with: error[E0463]: can't find crate for `core`
export PATH="$HOME/.cargo/bin:$PATH"

rustup target add wasm32-unknown-unknown
cargo install --locked wasm-bindgen-cli --version 0.2.130

# Build the WebAssembly engine into web/public/pkg
cargo build --locked --target wasm32-unknown-unknown --profile wasm-release -p drawplate-wasm
wasm-bindgen --target web --out-dir web/public/pkg \
  target/wasm32-unknown-unknown/wasm-release/drawplate_wasm.wasm

# Install the web packages and build the web app
npm --prefix web ci
npm --prefix web run build
```

You should see cargo end with `Finished` for the `wasm-release` profile, and the last command print `✓ built in` with a time and then end with a line starting `Emitted SPA routes:`. These warnings are expected and nothing is wrong:

- `wasm-bindgen`: ``the `target_features` custom section is missing, likely due to `strip = true` ``
- newer npm (version 11): `npm warn allow-scripts` lines

Steps 1 and 3 need only Rust. Step 4 and the from-source option in Step 5 need everything above (Step 5 also has a zero-build option that downloads the pre-packaged release bundle).

**Your printer:** the browser, CLI, converter and splitter work with any stock Snapmaker U1 and change nothing on it. Live camera (`/webcam/*`) and touchscreen (`/screen/snapshot`) capture were verified on a U1 running **Extended Firmware (`2.1.2-paxx12-25`)** and may be unavailable on unmodified stock firmware. CoreXY drift monitoring needs TMC2240 stepper telemetry, which `mclib` v2 hardware does not have.

## 1. Run the test suite and 18 offline proofs

```bash
cargo test --workspace --locked
cargo run --locked -p drawplate-cli -- prove --offline
```

Expected result (every `test result:` line says `ok` with `0 failed`):
- All workspace unit and integration tests pass (`808` tests across `drawplate-contracts`, `drawplate-3mf`, `drawplate-u1-core`, `drawplate-wasm`, and `drawplate-cli`, `1` ignored benchmark).
- `Drawplate Offline Proof Suite: 18/18 passed` (including Proof #17 thermodynamic Layer-1 bed-window solver & 1-click `.3mf` plate splitter and Proof #18 Closed-Loop Proof-of-Print auditor & empirical swap-time calibrator).

## 2. Read the archived Snapmaker Orca 2.4.2 easy-peel results (`697.3 mm³` interface, `0.0 mm³` model)

`fixtures/peel_test/orca_2_4_2_verify_proof.json` is an archived result. **Both receipt IDs below are historical: they were made under ruleset 2.** The engine now uses ruleset 5, and the ruleset is part of the ID, so checking these slices today would give different IDs. The sliced G-code is not in the repo, so they cannot be replayed from a checkout. Its Part B slice sets `237 °C` on Head 2 (passing generic PETG `220–270 °C` rules, below the `240 °C` easy-peel release-interface preset / `240–260 °C` RFID spool tag range). It captures Drawplate's Rust verification of real Snapmaker Orca 2.4.2 slices (`Snapmaker U1 (0.6 nozzle)`, `0.24mm Standard` base preset at `0.20 mm` layer height; `3 mm` prime-tower brim on Part A, `8 mm` on Part B) of `fixtures/peel_test/peel_test_model.stl`.

This prints the archived numbers. It reads the saved results and does not check any slice again (needs only Node.js):

```bash
node -e "const p = require('./fixtures/peel_test/orca_2_4_2_verify_proof.json'); for (const [name, r] of Object.entries({ 'Part A': p.partA_plaSupports, 'Part B': p.partB_petgRelease })) console.log(name, r.verdict, r.totalLines + ' lines,', r.toolchangeCount + ' swaps,', r.totalEstimatedGrams.toFixed(2) + ' g,', 'support interface ' + r.featureExtrusion.supportInterfaceProof.totalSupportInterfaceMm3 + ' mm3,', 'Head 2 model ' + r.featureExtrusion.heads[1].modelMm3 + ' mm3')"
```

You should see:

```
Part A PASS 188322 lines, 0 swaps, 23.29 g, support interface 368.234 mm3, Head 2 model 0 mm3
Part B PASS 115483 lines, 6 swaps, 35.98 g, support interface 697.302 mm3, Head 2 model 0 mm3
```

- **Part A (`peel_test_A_pla_supports.3mf`):** `188,322` lines, `120` actual layers (`121` in archived pre-fix report), `0` toolchanges, `23.29 g`, `368.2 mm³` PLA-on-PLA support interface (historical ruleset 2 receipt `sha256:aac34bd7...`).
- **Part B (`peel_test_B_petg_release.3mf`):** `115,483` lines, `120` actual layers (`121` in archived pre-fix report), `6` toolchanges, `35.98 g`, Head 2 PETG puts **`697.3 mm³`** in `;TYPE:Support interface` and **`0.0 mm³`** in the model (`isolatedReleaseHeads: [2]`, `contaminatedReleaseHeads: []`), while Head 1 PLA forms `97.9%` (`6,713.4 mm³`) of the prime tower (historical ruleset 2 receipt `sha256:055ff149...`).

**Live Snapmaker U1 Hardware Proof (reported historical run; separate from archived A/B `.3mf` fixtures; Snapmaker Orca 2.4.3, `0.6 mm` nozzle, `0.24 mm` layers, `100` layers):**
- Printed both bridges side-by-side in `2h 14m 36s` active (`19,092.8 mm` extruded) with **`10` live SnapSwap PLA/PETG swaps (`11.3 s` median, `9.0 to 15.6 s`, `0` errors, `0` retries)**.
- Parsing all `78,373` real G-code moves (source G-code not archived in repo; retained copy hash differs from historic receipt) confirms Stock's `0.20 mm` Z-gap rounds to a full `0.24 mm` empty air layer (`127` `;TYPE:Bridge` moves: `83` on layer `51`, `44` on layer `84`; `240` `Internal Bridge` moves per side), while Drawplate prints `3` solid `0.24 mm` PETG passes (`0.72 mm`, `0.00 mm` gap) with `0` `;TYPE:Bridge` moves.
- Opens directly in `/watch?view=peel` (**Undersides**, `web/public/media/peel-real-ab-underside.jpg`; open `How we measured this` → `Show every number and its limits` for the 2-decimal table): `5.79%` vs `3.22%` optical pixel-contrast relief (`1.80×` calmer image texture, not stylus Ra/Rz or peel force), `65.94%` vs `7.16%` optical ridge edges (same photo), and **`0` orange PETG specks (`0.00 mm²`)**.
- On a real 4-material Orca 2.4.3 plate (PETG-CF + PETG + TPU 95A HF; reported live print prep, source slices not archived in repo), Drawplate caught a `13.18 mm³/s` TPU flow spike and a `70 °C` bed, too hot for TPU, before printing. The corrected slice (`PlateB_FINAL_PASS`) cleared both, at `3.99 mm³/s` and `65 °C`. The Layer-1 bed windows of the mixed plate still did not overlap (`PETG-CF [70..85 °C]` vs `TPU [40..65 °C]`), so it had to be split into separate `.3mf` plates with `drawplate split`.
- `fixtures/hardware_proof/print1_closed_loop_receipt.json` is a recorded, historical hardware receipt summary from Print 1 (not checkout-replayable because raw G-code, `3,751` telemetry rows, and peel receipt JSON are not in the repo). It records the bound `drawplate.run-audit/v1` SHA-256 chain (`verdict: VERIFIED`, `100/100` layers, `0` errors, `10` swaps at `11.3 s` median). Print #1 was checked by the earlier 6-check audit, which had no XY layer-alignment check. Print #2 (next line) has today's 11-check audit and stays `INCOMPLETE` without a physical XY drift measurement.
- `fixtures/hardware_proof/print2_fit_atlas_closed_loop_receipt.json` is the saved receipt from Print #2 (not replayable from a checkout: the G-code and the `3,173`-row printer log are not in the repo). Its verdict is `INCOMPLETE`: `10` of `11` checks passed, and XY layer alignment is unconfirmed because the log does not measure it. The log shows `46/46` layers, `45` head changes (`8.1 s` median, `6.0 to 10.2 s`) and `0` new errors or retries. The print took `96.0` minutes. The slicer had said `95.6` and Drawplate `100.3`, so Drawplate was the one that was wrong. Nobody has inspected the parts yet.

## 3. Check a good file and a bad one on the CLI (and see the fix in the browser)

A 30 mm cube sliced in Snapmaker Orca 2.4.3 with stock presets. Snapmaker's macro blocks are replaced by neutral commands:

```bash
cargo run --locked -p drawplate-cli -- verify fixtures/gcode/stock-pla-cube-pass.gcode
```

Expected result: exit code `0`, a first line starting `[PASS] stock-pla-cube-pass.gcode` and ending `violations=0`. [How the file was made](fixtures/gcode/README.md#how-the-passing-file-was-made).

A file made to be bad (`mkdir -p scratch` on macOS/Linux or `New-Item -ItemType Directory -Force scratch | Out-Null` in Windows PowerShell if `scratch/` does not exist yet):

```bash
cargo run --locked -p drawplate-cli -- verify fixtures/gcode/tpu-spike-06.gcode --receipt scratch/fail.json
```

Expected result:
- Exit code `1` (`FAIL`; `echo $?` in bash/zsh, `$LASTEXITCODE` in PowerShell). The first line starts `[FAIL] tpu-spike-06.gcode`, the head table has `Head 4 (TPU, cap 4.2 mm^3/s)`, and three lines read like `L6749 [VOLUMETRIC_OVERFLOW]: Head 4 volumetric flow 12.82 mm^3/s exceeds qualified cap 4.20 mm^3/s.`
- Exit code `1` is the point of this step: it catches `3` `VOLUMETRIC_OVERFLOW` moves on Head 4 (TPU 95A on 0.6 mm nozzle: `12.82 mm³/s` over the `4.20 mm³/s` conservative safety cap on lines `6749-6751`). Named filament presets have their own limits, listed in [docs/physics.md](docs/physics.md#named-preset-limits).
- Receipt ID (ruleset 5): `sha256:2572d485a929821be68186cf4f7084bf25d3517843e7bc7727a080ad762d8f76` (identical bit-for-bit to the browser WebAssembly engine under `How we measured this` → `Show the receipt and settings` on `/app?sample=tpu-spike` and `Compare receipts` on `/developers`).
- For the browser half, start the server in step 5, open `http://127.0.0.1:7896/app?sample=tpu-spike` and press **Show the fix**. You should see `Fixed copy passed with notes`, `Only 3 lines changed` and a peak of `3.99 mm³/s`.
- The four other `-06` files in `fixtures/gcode/` also print `FAIL`, on purpose: they are cut-off exports. [fixtures/gcode/README.md](fixtures/gcode/README.md) says what each one shows.

Now check a complete `.gcode.3mf` package and compare sliced toolpaths against its `.3mf` mesh (`fixtures/judge_kit/`, software-proven path-vs-mesh check, NOT physically print-tested):

```bash
cargo run --locked -p drawplate-cli -- passport fixtures/judge_kit/bushing_clean.gcode.3mf
cargo run --locked -p drawplate-cli -- fit-check fixtures/judge_kit/bushing_clean.gcode.3mf --project fixtures/judge_kit/bushing_plate.3mf
cargo run --locked -p drawplate-cli -- verify fixtures/judge_kit/bushing_tight_hole.gcode.3mf
cargo run --locked -p drawplate-cli -- fit-check fixtures/judge_kit/bushing_tight_hole.gcode.3mf --project fixtures/judge_kit/bushing_plate.3mf
```

Expected result:
- `passport` prints `[PASS] bushing_clean.gcode.3mf | rules=21 passed=21 failed=0 warnings=0 skipped=0` (exit code `0`).
- `fit-check` on `bushing_clean.gcode.3mf` prints `Plate 1: No problem found in what was checked.` (exit code `0`).
- `verify` on `bushing_tight_hole.gcode.3mf` prints `[PASS]` (`violations=0`, exit code `0`) because every temperature, speed, and melt flow is legal—yet `fit-check` exits `1` (`[PROBLEM] The 6.0 mm square socket is drawn 6.00 mm wide, but the paths leave 5.20 mm, from 0.2 to 4.0 mm up`). Details and SHA-256 digests: [fixtures/judge_kit/README.md](fixtures/judge_kit/README.md).

## 4. Verify local HTTP, MCP, and security invariants

These tests load the WebAssembly engine and the built web app, so finish Step 0 first.

```bash
cargo build --locked -p drawplate-cli   # two Cockpit parity tests run the debug CLI binary
node --test cockpit/test/*.test.mjs
```

Expected result: `375/375` passing, covering read-only HTTP (`405` on mutating methods), DNS-rebinding `403` protection, LAN PIN lock, scoped `--ro-token` Bearer auth, ESP32/WLED Totem, SSE event stream, Home Assistant flat telemetry, live SVG badges, staged U1 file verification, native CLI vs WASM vs HTTP vs MCP receipt parity (including all four solver MCP tools), the eight file tools for assistants, nozzle size kept on conversion, unchecked plates named by `/v1/verify` and `/v1/patch`, `.gcode.3mf` inspection, local Snapmaker Orca bridge handoff/slice-verify, Direct-Send Auto-Sentinel, CoreXY recovery registration drift (`SENTINEL_RECOVERY_REGISTRATION_DRIFT`), `/v1/link` runtime disconnect/reconnect, dual-stack `.local` IPv4/IPv6 failover, camera lock token enforcement, telemetry and flight-recorder behavior against a mock U1, plus real captured Snapmaker U1 RFID/sensor wire-schema parsing.

## 5. Run the browser app locally (zero install for end users)

**No-build option (Node.js 20+ only — downloads pre-built `drawplate-cockpit` once into `~/drawplate` or `$HOME\drawplate`; a newer command from this page upgrades it in place):**

- **macOS or Linux:**
  ```bash
  mkdir -p ~/drawplate && cd ~/drawplate && ([ -f web/dist/.cockpit-v0.3.0 ] || (curl -fLo .cockpit.tgz https://github.com/johnathondirstein/drawplate/releases/download/v0.3.0/drawplate-cockpit.tar.gz && tar -xzf .cockpit.tgz && rm -f .cockpit.tgz)) && [ -f web/dist/.cockpit-v0.3.0 ] && node cockpit/server.mjs --demo --port 7896
  ```
- **Windows (PowerShell):**
  ```powershell
  New-Item -ItemType Directory -Force "$HOME\drawplate" | Out-Null; Set-Location -ErrorAction Stop "$HOME\drawplate"; if (-not (Test-Path "web\dist\.cockpit-v0.3.0")) { curl.exe -fLo drawplate-cockpit.zip https://github.com/johnathondirstein/drawplate/releases/download/v0.3.0/drawplate-cockpit.zip; if ($LASTEXITCODE -eq 0) { $ProgressPreference = 'SilentlyContinue'; Expand-Archive -Force drawplate-cockpit.zip .; Remove-Item drawplate-cockpit.zip } }; if (Test-Path "web\dist\.cockpit-v0.3.0") { node cockpit/server.mjs --demo --port 7896 }
  ```

Or from a built clone (after Step 0):

```bash
node cockpit/server.mjs --demo --port 7896
```

You should see `Mode: RECORDED_DEMO (no printer connection)` and an `Open:` address. Leave it running and press Ctrl+C when you are done.

Open `http://127.0.0.1:7896/` to inspect `/`, `/app` (including in-browser `.gcode.3mf` checking and `*-fixed.gcode.3mf` repacking with updated `.md5` digests), `/developers`, and `/watch`.

The web app has its own tests, which need no browser. Run them in a second terminal, or after you stop the server:

```bash
npm --prefix web test
```

Expected result: `349/349` passing.

To carry the whole app on a USB stick, after the build:

```bash
node scripts/build-offline.mjs drawplate-offline.html
```

You should see `Wrote drawplate-offline.html:` with a size of about 7.2 million bytes, then the size before compression, then `Loads from outside: 0.` It is one HTML file whose own security policy blocks every network load. We opened it from disk in Chrome on macOS, checked the good file from step 3 and saw no network request. It needs a browser with `DecompressionStream`. Other browsers are untested.

**Finish the Part is software-proven, NOT yet physically print-tested.** `drawplate finish-part` rewrites a stopped print for the heads that still work. A separate checker compares every remaining path with the original, and the normal check must also pass. No such file has ever been printed.

## How Drawplate complements Snapmaker Orca (v2.4.x and v2.5.0-alpha)

Snapmaker Orca handles slicing, supports, overhang highlighting inside Support Painting, multi-filament support prompts (v2.4.1+), and third-party `.3mf` import adaptation in v2.5.0-alpha. Drawplate does not replace Orca; it fills the local pre-print verification and safety gap around it:
- Zero-install browser WebAssembly check and `.gcode.3mf` auto-patch/repack (including when Direct Send skips post-processing scripts in Orca 2.4.3).
- Under-part overhang area split (`bed` vs `on-part` in `cm²`) before slicing, paired with post-slice `0.0 mm³` PETG-on-model isolation verification.
- Deterministic G-code physics gate (`VOLUMETRIC_OVERFLOW`, `COLD_EXTRUSION`, `BED_TEMP_DROP`, `MIXED_DIAMETER_FIRMWARE_BLOCKED`, `PRIME_TOWER_CROSSES_PART`, `TARGET_PRINTER_MISMATCH`, PA conflicts, sparse-tower / sentinel sanitization) with reproducible SHA-256 receipts shared across Browser WASM, CLI, HTTP API, and MCP (pass `--inferred-materials live|archive` to `drawplate receipt verify` when checking browser receipts built with inferred materials).
