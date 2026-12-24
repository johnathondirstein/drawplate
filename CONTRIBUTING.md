# Contributing to Drawplate

Bug reports with a small failing G-code excerpt, new tests and documentation fixes are welcome.

## Ground rules

1. No `unsafe` Rust. Every crate declares `#![forbid(unsafe_code)]`.
2. Never silently rewrite user G-code. Suggest slicer fixes instead.
3. Never weaken a proof or safety check to turn a test green. Fix the root cause.
4. The cockpit never sends commands, uploads, pauses or cancellations to the printer.
5. Only commit files you made or generated, or whose license allows it. Sliced G-code
   includes slicer profile macros (start, toolchange and end blocks), so remove vendor
   blocks from new fixtures.

## Setup

- A current Rust stable toolchain (1.89 or newer) **installed with [rustup](https://rustup.rs/)**, with
  `rustup target add wasm32-unknown-unknown`. A Homebrew Rust earlier on `PATH` cannot build WebAssembly.
- `cargo install --locked wasm-bindgen-cli --version 0.2.130` (matches `Cargo.lock`)
- Node.js 22.18 or newer (CI uses Node 22; the cockpit itself needs 20 or newer)

## Build

```bash
export PATH="$HOME/.cargo/bin:$PATH"   # use rustup's Rust in this terminal window
cargo build --locked --target wasm32-unknown-unknown --profile wasm-release -p drawplate-wasm
wasm-bindgen --target web --out-dir web/public/pkg \
  target/wasm32-unknown-unknown/wasm-release/drawplate_wasm.wasm
(cd web && npm ci && npm run build)
```

The cockpit uses the engine built into the page (`web/dist/pkg`), so build the page again after
changing the engine.

## Before opening a pull request

Build the WebAssembly module first (above), then run:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo run -p drawplate-cli -- prove --offline
cargo build -p drawplate-cli          # the cockpit tests run this binary
node --test cockpit/test/*.test.mjs
npm --prefix web test
node scripts/drawplate-truth-gate.mjs --artifacts
```

## Adding a safety rule or proof

Include:

1. A test for bad input that is rejected and one for good input that passes.
2. A plain-English label in `CODE_HELP` (`web/src/lib/drawplate.ts`) for any new
   violation code, `reviewSteps` (`web/src/lib/plateChecks.ts`) for any new advisory note,
   or `SPOOL_LABELS` (`web/src/lib/sentinelState.ts`) for any new spool/cockpit check.
3. An update to `docs/physics.md`, and to `docs/limitations.md` if there are known edge cases.

## Commits and licensing

Use [Conventional Commits](https://www.conventionalcommits.org/), for example
`fix(3mf): preserve multi-digit M620 tokens`.

Unless you explicitly state otherwise, any contribution you intentionally submit for
inclusion, as defined in the Apache-2.0 license, is dual licensed as `MIT OR Apache-2.0`,
without additional terms or conditions.
