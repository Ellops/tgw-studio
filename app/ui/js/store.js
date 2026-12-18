// What the screens share. Monitor reports arrive five times a second and stay in monitor.js.

import * as backend from "./backend.js";
import { isRunning } from "./job.js";

export const state = {
  boards: [],
  board: null,
  settings: {},
  /** Short ID of the saved OTA key, or null. */
  otaKeyId: null,
  ports: [],
  port: null,
  /** The last read of the node: `{ device, installed, config, port, readAt }`. */
  device: null,
  reading: false,
  deviceError: null,
  job: null,
  /** `on` stays true while a job has the port, so the monitor resumes after it. */
  monitor: { on: false, live: false, opening: false, error: null },
};

const listeners = new Set();
export const onChange = (f) => listeners.add(f);

export function update(patch) {
  Object.assign(state, patch);
  for (const f of listeners) f(state);
}

export const updateMonitor = (patch) => update({ monitor: { ...state.monitor, ...patch } });
export const isBusy = () => state.reading || isRunning(state.job);

const wait = (ms) => new Promise((done) => setTimeout(done, ms));

let resumeMonitor = async () => {};
/** monitor.js registers how to take the port back after a job. */
export const onResume = (f) => {
  resumeMonitor = f;
};

/** Runs something that needs the port. The backend stops the monitor for it; it resumes after. */
export async function withPort(work) {
  const resume = state.monitor.on;
  try {
    return await work();
  } finally {
    if (resume) await resumeMonitor();
  }
}

/** Reads the node without touching the monitor's wish to run. Retries while the USB port comes
 *  back from a reset. */
export async function readNode(tries = 1) {
  const { port, board } = state;
  for (let left = tries; ; left--) {
    try {
      const report = await backend.deviceInfo(port, board.id);
      update({ device: { ...report, port, readAt: Date.now() }, deviceError: null });
      return;
    } catch (e) {
      if (left <= 1) throw e;
      await wait(700);
    }
  }
}

export async function readDevice() {
  if (!state.port || isBusy()) return;
  update({ reading: true, deviceError: null });
  await withPort(async () => {
    try {
      await readNode();
    } catch (e) {
      update({ device: null, deviceError: String(e) });
    } finally {
      update({ reading: false });
    }
  });
}

/** Checks in a row that did not find the chosen port. */
let missed = 0;

/** Lists the ports again. Keeps the choice if it is still there, else picks the likeliest node.
 *  A `patient` check waits a few rounds: a C3's port goes away for a moment when it resets. */
export async function refreshPorts({ patient = false } = {}) {
  const ports = await backend.listPorts();
  const kept = ports.some((p) => p.name === state.port);
  missed = kept || !state.port ? 0 : missed + 1;
  if (patient && missed > 0 && missed < 3) return;
  const port = kept ? state.port : (ports.find((p) => p.likely_node)?.name ?? null);
  const changed = JSON.stringify(ports) !== JSON.stringify(state.ports) || port !== state.port;
  if (!changed) return;
  // A read belongs to the board that was on that port.
  const device = port === state.device?.port ? state.device : null;
  update({ ports, port, device, deviceError: kept ? state.deviceError : null });
}

export function choosePort(port) {
  if (port === state.port) return;
  update({ port, device: null, deviceError: null });
}

/** Merges into the saved settings and writes them. Never a password or a command key. */
export async function saveSettings(patch) {
  const settings = { ...state.settings, ...patch };
  await backend.saveSettings(settings);
  const otaKeyId = settings.ota_key ? await backend.checkOtaKey(settings.ota_key) : null;
  const board = state.boards.find((b) => b.id === settings.board) ?? state.board;
  update({ settings, otaKeyId, board });
}
