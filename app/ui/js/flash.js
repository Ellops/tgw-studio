// The Flash & provision screen: choose what to write, watch it being written.

import * as backend from "./backend.js";
import { $, CROSS, TICK, h, icon, notice, specTable } from "./dom.js";
import { flashDrawing, flashTable } from "./flashmap.js";
import { bytes, count, joinPath, sentence, shortFolder, splitPath } from "./format.js";
import { apply, fail, finish, isRunning, newJob, progress, title } from "./job.js";
import { readNode as readForm, splitGateway } from "./node.js";
import { isBusy, onChange, readNode, saveSettings, state, update, withPort } from "./store.js";

/** The chosen package: `{ path, report, error }`. */
let pkg = null;
let keyFolder = "";
let keyState = null;
let openSettings = () => {};
let showScreen = () => {};

const value = (id) => $(id).value;
const writesApp = () => $("do-app").checked;
const writesNode = () => $("do-node").checked;
const keyPath = () => joinPath(keyFolder, value("key-file").trim());
const appLabel = () => {
  const app = pkg?.report?.info.app;
  return app ? `${app.project} ${app.version}` : "firmware";
};

// The form

function fields() {
  return {
    uid: value("uid"),
    ssid: value("ssid"),
    password: value("password"),
    gateway: value("gateway"),
    gatewayPort: value("gateway-port"),
    interval: value("interval"),
    heartbeat: value("heartbeat"),
    keyFile: value("key-file").trim(),
  };
}

const line = (fine, ...text) => h("li", { class: fine ? "" : "wrong" }, icon(fine ? TICK : CROSS), h("span", {}, ...text));

function renderPackage() {
  const out = [];
  if (pkg?.error) {
    out.push(h("ul", { class: "ticks" }, line(false, sentence(pkg.error))));
  } else if (pkg?.report) {
    const { info, check } = pkg.report;
    if (!check) {
      out.push(
        h("ul", { class: "ticks" }, line(false, "No OTA public key is set, so this package's signature can't be checked.")),
        h("button", { type: "button", class: "btn small", onclick: () => openSettings() }, "Set the key"),
      );
    } else if (check.ok) {
      out.push(
        h(
          "ul",
          { class: "ticks" },
          line(true, `Signed with your key ${check.key_id}`),
          line(true, `Image intact, SHA-256 ${info.sha256.slice(0, 8)}…${info.sha256.slice(-8)}`),
          line(true, `Built for hardware rev ${info.hw_rev}, fits the app slot`),
        ),
      );
    } else {
      out.push(h("ul", { class: "ticks" }, line(false, `${sentence(check.message)}.`.replace(/\.\.$/, "."))));
    }
    const built = info.app ? `${appLabel()}, built ${info.app.date} ${info.app.time}, ` : "";
    out.push(h("p", { class: "hint" }, `${built}version ${info.version_code}, ${bytes(info.image_size)}`));
  }
  $("package-report").replaceChildren(...out);
}

async function inspect() {
  if (!pkg) return;
  const { path } = pkg;
  let next;
  try {
    next = { path, report: await backend.inspectPackage(path, state.settings.ota_key ?? null, state.board.id) };
  } catch (e) {
    next = { path, error: String(e) };
  }
  if (pkg?.path !== path) return;
  pkg = next;
  renderPackage();
  render(true);
}

let asked = 0;
async function checkKey() {
  const turn = ++asked;
  const uid = value("uid").trim();
  const { problem } = readForm({ ...fields(), ssid: "x", password: "", gateway: "1.1.1.1", gatewayPort: "1", interval: "1", heartbeat: "0" });
  let next = null;
  if (!problem) {
    try {
      next = { uid, ...(await backend.keyStatus(keyPath(), uid)) };
    } catch (e) {
      next = { uid, error: String(e) };
    }
  }
  if (turn !== asked) return;
  keyState = next;
  renderKey();
}

function renderKey() {
  $("key-folder").textContent = keyFolder ? `In ${shortFolder(keyFolder)}` : "";
  $("key-folder").title = keyFolder;
  const note = $("key-note");
  $("renew-row").hidden = !keyState?.known;
  note.className = keyState?.error ? "error" : "";
  if (!keyState) note.textContent = "";
  else if (keyState.error) note.textContent = sentence(keyState.error);
  else if (keyState.known) note.textContent = `The file has a key for ${keyState.uid}. The node keeps it.`;
  else note.textContent = `The file has no key for ${keyState.uid}, so a new one is made. It is saved before the board is written.`;
}

