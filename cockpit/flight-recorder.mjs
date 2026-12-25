/**
 * Layer-synced flight recorder: JPEG stills plus a telemetry log in a new folder per run.
 *
 * Rules: files are created with `wx` and never overwritten or deleted, recording stops
 * below the free-space floor, and nothing written here names the printer's address.
 */

import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { ACTIVE_STATES, serializeTelemetryRow } from './u1-telemetry.mjs';

export const DEFAULT_RECORDINGS_DIR = path.join(os.homedir(), 'drawplate-recordings');
export const RUN_NAME = /^\d{8}-\d{4}-[A-Za-z0-9._-]{1,64}$/;
export const STILL_NAME = /^\d{4,7}-[a-z]+-L\d{1,6}\.jpg$/;
const MIN_FREE_BYTES = 2 * 1024 ** 3;
const MAX_QUEUED_STILLS = 8;

export function sanitizeJobName(file) {
  const base = path.posix
    .basename(String(file || ''))
    .replace(/\.(gcode|g|gco)(\.3mf)?$/i, '')
    .replace(/[^A-Za-z0-9._-]+/g, '-')
    .replace(/^[-.]+/, '')
    .slice(0, 48)
    .replace(/[-.]+$/, '');
  return base || 'job';
}

function stamp(date) {
  const p = (n) => String(n).padStart(2, '0');
  return `${date.getFullYear()}${p(date.getMonth() + 1)}${p(date.getDate())}-${p(date.getHours())}${p(date.getMinutes())}`;
}

