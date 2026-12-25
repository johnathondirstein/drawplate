## Summary

- What changed and why:

## Verification

- [ ] `cargo fmt --all --check`
- [ ] `cargo clippy --workspace --all-targets --locked -- -D warnings`
- [ ] `cargo test --workspace --locked`
- [ ] `cargo run -p drawplate-cli -- prove --offline` (18/18)
- [ ] `cargo build -p drawplate-cli && node --test cockpit/test/*.test.mjs` (after the WASM build)
- [ ] `npm --prefix web test`
- [ ] `node scripts/drawplate-truth-gate.mjs --full` (includes `--artifacts` and sealed accuracy recount)
- [ ] WASM build tested (if `drawplate-wasm` or `web/` changed)

## Invariants Checked

- [ ] Zero `unsafe` Rust added
- [ ] Does not silently rewrite user G-code
- [ ] Cockpit remains strictly read-only (zero printer control routes)
- [ ] No third-party copyrighted assets committed