function showProblem(message, field) {
  for (const el of $("job-form").querySelectorAll("[aria-invalid]")) el.removeAttribute("aria-invalid");
  $("form-error").textContent = message ?? "";
  $("form-error").hidden = !message;
  if (field) {
    $(field).setAttribute("aria-invalid", "true");
    $(field).focus();
  }
}

/** What stops the job from starting, if anything. */
function blocked() {
  if (!state.port) return { message: "Plug in a board and choose its port on the Device screen." };
  if (!writesApp()) return null;
  if (!pkg) {
    const skip = writesNode() ? " To write only the node's settings, untick “Write the firmware”." : "";
    return { message: `Choose a firmware package.${skip}`, field: "package" };
  }
  if (pkg.error) return { message: "This package can't be read. Choose another one.", field: "package" };
  if (!pkg.report?.check) return { message: "Set the OTA public key in App settings first." };
  if (!pkg.report.check.ok) return { message: "This package failed its check. Choose another one.", field: "package" };
  return null;
}

// The job

/** The parts a job touches and the bytes it writes to them, from the board's map. */
function plannedParts(app, node) {
  const parts = {};
  for (const entry of state.board.map) {
    if (!entry.part || !(entry.part === "config" ? node : app)) continue;
    parts[entry.part] = entry.part === "app" ? (pkg?.report?.info.image_size ?? null) : entry.writes;
  }
  return parts;
}

let summary = null;

async function start(event) {
  event.preventDefault();
  if (isBusy()) return;
  showProblem(null);
  const [app, node] = [writesApp(), writesNode()];
  const stop = blocked();
  if (stop) return showProblem(stop.message, stop.field);
  let request = null;
  const form = fields();
  if (node) {
    const { settings, problem } = readForm(form);
    if (problem) return showProblem(problem.message, problem.field);
    request = { settings, key_file: keyPath(), renew_key: Boolean(keyState?.known && $("renew-key").checked) };
  }
  const { port, board } = state;
  summary = {
    app: app ? { file: splitPath(pkg.path).file, info: pkg.report.info, key: pkg.report.check.key_id } : null,
    node: request ? { ...request.settings, keyFile: form.keyFile } : null,
    label: appLabel(),
  };
  update({ job: newJob(plannedParts(app, node), Date.now()) });
  if (request) {
    const { wifi_ssid, gateway, sample_interval_secs, heartbeat_every } = request.settings;
    saveSettings({ key_file: request.key_file, wifi_ssid, gateway, sample_interval_secs, heartbeat_every }).catch((e) =>
      notice(`The settings could not be saved for next time: ${e}`),
    );
  }
  await withPort(async () => {
    try {
      const report = app
        ? await backend.flashFirmware(port, board.id, pkg.path, state.settings.ota_key, request)
        : await backend.provision(port, board.id, request);
      update({ job: finish(state.job, report, Date.now()), reading: true });
      // Show what is on the board now. The port comes back a moment after the reset.
      await readNode(8).catch(() => update({ device: null }));
    } catch (e) {
      update({ job: fail(state.job, e, Date.now()) });
    } finally {
      update({ reading: false });
    }
  });
  $("renew-key").checked = false;
  checkKey();
}

function lockedSummary() {
  const group = (name, rows) => h("section", { class: "locked-group" }, h("h3", {}, name), specTable(rows));
  const { app, node } = summary;
  const out = [];
  if (app) {
    const version = app.info.app ? `${app.info.app.version}, version ${app.info.version_code}` : `version ${app.info.version_code}`;
    out.push(group("Firmware package", [["File", app.file], ["Signed with", app.key], ["Firmware", version]]));
  }
  if (node) {
    out.push(
      group("Node settings", [
        ["Device UID", node.device_uid],
        ["Wi-Fi network", node.wifi_ssid],
        ["Wi-Fi password", node.wifi_password ? "Set, not shown" : "None, open network"],
        ["Gateway", node.gateway],
        ["Reports", `Every ${node.sample_interval_secs} s`],
        ["Heartbeat", node.heartbeat_every ? `Every ${node.heartbeat_every} reports` : "Off"],
        ["Key file", node.keyFile],
      ]),
    );
  }
  return out;
}

const legend = (...items) =>
  h("div", { class: "legend" }, items.map(([kind, text]) => h("span", {}, h("i", { class: kind }), text)));
const seconds = (ms) => `${(ms / 1000).toFixed(1)} s`;