export function createFlightRecorder({
  baseDir = DEFAULT_RECORDINGS_DIR,
  getSnapshot,
  statfs = fs.statfsSync,
  minFreeBytes = MIN_FREE_BYTES,
  pausedIntervalMs = 60_000,
  now = () => new Date(),
} = {}) {
  let armed = false;
  let health = 'idle';
  let run = null;
  let lastSummary = { run: null, stills: 0, missedLayers: 0 };
  let queue = Promise.resolve();
  let queued = 0;

  function freeBytes() {
    let dir = path.resolve(baseDir);
    while (!fs.existsSync(dir) && path.dirname(dir) !== dir) dir = path.dirname(dir);
    const info = statfs(dir);
    return Number(info.bavail) * Number(info.bsize);
  }

  function writeManifest(target) {
    const file = path.join(target.dir, 'manifest.json');
    try {
      fs.writeFileSync(`${file}.tmp`, JSON.stringify(target.manifest, null, 2));
      fs.renameSync(`${file}.tmp`, file);
    } catch (err) {
      try {
        fs.rmSync(`${file}.tmp`, { force: true });
      } catch {}
      throw err;
    }
  }

  /** Close the current run with a final state. Existing files are left as they are. */
  function finalize(state) {
    if (!run) return;
    const closing = run;
    run = null;
    lastSummary = {
      run: closing.manifest.run,
      stills: closing.manifest.stills.length,
      missedLayers: closing.manifest.missedLayers.length,
    };
    closing.manifest.state = state;
    closing.manifest.endedAt = now().toISOString();
    try {
      writeManifest(closing);
    } catch (err) {
      health = state === 'disk-low' || health === 'disk-low' || err?.code === 'ENOSPC' ? 'disk-low' : 'error';
      armed = false;
    }
  }

  function halt(state) {
    health = state;
    armed = false;
    finalize(state);
  }

  /** Run a disk write behind the free-space guard. Returns false once recording halts. */
  function guarded(write) {
    try {
      if (freeBytes() < minFreeBytes) {
        halt('disk-low');
        return false;
      }
      write();
      return true;
    } catch (err) {
      halt(err?.code === 'ENOSPC' ? 'disk-low' : 'error');
      return false;
    }
  }

  function appendRow(target, row) {
    return guarded(() => {
      fs.appendFileSync(path.join(target.dir, 'telemetry.jsonl'), `${JSON.stringify(row)}\n`);
    });
  }

  function capture(kind, layer, extra = {}) {
    const target = run;
    if (!target) return;
    // A slow camera may cost intermediate stills, never the final one.
    if (queued >= MAX_QUEUED_STILLS && kind !== 'end' && kind !== 'error') {
      appendRow(target, { at: now().toISOString(), event: 'still-skipped', kind, layer });
      return;
    }
    queued += 1;
    // Request the frame at the moment of the event; write in order.
    const frame = Promise.resolve()
      .then(getSnapshot)
      .catch(() => null);
    queue = queue.then(async () => {
      const shot = await frame;
      queued -= 1;
      // The run may have closed (manual stop, disk floor) while the camera answered.
      if (target !== run && !target.closing) return;
      if (!shot) {
        appendRow(target, { at: now().toISOString(), event: 'still-failed', kind, layer });
        return;
      }
      const index = target.manifest.stills.length + 1;
      const file = `${String(index).padStart(4, '0')}-${kind}-L${layer}.jpg`;
      guarded(() => {
        fs.writeFileSync(path.join(target.dir, file), shot.jpeg, { flag: 'wx' });
        target.manifest.stills.push({
          index,
          file,
          kind,
          layer,
          at: new Date(shot.at ?? now()).toISOString(),
          fromHead: extra.fromHead ?? null,
          toHead: extra.toHead ?? null,
          sha256: createHash('sha256').update(shot.jpeg).digest('hex'),
        });
        writeManifest(target);
      });
    });
  }

  function openRun(sample) {
    const startedAt = now();
    let dir;
    let name;
    const ok = guarded(() => {
      fs.mkdirSync(baseDir, { recursive: true });
      const stem = `${stamp(startedAt)}-${sanitizeJobName(sample.file)}`;
      for (let n = 1; !dir; n += 1) {
        name = n === 1 ? stem : `${stem}-${n}`;
        try {
          fs.mkdirSync(path.join(baseDir, name));
          dir = path.join(baseDir, name);
        } catch (err) {
          if (err.code !== 'EEXIST' || n >= 1000) throw err;
        }
      }
    });
    if (!ok) return;
    run = {
      dir,
      file: sample.file,
      // A printer that reports no layer files its stills under layer 0.
      layer: sample.layer ?? 0,
      state: sample.state,
      printS: sample.printS,
      pauseStillAt: 0,
      closing: false,
      manifest: {
        schema: 'drawplate.recording/v1',
        run: name,
        jobFile: path.posix.basename(sample.file || ''),
        startedAt: startedAt.toISOString(),
        endedAt: null,
        state: 'recording',
        lightOffWarned: false,
        missedLayers: [],
        stills: [],
      },
    };
    health = 'recording';
    if (!guarded(() => writeManifest(run))) return;
    capture('start', run.layer);
    if (sample.state === 'paused') {
      run.pauseStillAt = startedAt.getTime();
      capture('pause', run.layer);
    }
  }

  /**
   * Take the last still(s), wait for them, then close the run. `outcome` is the printer state that
   * ended it, or `replaced` when another job started first. Only a real `complete` says complete.
   */
  function endRun(outcome, layer) {
    const target = run;
    capture(outcome === 'error' ? 'error' : 'end', layer);
    if (!target || run !== target) return;
    const endedLow = health === 'disk-low';
    target.closing = true;
    run = null;
    if (!endedLow) health = 'idle';
    lastSummary = { run: target.manifest.run, stills: target.manifest.stills.length, missedLayers: target.manifest.missedLayers.length };
    queue = queue.then(() => {
      target.manifest.state = endedLow || health === 'disk-low' ? 'disk-low' : outcome;
      target.manifest.endedAt = now().toISOString();
      lastSummary = {
        run: target.manifest.run,
        stills: target.manifest.stills.length,
        missedLayers: target.manifest.missedLayers.length,
      };
      try {
        writeManifest(target);
      } catch (err) {
        health = endedLow || health === 'disk-low' || err?.code === 'ENOSPC' ? 'disk-low' : 'error';
        armed = false;
      }
    });
  }

  /** Feed one successful telemetry sample. `swap` is `{ from, to }` when a head change began. */
  function observe(sample, swap = null) {
    if (!armed) return;
    const active = ACTIVE_STATES.has(sample.state);
    const restarted =
      run &&
      active &&
      (sample.file !== run.file || (sample.printS !== null && run.printS !== null && sample.printS < run.printS - 1));
    if (restarted) endRun('replaced', run.layer);
    if (!run) {
      if (active) openRun(sample);
      if (run) logSample(sample);
      return;
    }
    if (!logSample(sample)) return;
    if (!active) {
      endRun(String(sample.state || 'unknown'), sample.layer || run.layer);
      return;
    }
    const at = now().getTime();
    // The high-water mark only moves up, so a momentary zero cannot invent missed layers.
    if (sample.layer > run.layer) {
      for (let n = run.layer + 1; n < sample.layer && run.manifest.missedLayers.length < 10_000; n += 1) {
        run.manifest.missedLayers.push(n);
      }
      run.layer = sample.layer;
      capture('layer', sample.layer);
    }
    if (swap) capture('swap', sample.layer ?? run.layer, { fromHead: swap.from, toHead: swap.to });
    if (!run) return;
    if (sample.state === 'paused' && (run.state !== 'paused' || at - run.pauseStillAt >= pausedIntervalMs)) {
      run.pauseStillAt = at;
      capture('pause', sample.layer ?? run.layer);
    } else if (sample.state === 'printing' && run.state === 'paused') {
      capture('resume', sample.layer ?? run.layer);
    }
    if (run) {
      run.state = sample.state;
      run.printS = sample.printS;
    }
  }

  function logSample(sample) {
    if (sample.lightOn === false && !run.manifest.lightOffWarned) {
      run.manifest.lightOffWarned = true;
      console.warn('[drawplate] Recorder: the cavity light is off, stills may be dark.');
      if (!guarded(() => writeManifest(run))) return false;
    }
    return appendRow(run, serializeTelemetryRow(sample, now().toISOString()));
  }

  function arm() {
    if (armed) return true;
    try {
      fs.mkdirSync(baseDir, { recursive: true });
      if (freeBytes() < minFreeBytes) {
        health = 'disk-low';
        return false;
      }
    } catch {
      health = 'error';
      return false;
    }
    armed = true;
    health = 'idle';
    return true;
  }

  function disarm() {
    armed = false;
    if (run) {
      health = 'idle';
      finalize('idle');
    }
  }

  function state() {
    return {
      state: health,
      run: run ? run.manifest.run : lastSummary.run,
      stills: run ? run.manifest.stills.length : lastSummary.stills,
      missedLayers: run ? run.manifest.missedLayers.length : lastSummary.missedLayers,
    };
  }

  function realEntry(parts, wantDirectory) {
    let current = baseDir;
    for (let i = 0; i < parts.length; i += 1) {
      current = path.join(current, parts[i]);
      let info;
      try {
        info = fs.lstatSync(current);
      } catch {
        return null;
      }
      const isDir = i < parts.length - 1 || wantDirectory;
      if (isDir ? !info.isDirectory() : !info.isFile()) return null;
    }
    return current;
  }

  function readIndex(name) {
    if (!RUN_NAME.test(name)) return null;
    const file = realEntry([name, 'manifest.json'], false);
    if (!file) return null;
    try {
      return JSON.parse(fs.readFileSync(file, 'utf8'));
    } catch {
      return null;
    }
  }

  /** Absolute path of a still, or null for anything that is not a real file in a real run. */
  function stillPath(name, file) {
    if (!RUN_NAME.test(name) || !STILL_NAME.test(file)) return null;
    return realEntry([name, file], false);
  }

  function listRuns() {
    let entries;
    try {
      entries = fs.readdirSync(baseDir, { withFileTypes: true });
    } catch {
      return [];
    }
    return entries
      .filter((e) => e.isDirectory() && RUN_NAME.test(e.name))
      .map((e) => e.name)
      .sort()
      .reverse()
      .slice(0, 200)
      .map((name) => {
        const m = readIndex(name);
        return m
          ? {
              run: name,
              jobFile: m.jobFile,
              startedAt: m.startedAt,
              endedAt: m.endedAt,
              state: m.state,
              stills: m.stills?.length ?? 0,
              missedLayers: m.missedLayers?.length ?? 0,
            }
          : null;
      })
      .filter(Boolean);
  }

  /** Resolves once every queued still and manifest write has finished. */
  const idle = () => queue;

  /** Shutdown: record the final state now, then wait for queued writes. */
  function close() {
    disarm();
    return queue;
  }

  return { arm, disarm, observe, state, listRuns, readIndex, stillPath, idle, close, isArmed: () => armed };
}
