#!/usr/bin/env bash
# Snapmaker Orca / OrcaSlicer post-processing hook for Drawplate for Snapmaker U1.
# Add this script path under: Process -> Others -> Post-processing Scripts.
# Verifies the sliced G-code locally, stamps the deterministic Flight-Check Receipt
# when it passes, and exits non-zero on physics violations. On any other result
# --stamp also takes an old receipt out of the file.
set -euo pipefail

if [ "$#" -lt 1 ]; then
  echo "Usage: orca-postprocess.sh <sliced.gcode> [extra drawplate verify flags...]" >&2
  exit 2
fi

GCODE_PATH="$1"
shift

# Orca starts hooks with a short PATH, so look next to this script before searching it.
# pair_orca.rs resolves the verifier in the same order.
SCRIPT_DIR="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"
VERIFIER=""
for candidate in \
  "${DRAWPLATE_BIN:-}" \
  "$SCRIPT_DIR/../drawplate" \
  "$SCRIPT_DIR/drawplate" \
  "drawplate" \
  "$SCRIPT_DIR/../target/release/drawplate" \
  "$SCRIPT_DIR/../target/debug/drawplate"; do
  [ -n "$candidate" ] || continue
  # A bare name is searched on PATH.
  found="$(command -v -- "$candidate" 2>/dev/null)" || continue
  if [ -f "$found" ] && [ -x "$found" ]; then
    VERIFIER="$found"
    break
  fi
done

if [ -z "$VERIFIER" ]; then
  echo "drawplate binary not found (set DRAWPLATE_BIN or run cargo build --release -p drawplate-cli)." >&2
  exit 3
fi

"$VERIFIER" verify "$GCODE_PATH" --stamp --orca "$@" >&2
