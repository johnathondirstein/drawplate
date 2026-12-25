#!/bin/bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Draw, slice, label, plant, check and seal one exam set, then the sensitivity steps. Never runs the checker.
#
#   seal.sh [--smoke] <python with manifold3d> <new exam folder> <seed> [new sensitivity folder]
#
# Rehearse first, with --smoke, another seed and other folders: a script fault found after the seal costs the set.
# --smoke (the same as ACCURACY_SMOKE=1) makes 35 files instead of 544, with every recipe, feature and defect.
# draw.py goes on where it stopped; the other steps start over. An existing seal is never overwritten.
set -euo pipefail
if [ "${1:-}" = --smoke ]; then export ACCURACY_SMOKE=1; shift; fi
[ $# -ge 3 ] || { sed -n '3,9p' "$0"; exit 2; }
PY=$1
export ACCURACY_SET=$2 ACCURACY_SEED=$3
: "${SNAPMAKER_ORCA:?Set SNAPMAKER_ORCA to the Snapmaker Orca binary (see fixtures/accuracy/README.md)}"
: "${SNAPMAKER_ORCA_PROFILES:?Set SNAPMAKER_ORCA_PROFILES to the Snapmaker system profile folder}"
export SNAPMAKER_ORCA SNAPMAKER_ORCA_PROFILES
HERE="$(cd "$(dirname "$0")" && pwd)"

orca_pids() {
  { pgrep -x Snapmaker_Orca || true; pgrep -x "Snapmaker Orca" || true; pgrep -x snapmaker-orca || true; } 2>/dev/null | sort -u
}

[ ! -e "$ACCURACY_SET/manifest.sha256" ] || { echo "Already sealed: $ACCURACY_SET"; exit 1; }
before=$(orca_pids)
for step in draw audit bad verify_bad finalize; do
  echo "== $step $(date +%T)"
  "$PY" "$HERE/$step.py"
done
if [ $# -ge 4 ]; then
  echo "== sensitivity $(date +%T)"
  "$PY" "$HERE/sensitivity.py" --build "$4"
fi
after=$(orca_pids)
left=$("$PY" -c 'import sys; b,a=sys.argv[1].split(),sys.argv[2].split(); print(" ".join(sorted(set(a)-set(b))))' "$before" "$after")
echo "== done $(date +%T). Slicer processes left behind by this run: ${left:-none}"
df -h "$ACCURACY_SET"
