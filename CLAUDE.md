@AGENTS.md

Read `AGENTS.md`, `spec/facts.json`, `docs/u1-wire-schema.md`, and `.agents/skills/drawplate-zero-drift/SKILL.md` first. Before declaring any edit finished, run `node scripts/drawplate-truth-gate.mjs --full` (prefix heavy builds/slices with `nice -n 10`, `<= 2` concurrent heavy jobs) and confirm exit code 0. If you cannot run it, say so. Never report it as passed.

Cross-family disproof: Claude-authored release milestones must be audited by a second model family (Gemini 4 or GPT-6.3 Astra), never certified by Claude alone.

Provenance: zero code from PrusaSlicer, OrcaSlicer, Bambu Studio or Klipper. Drawplate shares Phase 2 history with the owner's private `caliber-forge` project, as `docs/provenance.md` says. Import nothing further from it.
