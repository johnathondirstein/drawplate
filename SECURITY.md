# Security Policy

## Supported Versions

| Version | Supported |
|---|---|
| `0.2.x` | Yes |
| `0.1.x` | Yes |

## Reporting a Vulnerability

Do not open a public issue. Use **Security > Report a vulnerability** in this repository.
Include a minimal `.gcode`, `.3mf`, `.stl` or HTTP request, the release tag or commit SHA and output of
`drawplate --version`, and expected versus observed behavior. We aim to acknowledge
reports within 72 hours.

## Untrusted files

- All workspace crates declare `#![forbid(unsafe_code)]`. Dependencies are not covered by this.
- ZIP archives (`.3mf`, `.gcode.3mf`): at most 2,048 entries. Any archive may unpack to up to 128 MB.
  Above that it may unpack to at most 100 times its own size, and never to more than it says it
  holds. The size limits also depend on where you open it:
  - 256 MB of G-code in one plate in the browser, the local server and the assistant tools
  - 2 GB in all on the command line
  - 256 MB in all in the eight assistant file tools
- `.3mf` geometry: at most 4,096 expanded instances, 2,000,000 triangles, and 32 MiB of expanded split-paint data.
- Path-vs-mesh fit check (`drawplate fit-check` and `drawplate_fit_check`): at most 1,500,000 extruded path segments (including arc subdivisions) in WebAssembly (6,000,000 on the command line), bounded spatial-grid coarsening, 4,096 split-paint pieces per face (1,000,000 in WebAssembly / 4,000,000 native per plate), and 300,000 / 500,000 outline samples per layer. Inputs exceeding a rule cap report `notChecked` (exit `2`) rather than truncating silently.
- `.stl`: at most 64 MiB and 500,000 triangles.
- G-code: bounded grid traversal, arc radius (10,000 mm) and arc chords (16,384).
  Archives and binary files passed as G-code are rejected.
- The browser workbench checks your files in a Web Worker inside your tab. It does not upload
  them to the internet.
