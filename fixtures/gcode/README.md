# Bundled G-code files

One file is a whole slice and prints `PASS`. The other five print `FAIL` on purpose: four are cut-off exports and one has a flow spike.

| File | What it shows | Verdict and exit code |
|---|---|---|
| `stock-pla-cube-pass.gcode` | A 30 mm cube sliced in Snapmaker Orca 2.4.3 with stock presets. Every line of the cube is there. Snapmaker's macro blocks are replaced by neutral commands. | `PASS`, 0: no violations |
| `tpu-spike-06.gcode` | A TPU flow spike on Head 4 (12.82 over a 4.20 mm³/s cap, lines 6749 to 6751). The file is complete. | `FAIL`, 1: `VOLUMETRIC_OVERFLOW` three times |
| `pla-06.gcode` | A cut-off export | `FAIL`, 1: `PROGRAM_TRUNCATED`, `LAYER_COUNT_MISMATCH` |
| `petg-06.gcode` | A cut-off export | `FAIL`, 1: the same two |
| `petgcf-06.gcode` | A cut-off export | `FAIL`, 1: the same two |
| `mixed-06.gcode` | A cut-off export. With the materials named (`--nozzle 0.6 --polymers PLA,PETG,PLA,TPU`) it also shows a PLA and PETG first layer that no single bed temperature suits. | `FAIL`, 1: the same two. With the materials named, also `IMPOSSIBLE_BED_WINDOW` once and `EXCESSIVE_TEMPERATURE` twice |

To check one, from the repository root:

```bash
cargo build --locked --release -p drawplate-cli
./target/release/drawplate verify fixtures/gcode/stock-pla-cube-pass.gcode
```

## How the passing file was made

- Slicer: Snapmaker Orca 2.4.3, run from its command line, on 23 December 2026.
- Printer preset: `Snapmaker U1 (0.4 nozzle)`.
- Process preset: `0.20mm Standard @Snapmaker U1 (0.4 nozzle)`.
- Filament preset: `Snapmaker PLA SnapSpeed @U1 0.4 nozzle` on all four heads. Only Head 1 prints.
- Model: a plain 30 mm cube.
- The presets are the ones installed with the slicer, each with its inherited values merged into one file. We changed no setting. We only chose the bed type, `Textured PEI Plate`. The slicer itself wrote two print settings that differ from the preset files: `enable_prime_tower` is 0 (preset: 1) and `overhang_totally_speed` is 10 (preset: 50). The head colour it wrote, `extruder_colour`, also differs from the preset.
- We took `Metadata/plate_1.gcode` out of the sliced `.gcode.3mf` and replaced Snapmaker's macro blocks with minimal neutral commands:
  - The start block now homes, heats the bed to 65 °C and Head 1 to 220 °C, and picks Head 1. The purge line went with it.
  - The end block now turns the heaters and the fan off.
  - The two camera commands before each layer are gone.
  - The `*_gcode` settings at the end of the file say the same. Those with nothing left are empty.
- The slicer's moves, comments, totals and other settings stay. Its filament total still counts the purge line we removed.
- SHA-256 of the file here: `37cd3e1e10097524e3e690efb725bdcae5b363d0bff1b7796ad9e4bf378223e3`.

It has not been printed. It is test data.

## The other files

`tpu-spike-06.gcode` was made by Drawplate to trigger the flow check. It is not a slicer export.

`pla-06`, `petg-06`, `petgcf-06` and `mixed-06` are the first 2 layers of 20-layer Snapmaker Orca 2.4.2 exports. Their headers still say 20 layers, so Drawplate reports the file as cut off. Their start and tool-change macros were also removed (see [provenance](../../docs/provenance.md)). They are test data, not files to print.

## The fit gauge on the website

The slice behind the front page is not in this folder. It is `web/public/demo/fit-gauge.gcode.gz`, because the website loads it. It is a real print of ours, 46 layers in PLA and PETG with 0.6 mm nozzles, sliced in Snapmaker Orca 2.4.3 on 24 December 2026.

- Verdict: `PASS`, 0, with the note `PRIME_TOWER_OUTSIDE_MESH`. The prime tower reaches 14.8 mm outside the box around the parts, which is the area the printer is asked to probe.
- We tried to print it once and layer 1 tore. That is our report. There is no log of it here.
- `Move prime tower` in Studio shifts the tower 10.606 mm left and 14.808 mm to the front, and then 0 mm of it is outside. Nobody has printed the moved copy.
- Snapmaker's macro blocks are replaced by neutral commands and the preview pictures are gone, as in the passing file above. `BED_MESH_CALIBRATE` stays.
- SHA-256 of the unpacked file: `b169aa3ea71ef948dae8abb5c6b00b2cc9ddd4d23dbb97fd0461e9d0ffe12913`.

```bash
mkdir -p scratch
gunzip -c web/public/demo/fit-gauge.gcode.gz > scratch/fit-gauge.gcode
./target/release/drawplate verify scratch/fit-gauge.gcode
```

## Check the rest of a cut-off file

The tests check the rest of an excerpt by correcting its layer count first. You can do the same on a copy. The file in this folder is not changed.

```bash
mkdir -p scratch
sed -e 's/^; total layer number: 20$/; total layer number: 2/' -e 's/TOTAL_LAYER=20 /TOTAL_LAYER=2 /' \
  fixtures/gcode/pla-06.gcode > scratch/pla-2-layers.gcode
./target/release/drawplate verify scratch/pla-2-layers.gcode --nozzle 0.6 --polymers PLA,PLA,PLA,PLA
```

You should see a first line starting `[PASS] pla-2-layers.gcode` with `violations=0`, and exit code 0. The materials and nozzle are named on the command line because the excerpt does not list them.
