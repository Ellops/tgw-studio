// Starts the app: loads what was saved, then the frame, the screens and the settings dialog.

import * as backend from "./backend.js";
import { initDevice, onProvision } from "./device.js";
import { $, h, notice, setText } from "./dom.js";
import { initFlash, loadForm, prepareProvision } from "./flash.js";
import { isRunning } from "./job.js";
import { initMonitor, showMonitor } from "./monitor.js";
import { isBusy, onChange, refreshPorts, saveSettings, state, update } from "./store.js";

const PORT_CHECK_MS = 2000;

function go(screen) {
  for (const tab of document.querySelectorAll(".tab")) {
    if (tab.dataset.screen === screen) tab.setAttribute("aria-current", "page");
    else tab.removeAttribute("aria-current");
  }
  for (const name of ["device", "flash", "monitor"]) $(`screen-${name}`).hidden = name !== screen;
  showMonitor(screen === "monitor");
}

/** The strip at the bottom: what is known about the node, whatever the screen. */
function renderStatus() {
  const { device, monitor, job } = state;
  const config = { blank: "Not provisioned", damaged: "Damaged", provisioned: device?.config.device_uid }[device?.config.state];
  const running = device?.installed.slots.find((s) => s.starts);
  const set = (id, text, wrong = false) => {
    setText($(id), text);
    $(id).classList.toggle("wrong", wrong);
  };
  set("st-port", state.port ?? "None");
  set("st-config", config ?? "Not read", device != null && device.config.state !== "provisioned");
  set("st-mac", device ? (device.device.mac?.toUpperCase() ?? "Not reported") : "Not read");
  set("st-firmware", device ? (running?.app?.version ?? (running?.used ? "No version" : "None")) : "Not read");
  const paused = isRunning(job) ? "Paused for the job" : "Paused";
  set("st-monitor", monitor.error ? "Failed" : !monitor.on ? "Stopped" : isBusy() ? paused : monitor.live ? "Receiving" : monitor.opening ? "Opening" : "Listening", Boolean(monitor.error));
  set("st-key", state.otaKeyId ?? "Not set");
  setText($("board-name"), state.board ? `Board: ${state.board.name}` : "");
}

function initSettings() {
  const dialog = $("settings");
  const note = $("set-key-note");
  const hint = note.textContent;
  const tell = (text, wrong) => {
    note.textContent = text;
    note.className = wrong ? "error" : "hint";
    $("set-key").setAttribute("aria-invalid", String(wrong));
  };
  const check = async () => {
    const key = $("set-key").value.trim();
    if (!key) return tell(hint, false);
    try {
      tell(`Key ${await backend.checkOtaKey(key)}`, false);
    } catch (e) {
      tell(String(e), true);
    }
  };
  const open = () => {
    $("set-board").replaceChildren(...state.boards.map((b) => h("option", { value: b.id, selected: b === state.board }, b.name)));
    $("set-board").disabled = isBusy();
    $("set-key").value = state.settings.ota_key ?? "";
    check();
    dialog.showModal();
  };
  $("open-settings").addEventListener("click", open);
  $("settings-cancel").addEventListener("click", () => dialog.close());
  $("set-key").addEventListener("input", check);
  $("settings-form").addEventListener("submit", async (event) => {
    event.preventDefault();
    try {
      await saveSettings({ board: $("set-board").value, ota_key: $("set-key").value.trim() || null });
      dialog.close();
    } catch (e) {
      tell(String(e), true);
    }
  });
  return open;
}

async function start() {
  for (const tab of document.querySelectorAll(".tab")) tab.addEventListener("click", () => go(tab.dataset.screen));
  $("notice-close").addEventListener("click", () => notice(""));

  const boards = await backend.listBoards();
  const settings = await backend.getSettings().catch((e) => {
    notice(`The saved settings could not be read, so the app starts with the defaults: ${e}`);
    return {};
  });
  const otaKeyId = settings.ota_key ? await backend.checkOtaKey(settings.ota_key).catch(() => null) : null;
  update({ boards, settings, otaKeyId, board: boards.find((b) => b.id === settings.board) ?? boards[0] });

  const openSettings = initSettings();
  initDevice();
  initFlash(go, openSettings);
  initMonitor();
  onProvision((config) => {
    prepareProvision(config);
    go("flash");
    $("uid").focus();
  });
  onChange(renderStatus);
  renderStatus();
  backend.onCloseBlocked(() => notice("The app stays open until the board is written. Closing it now would leave the board half flashed."));
  await loadForm();
  go("device");
  await refreshPorts().catch((e) => notice(`The ports could not be listed: ${e}`));
  setInterval(() => isBusy() || refreshPorts({ patient: true }).catch(() => {}), PORT_CHECK_MS);
}

start().catch((e) => notice(`The app could not start: ${e}`));
