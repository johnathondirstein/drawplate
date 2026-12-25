# Drawplate for Snapmaker U1 — Multi-Agent Engineering Contract

Every model working in this repository (Gemini 4, Claude Opus 5.6, Claude Sonnet 5.6, GPT-6.3 Astra) MUST obey this contract so code, docs, UI, and empirical proofs never drift.

## 1. Single Source of Truth
- Read `spec/facts.json` and `docs/u1-wire-schema.md` before changing any number, slicer version, test count, proof claim, limitation, or Moonraker/Klipper object name.
- Update `spec/facts.json`, docs, fixtures, and UI together in the same commit. Never edit a published claim in one file and leave another stale.
- Never claim unmeasured physical properties (swap durations, physical peel force, underside photos) until real hardware telemetry or photos are attached in the repo.

## 2. Hard Invariants (Enforced by `scripts/drawplate-truth-gate.mjs`)
- **Zero-Drift Gate:** Run `node scripts/drawplate-truth-gate.mjs --full` before declaring any milestone done. CI builds the engine, the page and the offline copy on every push, runs every test suite, and runs the gate with `--artifacts` and `--counted` against that build.
- **Measured Engine:** The published accuracy belongs to one `crates/` tree (`accuracy.engineSourceTree`). Any change under `crates/` needs a new sealed measurement, and the gate fails until `spec/facts.json` names the new tree.
- **Ratchet Law:** Whenever an audit, user review, or live U1 print catches a bug or doc mismatch, fix it AND add a permanent check to `scripts/drawplate-truth-gate.mjs` or a Rust/Node test so that class of failure can never return.
- **License Firewall (`MIT OR Apache-2.0`):** Zero GPL/AGPL code, zero code copied from PrusaSlicer/OrcaSlicer/Bambu Studio/Klipper. Drawplate shares development history with the owner's private `caliber-forge` project (Phase 2, see `docs/provenance.md`); bring nothing further from it without the owner's approval.
- **Read-Only Printer Contract:** `cockpit/` NEVER sends mutating HTTP commands (`POST`/`PUT`/`DELETE`, `gcode/script`, `print/start`, etc.) to Moonraker, and NEVER has more than one webcam request open to a U1, stream or still (single-upstream fanout only).
- **Zero-Dependency Cockpit & Zero-Upload Web:** `cockpit/` uses Node built-in `node:*` modules only; `web/` has zero external CDNs/fonts/analytics, strict CSP (`style-src 'self'`, zero inline JSX `style={{}}`, zero `.style.*`), and `>= 13px` A11Y floor (`>= 4.5:1` WCAG AA). `web/` intentionally uses Drawplate's established token-driven `.css` stylesheets (overriding generic Tailwind-only / `<= 140`-line `index.css` defaults), and `/watch` intentionally displays explicit `Demo` / `Synthetic` provenance labels whenever recorded demo telemetry is active per `spec/facts.json`.
- **Copy Discipline:** Plain Maker English; zero `"coupon"` (use `"test fit"`, `"fit gauge"`, or `"test sample"`); no unmeasured claims.
- **Mac M5 CPU Headroom:** Cap concurrent heavy builds, test suites, headless browsers, or Orca slice workers at `<= 2` (`CARGO_BUILD_JOBS=2..4`), and prefix heavy builds or slicer batches with `nice -n 10`.

## 3. Multi-Agent Consensus & Cross-Family Disproof
- The model family that authors a change NEVER self-certifies a release milestone (Claude edits are audited by Gemini or GPT-6.3 Astra; Gemini edits by Claude or GPT-6.3 Astra). Pair changes with a cross-family audit grounded in raw files, live stdout, and rendered screenshots.
- Keep `AGENTS.md`, `CLAUDE.md`, `spec/facts.json`, and `.agents/skills/drawplate-zero-drift/SKILL.md` aligned whenever workflow rules evolve.
