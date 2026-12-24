// Wave 3: the words shown for head findings and for a slice made for the wrong plate.
import assert from 'node:assert/strict';
import test from 'node:test';
import { SPOOL_LABELS } from '../src/lib/sentinelState.ts';
import { sliceReason } from '../src/lib/verdictScope.ts';

test('the head findings that reach the Sentinel banner have words, not codes', () => {
  for (const code of ['MISSING_LIVE_NOZZLE', 'NOZZLE_DIAMETER_MISMATCH', 'HEAD_CONTRACT_MISMATCH']) {
    assert.match(SPOOL_LABELS[code] ?? '', /^[A-Z][A-Za-z0-9 ]+$/, code);
  }
});

test('a slice held for its plate type says which plate the U1 needs', () => {
  const result = { verdict: 'INCOMPLETE', effectiveSettingsAudit: { blocking: ['currBedType'] } };
  assert.match(sliceReason(result), /Textured PEI Plate/);
});
