# The sealed exam: results, hashes and scripts

These files belong to the second sealed measurement of 24 December 2026. [docs/accuracy.md](../../docs/accuracy.md) says what it shows and what it does not.

| File | What it is |
|---|---|
| `exam-results.csv` | One row for each of the 544 exam files |
| `manifest.sha256` | The SHA-256 of every exam file, written before Drawplate ran on any of them |
| `sensitivity-results.csv` | One row for each of 96 more files: 3 healthy slices and 93 graded faults |
| `scripts/` | The scripts that made the set, checked it and scored it |

The print files are not here. The 544 exam files take about 0.6 GB and hold Snapmaker's own start G-code. So you can count this table again, but you cannot repeat the measurement from a checkout.

## Count the table again

From the repository root. It needs only Python 3:

```bash
python3 fixtures/accuracy/scripts/score.py --recount fixtures/accuracy/exam-results.csv
```

The first line should read `RIGHT: 504/520 = 96.92%   (unsure, not counted: 24)`. Below it the script names every wrong answer and every file that was not counted. The truth gate counts the table too.

## The columns

- `id`, `group`: `E_stock` is one filament, `E_feature` is one filament with one slicer feature on, `E_multi` is two to four heads with one type of filament, `E_mixed` is two materials on one plate, `E_bad` has one planted defect, named at the end of the id. In `E_mixed`, a recipe with `base` and `top` in its name is stacked. The others stand side by side.
- `heads`: how many heads print. For an `E_bad` row, this column and the next describe the file it was made from.
- `prime_tower`: `none`, `inside` the printable area, or `past` it.
- `sealed_label`, `label`: the label when the set was sealed, and the label that was scored. They are the same in every row.
- `kind`: the planted defect. Empty for a file without one.
- `base`: the row a defect was planted in. Empty for `impossible_bed_mix`, which was sliced that way.
- `path`: where the file was in the set, as in `manifest.sha256`. The cut-off files are plain `.gcode`. All others are `.gcode.3mf`.
- `verdict`: what Drawplate said.
- `codes`: the codes in the list Drawplate printed. Failures and notes are mixed, so a `PASS` row can have codes. The list shows at most ten failures, so in 6 rows a code from `failures` is missing here.
- `failures`: every code that made the file fail. The count of matching reasons uses this column.
- `how_made`: the presets, the shape in mm and the edit.

This table joins the sealed list of files with the saved answers. `heads` and `prime_tower` were added from the set's own records. Quoted G-code lines from the slices and long lists of line numbers were cut from `how_made`. Nothing else was changed.

`manifest.sha256` is the original file, unchanged. Its last seven lines are the hashes of the set's own records, which are not here. One of them is the sealed list, `results.csv`, so `exam-results.csv` has a different hash.

In `sensitivity-results.csv`, `answer` says `Warning` where Drawplate passed the file with a new note.

## Make a set of the same kind

You need Snapmaker Orca 2.4.3 with its U1 presets and Python 3 with `manifold3d`. The scripts stop when less than 6 GB of disk space is free. They slice on your computer and never contact a printer.

```bash
export SNAPMAKER_ORCA="<the Snapmaker Orca program>"
export SNAPMAKER_ORCA_PROFILES="<Snapmaker Orca's settings folder>/system/Snapmaker"
SET="<a new empty folder outside this repository>"
SEED="my-own-seed"   # another seed draws other files

# Draws, slices, labels, plants the defects, checks them and seals the set. Never runs Drawplate.
bash fixtures/accuracy/scripts/seal.sh python3 "$SET" "$SEED" "$SET-graded"

# Measures it once.
ACCURACY_SET="$SET" ACCURACY_SEED="$SEED" \
  python3 fixtures/accuracy/scripts/score.py target/release/drawplate "$SET-score.json"
python3 fixtures/accuracy/scripts/sensitivity.py --score target/release/drawplate "$SET-graded"
```

The last command writes `sensitivity-results.csv` into the folder you are in. Add `--smoke` right after `seal.sh` to rehearse with 35 files first.

With our seed, `exam-v2-20261224`, you get the same plan: the same shapes, sizes and presets. You do not get the same bytes, because the slicer writes the time into each file.

The first sealed exam (400 files, seed `exam-20261224`) was made with an earlier version of these scripts. `score.py` still holds the label decisions of that exam, and they are not used for this one.

Licence: MIT OR Apache-2.0, like the rest of the repository.
