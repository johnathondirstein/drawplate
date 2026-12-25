---
name: drawplate-zero-drift
description: >-
  Zero-drift empirical verification, fact-registry parity, and multi-agent consensus
  ratchet for Drawplate (Snapmaker U1). Activate before editing docs, Rust physics,
  cockpit camera/telemetry, or web UI, and before any release or audit sign-off.
---

# Drawplate Zero-Drift Ratchet & Multi-Agent Protocol

When rules live only in prose, agents drift and docs go stale. Every invariant in Drawplate is backed by `spec/facts.json` and enforced by `scripts/drawplate-truth-gate.mjs`.

## Procedure

### 1. Ground in `spec/facts.json` First
Before writing code, UI copy, or documentation, read `spec/facts.json` and `AGENTS.md`.
- Every published number (test counts, Orca version, effective layer height, Part A/B grams, Head 2 PETG routing breakdown, measured swap time, photo proof status) originates in `spec/facts.json`.
- If a real build, slice, or live Snapmaker U1 run changes a fact, update `spec/facts.json` first, then update the referencing code/docs/fixtures in the same turn.

### 2. Enforce the Ratchet Law (Never Let an Audit Bug Happen Twice)
Whenever ANY audit (Claude Opus 5.6, Claude Sonnet 5.6, GPT-6.3 Astra, Gemini 4, or live U1 hardware test) discovers an issue:
1. Fix the root cause (not a symptom).
2. Add a permanent automated check:
   - Doc / number / copy / CSP / security mismatch -> add an assertion to `scripts/drawplate-truth-gate.mjs`.
   - Physics / slicer / `.gcode.3mf` parsing bug -> add a regression test in `crates/drawplate-u1-core/` or `crates/drawplate-3mf/`.
   - Cockpit / camera / Moonraker bug -> add a test in `cockpit/test/cockpit.test.mjs`.
3. Never weaken a gate assertion to make a failing check pass.

### 3. Run the Truth Gate Before Claiming Done
- Fast parity + CSP + copy + read-only check (< 1s):
  ```bash
  node scripts/drawplate-truth-gate.mjs
  ```
- After a build, the same plus the built page, worker, SDK and offline copy against one engine:
  ```bash
  node scripts/drawplate-truth-gate.mjs --artifacts
  ```
- Full release gate (Clippy + exact `cargo test` count + 18/18 offline proofs + a fresh WebAssembly and Web build + offline copy + accuracy recount + Cockpit and Web tests):
  ```bash
  node scripts/drawplate-truth-gate.mjs --full
  ```
- After publishing, `--links` opens every public link signed out.
- A change under `crates/` fails the gate until a new sealed set is measured and `spec/facts.json` names the new `accuracy.engineSourceTree`.
- For UI or camera changes, also verify live rendered pages (desktop + mobile, zero console errors, zero horizontal overflow) and inspect real screenshots.

### 4. Multi-Agent Board Agreement
- **Single-writer per lane:** Lead owns `spec/facts.json` and shared contracts; parallel workers take disjoint file scopes.
- **Cross-family disproof:** The authoring model family never certifies its own milestone. Have a second model family inspect raw diffs, test stdout, and screenshots before sign-off.
- **Hardware pre-flight (live U1):** Before anyone uploads or starts ANY print, confirm each of these. A step you could not do counts as failed:
  1. The printer is idle and reports no exception.
  2. Every head the file uses is loaded, and its material, nozzle and RFID limits fit the file. The tag's first-layer temperature counts too.
  3. `drawplate verify` says `PASS`, and you have read its notes (`drawplate pair-orca --status` confirms `paired_ready: true` when slicing through paired Orca presets).
  4. `drawplate my-u1-fit` says the moves and nozzles fit this machine, and when a `.3mf` mesh is available for dimensional/opening/thin-wall/painted-detail parts, `drawplate fit-check` reports no `problem` (remembering `fit-check` is a software-proven path-vs-mesh check, not a physical print-fit guarantee).
  5. Layer 1, with its brim and prime tower, stays inside `[22..248] x [24..248]` and inside the probed `bed_mesh`.
  6. The materials on Layer 1 share a bed temperature. If they do not, use `drawplate split`.
  7. On Textured PEI the first-layer line width is at least 119% of the nozzle, and no elephant-foot or brim-gap note is open.
- **One camera request:** Read the camera only through the cockpit, which keeps at most ONE webcam request open to the printer. Never fetch `/webcam/snapshot.jpg` from the printer while a cockpit runs.
- **Closed-loop post-print receipt:** Log 2-second Moonraker JSONL telemetry during every real U1 print and verify the completed run via `drawplate audit-run`.
