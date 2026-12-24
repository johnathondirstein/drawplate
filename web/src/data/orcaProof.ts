/**
 * Verified Snapmaker Orca 2.4.2 sliced outputs from
 * `fixtures/peel_test/orca_2_4_2_verify_proof.json`.
 *
 * Every number below comes from running Drawplate's Rust verifier directly on
 * real Snapmaker Orca 2.4.2 `.3mf` slices of `peel_test_model.stl` on the
 * `Snapmaker U1 (0.6 nozzle)` profile (`0.24mm Standard` base preset overridden to
 * `0.20 mm` layer height, `120` actual layers—archived pre-fix report recorded `121`;
 * `3 mm` prime-tower brim on Part A, `8 mm` on Part B).
 * Both receipt IDs are historical. They were made under ruleset 2, and the engine now uses ruleset 5.
 * These numbers verify the sliced toolpaths; physical peel force requires a live print.
 */
export const ORCA_PEEL_PROOF = {
  slicer: 'Snapmaker Orca 2.4.2',
  machineProfile: 'Snapmaker U1 (0.6 nozzle)',
  processProfile: '0.24mm Standard @Snapmaker U1 (0.6 nozzle)',
  primeTowerBrimMm: 8,
  receiptRuleset: 2,
  partA: {
    file: 'peel_test_A_pla_supports.3mf',
    verdict: 'PASS' as const,
    receiptId: 'sha256:aac34bd7ccfcf629a3f316db60a083e61f17f32b607dad03804f0aaf2756a461',
    totalLines: 188322,
    layerCount: 120,
    archivedReportedLayerCount: 121,
    primeTowerBrimMm: 3,
    toolchangeCount: 0,
    totalGrams: 23.29,
    head1ModelMm3: 15169.0,
    head1SupportBodyMm3: 3187.2,
    head1SupportInterfaceMm3: 368.2,
    head2SupportInterfaceMm3: 0.0,
    head2ModelMm3: 0.0,
  },
  partB: {
    file: 'peel_test_B_petg_release.3mf',
    verdict: 'PASS' as const,
    receiptId: 'sha256:055ff149604e667ee8480c4fafab1c7d2cd243b43337aa9f275e06d54c95d110',
    totalLines: 115483,
    layerCount: 120,
    archivedReportedLayerCount: 121,
    primeTowerBrimMm: 8,
    toolchangeCount: 6,
    totalGrams: 35.98,
    head1ModelMm3: 15169.0,
    head1SupportBodyMm3: 5809.0,
    head1SupportInterfaceMm3: 0.0,
    head1PrimeTowerMm3: 6713.4,
    head2ModelMm3: 0.0,
    head2SupportBodyMm3: 0.0,
    head2SupportInterfaceMm3: 697.3,
    head2PrimeTowerMm3: 144.9,
    primeTowerPlaSharePct: 97.9,
    isolatedReleaseHeads: [2] as const,
    contaminatedReleaseHeads: [] as const,
  },
} as const;