function runningHead(job) {
  const p = progress(job, Date.now());
  const known = job.phase !== "connecting" && job.phase !== "erasing";
  const done = p.total ? `${count(p.done)} of ${bytes(p.total)}, ${seconds(p.elapsed)} so far.` : `${seconds(p.elapsed)} so far.`;
  return [
    h(
      "div",
      { class: "head-row" },
      h("h1", { id: "job-title" }, title(job)),
      known
        ? h(
            "div",
            { class: "numbers" },
            h("b", {}, `${p.percent}%`),
            p.rate ? h("span", {}, `${count(p.rate / 1024)} KB/s`) : null,
            p.left && p.percent < 100 ? h("span", {}, `about ${Math.max(1, Math.round(p.left / 1000))} s left`) : null,
          )
        : null,
    ),
    h(
      "div",
      { class: "progress", role: "progressbar", "aria-label": "Job", "aria-valuemin": "0", "aria-valuemax": "100", "aria-valuenow": String(p.percent) },
      h("div", { style: { width: `${p.percent}%` } }),
    ),
    h(
      "div",
      { class: "head-row" },
      h("span", { class: "soft" }, done),
      legend(["hatch", "Written"], ["dashed", "Next"], ["", "Erased"], ["kept", "Kept"]),
    ),
  ];
}

const newJobButton = (label, primary) =>
  h("button", { type: "button", class: `btn${primary ? " primary" : ""}`, onclick: () => update({ job: null }) }, label);

function doneHead(job) {
  const provisioned = job.report?.provisioned;
  const took = seconds(progress(job, Date.now()).elapsed);
  const out = [
    h("p", {}, summary.app ? `Wrote and checked ${summary.label} in ${took}. The node restarted into it.` : `Wrote and checked the node's settings in ${took}. The node restarted with them.`),
  ];
  if (provisioned) {
    const file = `file:${provisioned.key_file}`;
    const command = `cargo loco task keys:import ${/\s/.test(file) ? `"${file}"` : file}`;
    const copy = h("button", { type: "button", class: "btn small" }, "Copy");
    copy.addEventListener("click", async () => {
      await navigator.clipboard.writeText(command);
      copy.textContent = "Copied";
    });
    out.push(
      h("p", {}, `${provisioned.new_key ? "The new command key" : "The command key"} for ${provisioned.config.device_uid} is in the key file. Import it on the gateway, then delete the file:`),
      h("div", { class: "row tight" }, h("code", {}, command), copy),
    );
  }
  out.push(
    h(
      "div",
      { class: "row" },
      h("button", { type: "button", class: "btn primary", onclick: () => showScreen("monitor") }, "Open the monitor"),
      newJobButton("Write another node"),
    ),
  );
  return [h("h1", { id: "job-title" }, "Done"), h("div", { class: "outcome" }, out)];
}

function failedHead(job) {
  const advice = !job.touched
    ? "Nothing was written to the board. Check the cable and the port, then try again."
    : summary.app
      ? "The board's flash is only partly written, so the node may not start. Flash it again. If it doesn't answer, unplug it and hold BOOT while you plug it in."
      : "The node's settings may be incomplete. Until you write them again it runs on the ones built into its firmware.";
  return [
    h("h1", { id: "job-title" }, "The job stopped"),
    h(
      "div",
      { class: "outcome" },
      h("div", { class: "box", role: "alert" }, h("b", {}, "The tool reported"), sentence(job.error)),
      h("p", {}, advice),
      h("div", { class: "row" }, newJobButton("Back to the form", true)),
    ),
  ];
}

function readyHead(app, node) {
  return [
    h(
      "div",
      { class: "head-row" },
      h("h1", { id: "job-title" }, app || node ? "What this job will do" : "Nothing to write"),
      legend(["dashed", "To write"], ...(app ? [["", "To erase"]] : []), ["kept", "Kept"]),
    ),
  ];
}

let drawnKey = null;
let queued = false;

