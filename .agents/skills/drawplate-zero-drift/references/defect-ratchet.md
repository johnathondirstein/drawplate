# Drawplate Compounding Defect Ratchet

Every bug caught by an audit, cross-family review, or live Snapmaker U1 run is logged here and permanently locked out by an automated check in `scripts/drawplate-truth-gate.mjs`, Rust tests, or `cockpit/test/*.test.mjs`.

## Slicer & Physics Engine (`crates/`)
1. **Scalar `filament_max_volumetric_speed` Broadcast:** Snapmaker Orca 2.4.3 emits scalar/single-value speed comments on multi-polymer headers; never overwrite per-head presets with slot-0 values. Honor named `@U1` presets (`PLA Matte`, `PETG HF`, `TPU 95A HF`, `TPU 90A`, `PLA Silk`) while letting explicit lower limits win.
2. **`; CP TOOLCHANGE UNLOAD` Tip-Shaping Ramming:** Valid prime-tower unload pulses are bounded (`<= 25.0 mm³`, rigid `<= 45 mm³/s`, HF TPU `<= 15 mm³/s`, TPU 90A/PEBA `<= 5 mm³/s`) and excluded from printing `peak_flow_mm3_s`.
3. **Transparent `.gcode.3mf` CLI Unpacking:** `drawplate verify` unpacks sliced `.gcode.3mf` archives while still rejecting unsliced `.3mf` and arbitrary ZIPs as `BINARY_OR_ARCHIVE_INPUT`.

## Docs, Facts & Site-Truth (`spec/facts.json` + `scripts/drawplate-truth-gate.mjs`)
4. **Effective Layer Height Precision:** Disclose `0.20 mm` effective layer height (`120` layers on `24 mm` bridge) alongside the `0.24mm Standard` base profile name across `README.md`, `JUDGE_60S_PROOF.md`, and `web/src/data/orcaProof.ts`.
5. **Part B Mass & PETG Routing Accuracy:** State both mass drivers (prime tower/brim ~`8.5 g` + larger support body `5,809` vs `3,187 mm³` ~`3.3 g`) and never claim PETG goes "exclusively" to support interface (state `0.0 mm³` model + disclose tower/prime).
6. **Zero Unmeasured Hardware Claims:** Never ship unmeasured swap timing strings (`"5s swap"`) in code or exported `.3mf` metadata.
7. **Synthetic Demo Honesty:** Label `cockpit/demo/recorded-four-head.json` explicitly `"Synthetic"` to match `docs/provenance.md` and `/watch`.
8. **Exact Test Counts:** `spec/facts.json`, `JUDGE_60S_PROOF.md`, `cargo test`, `node --test cockpit/test/*.test.mjs`, and `npm --prefix web test` must match exactly.
   - **Receipts name their rules:** the ruleset in `receipt.rs`, `spec/facts.json` and the docs must agree, and archived receipts carry the ruleset they were made under.
   - **Credits and docs keep up:** every direct Rust dependency is in `THIRD_PARTY_NOTICES.md` and `docs/provenance.md`, every assistant tool is in `docs/api.md`, and no readable document holds a personal folder path.
   - **No vendor macros in fixtures:** a `.gcode` file in `fixtures/gcode/` may hold only G, M and T commands and the few the slicer writes itself.

## Live Snapmaker U1 Hardware & Camera (`cockpit/` + `docs/u1-wire-schema.md`)
9. **`SM_PRINT_AUTO_FEED` & `preload_finish` Trap:** A G-code `PASS` verifies the file, not physical spool load state (`preload_finish` pauses on runout vs `load_finish`). `/watch` pre-flight holds on `preload_finish` and requires `load_finish` (or `wait_insert` + `disable_auto` + `filament_detected: true` for direct-feed TPU).
10. **Verified Live U1 Klipper Object Names:** Query `filament_motion_sensor e0_filament..e3_filament` (not `filament_switch_sensor`), `filament_detect`, `print_task_config`, and `extruder*.nozzle_diameter` per `docs/u1-wire-schema.md`.
11. **Single-Upstream Camera & Calm Mode:** Never open duplicate simultaneous camera streams to a U1; drop to slow stills during filament feed motion (`calm mode`) and enforce cross-process locking + circuit breaker.
12. **Zero-Drift UI & CSP:** Zero inline JSX `style={{}}`, zero `.style.*`, zero external CDNs, zero `"coupon"` wording, and read-only printer contract enforced on every cockpit module.
13. **Untrusted 3MF/G-Code Resource Bounds & Signed-In Orca Pairing:** `fit_check` bounds spatial-grid incidences (`Grid::new` coarsening before `u32` prefix sum), expanded split-paint bytes (`MAX_TOTAL_PAINT_BYTES = 32 MiB`), per-face/per-plate paint leaves (`4,096` / `1M` WASM, `4M` native), per-layer outline samples (`300K` WASM / `500K` native), and minimum layer height (`1e-3 mm`), failing closed into `notChecked` (exit `2`) rather than panicking or truncating silently; `pair-orca` prioritizes active signed-in `Snapmaker_Orca.conf` `app.preset_folder` over `user/default/process`.
