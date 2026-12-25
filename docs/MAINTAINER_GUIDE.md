# First-Time Open-Source Maintainer Guide

Welcome to maintaining **Drawplate**! This plain-English cheat sheet covers everyday repo workflows so you never have to guess how commits, pull requests, releases, or issues work.

## 1. Day-to-Day Changes (Branches & Pull Requests)

Avoid committing directly to `main` once the repository is public:

```bash
git checkout -b fix/tpu-flow-message
# make edits, then run the local checks. The last three need the built engine and web app
# (Step 0 of JUDGE_60S_PROOF.md):
cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo build -p drawplate-cli          # the cockpit tests run this binary
node --test cockpit/test/*.test.mjs
npm --prefix web test
node scripts/drawplate-truth-gate.mjs --artifacts

git add -A
git commit -m "fix(verifier): clarify TPU prime-tower tip wording"
git push -u origin fix/tpu-flow-message
```

Open a Pull Request on GitHub, wait for the green **CI** checkmark, and choose **Squash and merge** so `main` stays a clean linear history.

## 2. Cutting a New Release (Automatic Binaries + Notes)

1. Keep `[workspace.package] version = "0.1.0"` in root `Cargo.toml` for releases under receipt ruleset 5 (`drawplate-u1-core` embeds `CARGO_PKG_VERSION` in `FlightCheckClaim`, so changing it changes every published receipt SHA-256). Bump `Cargo.toml` `version` only when introducing a new `RECEIPT_RULESET` and re-sealing published receipt hashes in `spec/facts.json`. Note: if any file under `crates/` changed, measure a fresh sealed accuracy set and update `spec/facts.json` (`accuracy.engineSourceTree`) first so `node scripts/drawplate-truth-gate.mjs --full` passes.
2. Update `COCKPIT_RELEASE` in `web/src/lib/basics.ts` along with the pinned `/releases/download/v0.x.y/` URLs and `.cockpit-v0.x.y` markers in `README.md` and `JUDGE_60S_PROOF.md` (`.github/workflows/release.yml` refuses to build if the pushed git tag differs from `COCKPIT_RELEASE`), and move items from `[Unreleased]` into `[0.x.y] - YYYY-MM-DD` in `CHANGELOG.md`.
3. Tag the release commit and push the tag **before** fast-forwarding `main` so GitHub Releases publishes the binaries and `drawplate-cockpit.{tar.gz,zip}` bundles before the live site links to the new release tag (zero 404 window):

```bash
git tag -a v0.2.1 -m "Release v0.2.1"
git push origin v0.2.1
# Wait for the Release workflow to finish and publish assets, then fast-forward main:
git checkout main && git merge --ff-only feat/your-branch && git push origin main
```

GitHub Actions (`.github/workflows/release.yml`) automatically builds macOS (Apple Silicon), Linux (`x86_64`), and Windows (`x86_64`) CLI binaries plus the pre-packaged `drawplate-cockpit.tar.gz` and `drawplate-cockpit.zip` bundles, smoke-tests them on Linux and Windows PowerShell, packages them with `SHA256SUMS.txt`, and publishes a GitHub Release.

## 3. GitHub Pages (Live Browser Workbench)

Every push to `main` runs `.github/workflows/pages.yml`, which compiles `drawplate-wasm` with `--remap-path-prefix`, builds the web app and publishes `web/dist` automatically. To enable it once on GitHub:
1. Open **Settings → Pages**.
2. Under **Build and deployment → Source**, choose **GitHub Actions**.
3. Under **Custom domain**, enter `drawplate.dirstein.dev`, and point a DNS `CNAME` record for it at `johnathondirstein.github.io`. Turn on **Enforce HTTPS** once the certificate is ready. Then run the workflow again, because a page built before the domain was set looks for its files under `/drawplate/`.

After the repository is public, Pages has run and a release exists, check that every public project link in the README and the judge guide opens for somebody who is not signed in:

```bash
node scripts/drawplate-truth-gate.mjs --links
```

## 4. Triaging Community Issues

- **False positive / false negative G-code reports:** Ask the reporter to attach a minimal 20-line `.gcode` excerpt (our issue template asks for this automatically). Turn it into a unit test in `crates/drawplate-u1-core/src/gcode_verify/tests/` before fixing the code.
- **Security reports:** Never discuss them in public issues; direct reporters to `SECURITY.md` (GitHub Security Advisories).
- **Feature requests:** Protect the core invariants: never auto-rewrite G-code silently and never add mutating printer control routes to `cockpit/server.mjs`.
