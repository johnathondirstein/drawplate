# Hardware proof

Saved results from two real prints on one Snapmaker U1 with 0.6 mm nozzles.
You cannot replay them from this repository: the G-code and the raw printer logs are not included.

| File | What it is |
|---|---|
| `print1_closed_loop_receipt.json` | `drawplate audit-run` receipt for Print #1, verdict `VERIFIED`. |
| `print2_fit_atlas_closed_loop_receipt.json` | `drawplate audit-run` receipt for Print #2, unchanged, verdict `INCOMPLETE`. |
| `print2_fit_atlas_summary.json` | Print #2 against the prediction saved before it started, plus numbers recomputed from the raw log. |

Print #1 was checked by the earlier 6-check audit, which had no XY layer-alignment check. Print #2 has today's 11-check audit and stays `INCOMPLETE` without a physical XY drift measurement.

`print1_closed_loop_receipt.json` records `layerCount: 101`, counted from G-code markers, while the printer log shows 100 of 100 printed layers.

## Print #2: Fit Atlas

The plate holds 12 joints and two vernier combs in PLA Matte (Head 3) and PETG HF (Head 2).

**What the printer log shows**

- The job completed: 46 of 46 layers in 96.0 minutes of printing, 106.1 minutes in total.
- 45 head changes, on the layers and in the order predicted. No new head errors, retries or exceptions.
- Median head change 8.1 s, range 6.0 to 10.2 s. The log has one row every 2 s, so each time can be off by about 2 s.
- The bed probing pass covered X 23.5 to 241.48 and Y 26.0 to 232.96 mm. The prime tower's first layer sits fully inside, 5.33 mm from the rear edge.

**What we predicted wrong**

- Print time. The slicer said 95.6 minutes and was right. Drawplate said 100.3 (98.6 to 103.5) and was 4.3 minutes too long.
- Start-up time. We said 7 to 9 minutes. It took 10.1.

**What is not checked yet**

- The receipt says `INCOMPLETE` because the log has no measurement of layer alignment. The other 10 of 11 checks passed.
- Nobody has recorded whether the joints turn, how the PLA pads peel off, or what the vernier combs read.

**Limits of this evidence**

- The prediction was saved 70 seconds before the job started, by our own clock. No outside party timestamped it.
- The log shows the file's name and size. The SHA-256 match comes from a copy of the file reported as read back from the printer afterwards.

## Why the raw files are missing

- The G-code contains Snapmaker's start, end and tool-change macro blocks.
- The printer log contains the unique IDs of the filament spool tags.

The receipts carry the SHA-256 of both files.