function render(force = false) {
  if (!state.board) return;
  const { job } = state;
  const running = isRunning(job);
  const [app, node] = [writesApp(), writesNode()];

  $("job-form").hidden = job != null;
  $("job-locked").hidden = job == null;
  $("job-locked").querySelector(".foot").hidden = !running;
  $("locked-h").lastChild.textContent = running ? "Locked while writing" : job?.phase === "failed" ? "What the job was" : "What was written";
  $("locked-h").nextElementSibling.hidden = !running;
  $("locked-h").firstElementChild.style.display = running ? "" : "none";
  $("app-fields").hidden = !app;
  $("node-fields").hidden = !node;
  const button = $("start-job");
  button.textContent = app && node ? "Flash and write settings" : app ? "Flash the firmware" : "Write the settings";
  button.disabled = isBusy() || !(app || node);
  $("job-hint").textContent = state.port
    ? `Writes to ${state.port} in a few seconds. Keep the board plugged in.`
    : "No board plugged in.";

  const key = [job, app, node, pkg, state.board].map((v) => v);
  if (!force && drawnKey && key.every((v, i) => v === drawnKey[i])) return;
  drawnKey = key;

  let parts = job?.parts;
  if (!job) {
    parts = newJob(plannedParts(app, node), 0).parts;
    if (parts.app && parts.app.size == null) parts.app = { state: "next", done: 0, size: null };
  } else if (job.phase === "failed" && !job.touched) {
    parts = {};
  }
  const head = !job ? readyHead(app, node) : running ? runningHead(job) : job.phase === "done" ? doneHead(job) : failedHead(job);
  $("job-head").replaceChildren(...head);
  if (job) $("locked-summary").replaceChildren(...lockedSummary());
  $("job-map").replaceChildren(...flashDrawing(state.board, parts));
  $("job-table").replaceChildren(flashTable(state.board, parts, { running: job != null, app: job ? summary.label : appLabel() }));
}

/** Progress events come faster than frames. */
function renderSoon() {
  if (queued) return;
  queued = true;
  requestAnimationFrame(() => {
    queued = false;
    render();
  });
}

// Setup

/** Fills the form from settings saved earlier. Never holds a password. */
export async function loadForm() {
  const s = state.settings;
  const set = (id, v) => {
    if (v != null && v !== "") $(id).value = v;
  };
  set("ssid", s.wifi_ssid);
  const gateway = splitGateway(s.gateway);
  set("gateway", gateway.address);
  set("gateway-port", gateway.port);
  set("interval", s.sample_interval_secs);
  set("heartbeat", s.heartbeat_every);
  const saved = s.key_file ? splitPath(s.key_file) : null;
  keyFolder = saved?.folder || (await backend.defaultKeyFolder().catch(() => ""));
  set("key-file", saved?.file);
  renderKey();
}

/** Sets the form up to write only a node's settings, starting from the ones it has. */
export function prepareProvision(config) {
  if (isBusy()) return;
  if (state.job) update({ job: null });
  $("do-app").checked = false;
  $("do-node").checked = true;
  if (config.state === "provisioned") {
    $("uid").value = config.device_uid;
    $("ssid").value = config.wifi_ssid;
    const gateway = splitGateway(config.gateway);
    $("gateway").value = gateway.address;
    $("gateway-port").value = gateway.port;
    $("interval").value = config.sample_interval_secs;
    $("heartbeat").value = config.heartbeat_every;
  }
  showProblem(null);
  checkKey();
  render(true);
}

export function initFlash(go, settings) {
  showScreen = go;
  openSettings = settings;
  $("job-form").addEventListener("submit", start);
  for (const id of ["do-app", "do-node"]) {
    $(id).addEventListener("change", () => {
      showProblem(null);
      render(true);
    });
  }
  $("pick-package").addEventListener("click", async () => {
    try {
      const path = await backend.pickPackage();
      if (path) await choosePackage(path);
    } catch (e) {
      notice(`The package could not be opened: ${e}`);
    }
  });
  $("pick-folder").addEventListener("click", async () => {
    try {
      const folder = await backend.pickKeyFolder(keyFolder);
      if (!folder) return;
      keyFolder = folder;
      renderKey();
      checkKey();
    } catch (e) {
      notice(`The folder could not be opened: ${e}`);
    }
  });
  $("toggle-password").addEventListener("click", () => {
    const shown = $("password").type === "text";
    $("password").type = shown ? "password" : "text";
    $("toggle-password").textContent = shown ? "Show" : "Hide";
    $("toggle-password").setAttribute("aria-label", `${shown ? "Show" : "Hide"} the Wi-Fi password`);
  });
  let timer = 0;
  for (const id of ["uid", "key-file"]) {
    $(id).addEventListener("input", () => {
      clearTimeout(timer);
      timer = setTimeout(checkKey, 250);
    });
  }
  backend.onFlashProgress((event) => {
    if (isRunning(state.job)) update({ job: apply(state.job, event, Date.now()) });
  });
  let key = state.settings.ota_key;
  let board = state.board;
  onChange(() => {
    if (state.settings.ota_key !== key || state.board !== board) {
      key = state.settings.ota_key;
      board = state.board;
      inspect();
    }
    renderSoon();
  });
  // The elapsed time moves between events too.
  setInterval(() => isRunning(state.job) && render(true), 200);
  render(true);
}

export async function choosePackage(path) {
  pkg = { path };
  $("package").value = splitPath(path).file;
  $("package").title = path;
  showProblem(null);
  await inspect();
}