- Four buttons send a file to the cockpit server that served the page:
  - **Test local server** on `/developers` sends the built-in sample.
  - **Slice and check** sends the `.3mf` that Drawplate prepared from your file. The button
    appears only when the Snapmaker Orca bridge is paired.
  - **Open in Orca** sends the prepared `.3mf`. The button appears only when the Orca bridge
    is on.
  - **Open checked file** appears after a slice passes. It sends the checked `.gcode.3mf`, or
    only a reference to it if the server still holds it.

  The two Orca routes accept only the computer that runs the cockpit. What they write there
  is listed under [Cockpit](#cockpit-cockpitservermjs).

## Cockpit (`cockpit/server.mjs`)

**Printer boundary.** The printer only receives `GET` requests, only at the host you pass
with `--printer`, and redirects are refused. No route sends G-code, uploads, pauses or
cancels. The complete list of paths:

| Path | Port | When |
|---|---|---|
| `/printer/objects/query` | Moonraker (`7125`) | Status polling |
| `/server/files/list?root=gcodes` | Moonraker (`7125`) | `GET /api/u1/files` staged G-code listing |
| `/server/files/gcodes/<job file>` | Moonraker (`7125`) | `GET /api/job/sha256` (`idle`, `standby`, or `complete` only), `GET /api/u1/files/verify`, and Sentinel pre-flight (at print start, after a connection gap, and on retry; 16 MiB cap) |
| `/webcam/snapshot.jpg`, `/webcam/stream.mjpg` | Camera (`80`) | Someone is watching, or the recorder is saving a still |
| `/screen/snapshot` | Camera (`80`) | `GET /api/camera/screen` |

At most one request to the webcam is open at a time: the stream or one still, never both. A
lock file in the system temp directory holds a second cockpit on the same computer to the same
rule, so that one gets no picture while the first uses the camera. If the lock file cannot be
written, the cockpit prints a warning and can no longer see the other one. It never sees clients
on other computers, including the printer's own web page. A touchscreen capture is a separate
short request.

**HTTP surface.**

- `GET` and `HEAD`: web app, health, OpenAPI schema, printer status, totem (`/v1/printer/totem`),
  SSE stream (`/v1/printer/events`, capped at 8 clients / 3 per IP), Home Assistant flat telemetry
  (`/v1/integrations/homeassistant`), live SVG badges (`/v1/badge/*.svg`), hardware health, bed
  topography, staged U1 files (`/api/u1/files`, plus `GET`-only `/api/u1/files/verify`), link and Orca bridge
  status (`/v1/link`, `/v1/orca/status`), Sentinel status and sealed receipt (`/v1/sentinel/status`,
  `/v1/sentinel/receipt`), proofs (`/v1/proofs`), camera, recordings and the `GET`-only job file hash. Camera
  stream/screen, recording, hash, link, Orca status, Sentinel and proof routes need the PIN if one
  is set (telemetry and chamber snapshots also accept `--ro-token`). Camera and hash routes return
  `404` in demo mode.
- Optional scoped read-only Bearer token (`--ro-token` / `DRAWPLATE_RO_TOKEN`, minimum 16 chars):
  grants `telemetry:read` on `GET`/`HEAD` telemetry, hardware health, bed topography, totem, SSE,
  Home Assistant, badge, staged-file (including `GET`-only `/api/u1/files/verify`), chamber-snapshot,
  and public routes. Never accepted in query strings; shares the same per-IP 5-fail / 5-minute `429`
  lockout; returns `403 INSUFFICIENT_SCOPE` on `/api/camera/screen`, `/api/camera/stream`,
  `/api/recorder*`, `/api/job/sha256`, `/v1/orca/*`, `/v1/link`, `/v1/sentinel/*`, `/v1/proofs`, and
  all non-`GET`/`HEAD` requests.
- `POST /v1/recorder` (`{"recording": true|false}`): the connection itself must come from
  this computer, not just the `Host` header, with a matching `Origin` if present and the
  PIN cookie if set. It never accepts a path.
- Five link routes, with the same rules as the recorder switch: only from this computer, with
  a matching `Origin` if present and the PIN cookie if set. None of them sends anything to the
  printer. The two Orca file routes run a program and write files on this computer.

  | Route | What it does |
  |---|---|
  | `POST /v1/link` | Turns reading the printer, Sentinel and the Orca bridge on or off |
  | `POST /v1/sentinel/retry` | Retries a Sentinel check after a stalled or dropped reading |
  | `POST /v1/orca/config` | Turns the Orca bridge and Sentinel on or off |
  | `POST /v1/orca/open` | Writes a cleaned copy of your `.3mf` to `~/drawplate-handoff` (keeping the 10 newest handoff files) and opens it in Snapmaker Orca |
  | `POST /v1/orca/slice-verify` | Writes your `.3mf` to a temporary folder, has Snapmaker Orca slice it there without a window, and checks the result |

  `--no-orca` turns the Orca bridge off, and it is never available in demo mode.
- `POST /auth`: only when a PIN is set. Rejects cross-origin `Origin` headers (and non-loopback
  `Host` headers when bound to loopback) with `403` before counting failed attempts, preventing
  cross-site lockout DoS.
- `POST /v1/verify`, `/v1/patch`, `/v1/convert`: process the bytes you send in a worker
  thread (16 MiB for G-code, 32 MiB for `.3mf`, 30 s timeout). They never contact the
  printer or open client-supplied paths. They require a loopback `Host`, a matching
  `Origin` if one is present, and the PIN cookie if a PIN is set.
- Every other request method returns `405` (`403` when authenticated with `--ro-token`).

**Network exposure.**

- Binds to `127.0.0.1` by default. A non-loopback `--host` requires a PIN of at least 8 characters.
- Without a PIN, a request whose `Host` header is not loopback gets `403`. This stops a
  web page from reading your printer status through DNS rebinding.
- The server speaks plain HTTP. Others on the network can read the PIN and cookie.
- Five wrong PINs lock that source address for five minutes. Use a long PIN, not four
  digits. Setting `DRAWPLATE_PIN` keeps it out of the process argument list.
- The cookie stays valid until the server restarts.
- Static files, health and the OpenAPI schema do not require the PIN.
- Use it only on a network you trust. Never port-forward it to the internet.
- `Host` checks protect browsers. They are not a network boundary, because other clients
  can forge the header. On a network, the PIN is the boundary.

**Camera and recordings.**

- Images of your room travel over the same plain HTTP as everything else.
- The touchscreen can show your network name or address. PNG captures are cropped on the
  server. **JPEG captures are sent whole** with `X-Drawplate-Mask: client`, so anyone who
  may call the route can see the unmasked image. Touchscreen captures are never recorded.
- Recordings are written to a folder chosen at startup. Drawplate does not write the
  printer's address into them, but the stills show whatever the camera sees and the
  manifest names the job file. Nothing is deleted automatically.

## MCP server (`cockpit/mcp.mjs`)

Runs over stdio. Its `drawplate_live_snapshot` tool sends read-only `GET` requests to your
local cockpit on `127.0.0.1` (`DRAWPLATE_PORT`, default `7894`, using `DRAWPLATE_RO_TOKEN`
when a PIN is set) and never sends printer control commands. It has no file access unless
you set `--workspace <dir>` or `DRAWPLATE_MCP_OUT_DIR`.

**Setting either one grants reading as well as writing**, despite the `OUT` in the
variable name. Within that directory the connected assistant can read `.gcode`, `.3mf`, `.stl`,
`.jsonl` (recorded telemetry) and `.json` (Undersides receipts) files up to 16 MiB, and create
new files.

- `..` segments and symlinks are refused, and existing files are never overwritten.
- Hard links are not detected.
- Reading by path is unavailable on platforms without `O_NOFOLLOW`, including Windows.
- Point it at a dedicated export folder, not your home directory.

Eight file tools (`drawplate_surface_promise`, `drawplate_swap_bill`, `drawplate_passport`,
`drawplate_asked_vs_got`, `drawplate_fit_check`, `drawplate_my_u1_fit`, `drawplate_shrink`,
`drawplate_finish_part`) start the `drawplate` program on this computer:

- They run the newest build in `target/`, a pre-built `drawplate` binary unpacked beside
  `cockpit/`, or the program named in `DRAWPLATE_CLI`. Only set `DRAWPLATE_CLI` to a program
  you trust, because the server will run it.
- There is no shell. Every argument is checked first, and the program gets none of this server's
  tokens.
- It works on private copies in a temporary folder that is deleted afterwards. One runs at a
  time, for at most 30 seconds.
- They never contact a printer. Only `drawplate_shrink` and `drawplate_finish_part` can save a
  file, and only to a new `outputPath` in the workspace.

Tool results go to the connected assistant, which may send them to its model provider.

## Out of scope

A passing verdict is not a guarantee of a safe print. See
[`docs/limitations.md`](docs/limitations.md).
