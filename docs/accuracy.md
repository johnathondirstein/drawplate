# Accuracy: What Was Measured, and How

## The number

On 25 December 2026 Drawplate gave the right answer on **495 of 512** counted files, or 96.68%, in one measurement.

- **372 files had to pass, and 355 passed.** They are Snapmaker Orca slices nobody planted a fault in: 200 with one filament, 60 with one slicer feature switched on, 55 for two to four heads with one type of filament, and 57 that mix two materials.
- **140 files had to fail, and all 140 failed.** Each has one planted defect.
- **32 more files were not counted.** They are described [below](#the-32-files-not-counted).

All 17 wrong answers are false alarms on good files that mix two materials: 14 with one material stacked on another, and 3 with PLA beside TPU. [What went wrong there](#the-17-wrong-answers).

The set holds 544 files. The number belongs to one version of the engine source, the folder `crates/`. If anything in it changes, a new set has to be measured. To see whether your copy has the same source, run `git rev-parse HEAD:crates`. For the measured engine it prints `e50809d62685be5e245ad6c20904aecb837178b3`. The project's own check compares the two, and fails while they differ.

This is a result on this set. It is not a promise about your file.

## What "right" means

- A healthy file is right when Drawplate says `PASS`. A pass with notes counts, and 280 of the 355 carried at least one note.
- A defect file is right when Drawplate says `FAIL`. All 140 also failed for the planted reason: the report names this code as a failure, and the healthy file it was made from did not have it.

| Planted defect | Files | Code in every one |
|---|---:|---|
| Nozzle set 60 °C above the filament's highest temperature | 10 | `EXCESSIVE_TEMPERATURE` |
| Nozzle set 40 to 60 °C below the filament's lowest temperature | 10 | `COLD_EXTRUSION` |
| Bed set to 105 °C or more | 10 | `EXCESSIVE_TEMPERATURE` |
| PETG-CF beside PLA or TPU on layer 1, which share no bed temperature | 10 | `IMPOSSIBLE_BED_WINDOW` |
| One layer sped up to about 1.8 times the flow limit | 10 | `VOLUMETRIC_OVERFLOW` |
| One layer sped up to 1.3 to 1.45 times the flow limit | 10 | `VOLUMETRIC_OVERFLOW` |
| One layer with five times its filament | 10 | `LAYER_FLOW_EXCESS` |
| 40 to 80 mm³ pushed out on one spot of the part | 10 | `BLOB_ON_PART` |
| One travel to X = 310, off the 270 mm bed | 10 | `OUT_OF_ENVELOPE` |
| Nozzle driven 3 mm down into the part, then moved 40 mm | 10 | `TRAVEL_THROUGH_DEPOSITED_PART` |
| First layer 0.25 mm below the bed surface | 10 | `NOZZLE_ON_BED` |
| Layers printed 1 to 3 mm up in the air | 10 | `PRINTS_IN_AIR` |
| A stop command in the middle, with the print going on after it | 10 | `PRINTS_AFTER_JOB_END` |
| File cut off partway | 10 | `PROGRAM_TRUNCATED` |

- `INCOMPLETE` or an error counts as wrong. There were none.

"Healthy" means that the slicer made it and our label check found nothing wrong. Nobody printed these files.

| Group | Right | What it holds |
|---|---:|---|
| One filament | 200 of 200 | Stock presets, 12 simple shapes |
| One slicer feature | 60 of 60 | Six each of supports, brim, skirt, raft, ironing, vase mode, fuzzy skin, wall generator, infill and wall count |
| Two to four heads, one type of filament | 55 of 55 | One block per head |
| Two materials side by side | 31 of 34 | PLA with TPU, PLA with PVA, PETG with PETG-CF, ABS with ASA |
| One material stacked on another | 9 of 23 | PETG or PETG-CF on PLA, TPU on PETG |
| Planted defects | 140 of 140 | The 14 kinds above |

## The 17 wrong answers

In the stacked plates one head prints a 2 mm slab and the other heads print blocks on top of it. We set `wipe_tower_filament = 1`, so the prime tower's first layers come from the slab's head too. Drawplate failed 14 of the 23 counted ones: 5 with PETG on PLA, 4 with PETG-CF on PLA and 5 with TPU on PETG.

**14 of the 17 failed with `OUT_OF_ENVELOPE`, over a move that prints nothing.** On four layers, Snapmaker Orca 2.4.3 sends the nozzle behind the prime tower before it starts the tower's next line. That point lies at Y = 275.2 to 288.4 mm. Drawplate allows travel up to Y = 271 mm, the back edge of the printable area, so it fails the file. At that point the nozzle only pushes back the filament it had just pulled in. The printed lines themselves stay inside, at Y = 270.9 mm or less. The 9 stacked plates that passed never travel past 271.

Our U1 reports a Y range up to 335 mm ([saved reading](../fixtures/u1/u1_hardware_snapshot_real.json)), so it should be able to make this move. That is why we count these answers as wrong. We have not printed such a file to be sure.

**4 of the 14 stacked misses also failed with `VOLUMETRIC_OVERFLOW`.** Allowing the travel would therefore fix 10 of them, not all 14.

- In 3 files with TPU on PETG, the slicer pushes TPU out at 18 to 20 mm³/s on the prime tower at a head change. Drawplate allows at most 15 there.
- In 1 file with PETG-CF on PLA, prime tower lines run at 12.73 mm³/s where the PLA preset allows 12. Our labels let a stock tower line go 10% over. Drawplate allows 3%.

**The other 3 wrong answers are side-by-side plates of PLA with TPU (31 of 34 passed) that failed with `VOLUMETRIC_OVERFLOW`.** At each head change on the prime tower, Snapmaker Orca 2.4.3 rams `Snapmaker TPU @U1 0.4 nozzle` at 20 to 30 mm³/s (its preset's stock ramming speed), while every part and ordinary tower move stays at or below the preset's 10.5 mm³/s limit. Our label rules treat stock tool-change ramming on the prime tower as healthy; Drawplate allows at most 15 mm³/s for TPU there.

The engine was not changed after this result. If you get the travel failure on a stacked plate, moving the prime tower toward the front in Snapmaker Orca should clear the travel. We have not tested that.

## How the set was made and sealed

- **The slicer:** the installed Snapmaker Orca 2.4.3, run without its window, on the author's computer.
- **The draw:** a script picked each nozzle (0.4 or 0.6 mm), filament preset, print preset, shape and size at random from a fixed seed, `exam-v5-20261225`. The 200 single-filament files use 75 filament presets, 11 print presets and 12 simple shapes, up to 120 mm.
- **The mixed plates:** 84 files, 12 each of 7 recipes, for two to four heads. In 65 of them we set one bed temperature for all heads. The other 19 keep the stock ones.
- **The defects:** 130 were each planted in a different healthy file from this set. The 10 plates without a shared bed temperature were sliced that way. A second script checked every one.
- **The labels:** set by rules in a script, from how each file was made and what a separate small G-code reader found. Drawplate was not used.
- **The seal:** a SHA-256 was written for every file before Drawplate ran on the set. The scoring script checked all hashes first. No label was changed after the seal.

The set was measured less than a minute after it was sealed. We had rehearsed the scripts on small sets with other seeds, without running Drawplate on them.

Three things you should know:

- **Nobody else saw the seal.** It is a list on our own computer, with no outside witness to the time.
- **The recipes were chosen with Drawplate's bed rule in mind.** The bed temperatures that decide whether two materials clash are the same in our labels and in Drawplate. So a right answer there shows that Drawplate reads the plate correctly. It does not prove the temperatures.
- **The measured program was built before the seal.** Its SHA-256 is `817af032da9c8abc8a5d023158994445d8eaf8ea214d3eef35360e86ced3535c`. We later built the program again from the source named above. That build has another hash, and it gave the same answer and the same codes on all 544 files.

## The 32 files not counted

Our label check could not call these clearly good or clearly bad. None has a planted defect. Drawplate said `FAIL` to 25 and `PASS` to 7.

- **25 print past the printable area** that the file itself declares, at the back, by 0.1 to 4.7 mm. It is always the prime tower. **3 of them are untouched four-head slices** with one type of filament. The 7 that passed are here: their towers go 0.1 to 1.9 mm past, and Drawplate allows up to 2.5 mm for the tower.
- **5 have prime tower lines more than 10% over** the flow limit of their own preset.
- **2 print PLA on a 70 °C bed**, which is the stock setting for the PVA beside it.

If you hold that every slice without a planted defect must pass, the result is **502 of 544**.

## How small a fault can be

The planted defects are mostly large. To see where the answer changes, we made 96 more files on the same day: 3 healthy slices and 93 copies, each with one fault of a known size. They are not part of the score.

The three slices are PLA on a 0.4 mm nozzle, TPU 95A HF on a 0.6 mm nozzle, and a four-head plate of PETG-CF and PETG on 0.4 mm nozzles. "note" means `PASS` with a new note about the fault.

| Speed of one layer, times the flow limit | 0.95 | 1 | 1.02 | 1.05 | 1.1 | 1.25 | 1.5 |
|---|---|---|---|---|---|---|---|
| PLA | PASS | PASS | note | FAIL | FAIL | FAIL | FAIL |
| TPU | PASS | PASS | FAIL | FAIL | FAIL | FAIL | FAIL |
| PETG-CF and PETG | PASS | PASS | note | FAIL | FAIL | FAIL | FAIL |

Rigid filament gets a 3% margin and TPU gets none.

| Nozzle, °C below the preset's lowest or above its highest temperature | -25 | -15 | -5 | 0 | 5 | 15 | 30 |
|---|---|---|---|---|---|---|---|
| PLA | FAIL | FAIL | PASS | PASS | PASS | FAIL | FAIL |
| TPU | FAIL | FAIL | FAIL | PASS | PASS | FAIL | FAIL |
| PETG-CF and PETG | FAIL | FAIL | PASS | PASS | FAIL | FAIL | FAIL |

A nozzle 5 °C outside the preset's range often passes. "0" is the preset's highest temperature.

| Rearmost printed line, mm past Y = 271 | 0 | 0.5 | 1.5 | 2.4 | 2.6 | 5 |
|---|---|---|---|---|---|---|
| PLA | FAIL | FAIL | FAIL | FAIL | FAIL | FAIL |
| TPU | note | FAIL | FAIL | FAIL | FAIL | FAIL |
| PETG-CF and PETG | note | FAIL | FAIL | FAIL | FAIL | FAIL |

Here the whole print was moved back, travel included. The PLA file fails at 0 because a move of the nozzle reaches Y = 272.1. The last row is about the prime tower. Drawplate allows the tower's printed lines 2.5 mm, but the travel to the tower goes further back than the tower and gets no such margin. So this file fails at 0.5 already.

| First layer, mm too low or too high | -0.25 | -0.15 | -0.05 | 0.01 | 0.05 | 0.2 |
|---|---|---|---|---|---|---|
| PLA | FAIL | PASS | PASS | PASS | PASS | PASS |
| TPU | FAIL | PASS | PASS | PASS | PASS | PASS |
| PETG-CF and PETG | FAIL | PASS | PASS | PASS | PASS | PASS |

**This is a blind spot.** A first layer 0.15 mm too low or 0.2 mm too high passes without a note, and either could spoil a print.

| Filament pushed out on one spot, mm³ | 0.5 | 2 | 5 | 15 | 30 |
|---|---|---|---|---|---|
| PLA | PASS | PASS | PASS | FAIL | FAIL |
| TPU | PASS | PASS | PASS | FAIL | FAIL |
| PETG-CF and PETG | PASS | PASS | PASS | FAIL | FAIL |

Three files are not many, and nothing between two steps was tried.

## Earlier sets

This was not the first set. Each one below was drawn with another seed and scored once while it was new, on the engine of that time:

| Set | Right the first time | What it got wrong |
|---|---:|---|
| Practice 1 | 233 of 234 | A healthy four-head slice failed because one head printed only a small part |
| Practice 2 | 351 of 355 | A very large healthy archive got no answer. A healthy three-head slice failed on a restart after a wipe. Two files with five times the filament on one layer passed |
| Practice 3 | 395 of 396 | A healthy four-head TPU slice failed over a rounding difference on short prime tower steps |
| First sealed exam | 392 of 392 | Nothing. It had 400 files, 8 kinds of defect and no mixed materials |
| Second sealed exam | 504 of 520 | 16 good stacked plates failed over a non-printing move behind the prime tower (5 also over a flow limit) |
| Third sealed exam | 501 of 511 | 10 good stacked plates failed over a non-printing move behind the prime tower (1 also over a flow limit) |
| Fourth sealed exam | 495 of 506 | 10 good stacked plates failed over a non-printing move behind the prime tower, and a spiral vase-mode file with layers 3 mm up in the air passed |

Unclear files were left out here too: 6, 11, 8, 8, 24, 33 and 38 of them.

We fixed the rules behind the 6 misses of the practice sets and the spiral vase-mode miss of the fourth sealed exam, and later added more checks. So the rules had already learned from sets much like this one. The new part of this set is the mixed plates, and that is where all the misses are.

In the first sealed exam some labels were settled after the seal but before measuring. For this set those decisions are rules in the label script, written before the seal.

## What this does not show

- **A `PASS` is not a promise that the print succeeds.** It means these checks found nothing. See [what Drawplate cannot see](limitations.md).
- **One slicer.** Every file came from Snapmaker Orca 2.4.3.
- **Simple shapes and mostly stock presets.** Real models are messier, and people change more settings.
- **0.4 and 0.6 mm nozzles only.**
- **14 kinds of defect, mostly large and clear.** Two faults at once were not measured. A mistake of another kind can still pass.
- **7 material mixes only.** PLA beside PETG, for example, was not measured. No plate had three materials.
- **No outside check.** The same project wrote the checker, the test files and the scoring. Nobody outside it has repeated this.

## Check it yourself

**What kind of evidence this is:** measured on the author's computer. The 544 files are not in the repository, because they take about 0.6 GB and hold Snapmaker's own start G-code. You cannot repeat the measurement from a checkout alone.

You can do two things:

1. **Count the results again.** [`fixtures/accuracy/`](../fixtures/accuracy/README.md) has a row for each of the 544 files with its label, how it was made, the answer and the codes, plus the hashes and the 96 graded faults. From the repository root:

   ```bash
   python3 fixtures/accuracy/scripts/score.py --recount fixtures/accuracy/exam-results.csv
   ```

2. **Make a new set of the same kind.** The same folder has the scripts and [the steps](../fixtures/accuracy/README.md#make-a-set-of-the-same-kind). You need your own Snapmaker Orca 2.4.3 and several GB of free space. Use another seed, and Drawplate gets files it has never seen.
