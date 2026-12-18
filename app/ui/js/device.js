// The Device screen: pick a port, read the node, see what is on it.

import * as backend from "./backend.js";
import { $, h, notice, specTable } from "./dom.js";
import { installedDrawing } from "./flashmap.js";
import { clock, mb, sentence } from "./format.js";
import { choosePort, isBusy, onChange, readDevice, readNode, refreshPorts, state, update, withPort } from "./store.js";

const KINDS = {
  usb_serial_jtag: "USB-Serial-JTAG, built into the chip",
  usb_uart_bridge: "USB to serial adapter",
  other_usb: "USB device",
  other: "Not USB",
};

const usbId = (p) =>
  p.vid == null ? "" : [p.vid, p.pid].map((n) => n.toString(16).toUpperCase().padStart(4, "0")).join(":");

function portRow(p) {
  const maker = p.manufacturer?.replace(/^\(|\)$/g, "");
  const id = [p.vid === 0x303a ? "Espressif" : maker, usbId(p)].filter(Boolean).join(" ");
  const detail = [id, p.likely_node ? "Probably a node" : ""].filter(Boolean).join(". ");
  return h(
    "label",
    { class: `port${p.likely_node ? "" : " unlikely"}` },
    h("input", {
      type: "radio",
      name: "port",
      value: p.name,
      checked: p.name === state.port,
      disabled: isBusy(),
      onchange: () => choosePort(p.name),
    }),
    h("span", {}, h("b", {}, p.name), KINDS[p.kind] ?? p.kind, detail ? h("small", {}, `${detail}.`) : null),
  );
}

function renderPorts() {
  const focused = document.activeElement?.name === "port";
  $("port-list").replaceChildren(
    ...(state.ports.length
      ? state.ports.map(portRow)
      : [h("p", { class: "soft" }, "No serial ports. Plug a node into this computer with a USB cable.")]),
  );
  if (focused) $("port-list").querySelector("input:checked")?.focus();
}

const chipName = (chip) => chip.toUpperCase().replace(/^ESP32(?=[CSHP]\d)/, "ESP32-");
const radio = (features) => {
  const names = features.flatMap((f) => (/wi-?fi/i.test(f) ? ["Wi-Fi"] : /ble|bluetooth/i.test(f) ? ["Bluetooth LE"] : []));
  return names.length ? [...new Set(names)].join(", ") : "Not reported";
};
const appName = (app) => (app ? `${app.project} ${app.version}` : "app without a name");

/** Opens the Flash screen set up to write this node's settings only. */
let openProvision = () => {};
export const onProvision = (f) => {
  openProvision = f;
};

let confirmErase = false;

async function eraseSettings() {
  confirmErase = false;
  update({ reading: true });
  await withPort(async () => {
    try {
      await backend.unprovision(state.port, state.board.id);
      await readNode(8);
    } catch (e) {
      notice(`The node's settings could not be erased: ${e}`);
    } finally {
      update({ reading: false });
    }
  });
}

function settingsBand(config) {
  const busy = isBusy();
  const actions = [];
  const provision = (label) =>
    h("button", { type: "button", class: "btn primary big", disabled: busy, onclick: () => openProvision(config) }, label);
  let badge;
  let text;
  if (config.state === "provisioned") {
    badge = h("span", { class: "badge" }, "Provisioned");
    const network = `${config.wifi_ssid}${config.wifi_password_set ? "" : " (open network)"}`;
    text = `Node ${config.device_uid} joins ${network} and reports to ${config.gateway} every ${config.sample_interval_secs} s, ${
      config.heartbeat_every ? `with a heartbeat every ${config.heartbeat_every} reports` : "without heartbeats"
    }. It only accepts commands signed with its own key.`;
    if (confirmErase) {
      actions.push(
        h("span", {}, "Erase them? The node goes back to its built-in settings and the development key."),
        h("button", { type: "button", class: "btn", onclick: eraseSettings }, "Erase them"),
        h("button", { type: "button", class: "btn", onclick: () => ((confirmErase = false), render(true)) }, "Cancel"),
      );
    } else {
      actions.push(
        provision("Change its settings"),
        h("button", { type: "button", class: "btn", disabled: busy, onclick: () => ((confirmErase = true), render(true)) }, "Erase its settings…"),
      );
    }
  } else if (config.state === "damaged") {
    badge = h("span", { class: "badge wrong" }, "Damaged");
    text = `The node can't read its settings (${config.reason}), so it runs on the ones built into its firmware and accepts commands signed with the published development key. Write its settings again.`;
    actions.push(provision("Provision this node"));
  } else {
    badge = h("span", { class: "badge wrong" }, "Not provisioned");
    text =
      "This node runs on the Wi-Fi and gateway settings built into its firmware, and it accepts commands signed with the published development key. Give it its own settings and command key before it leaves the bench.";
    actions.push(provision("Provision this node"));
  }
  return h(
    "section",
    { class: "settings-band", "aria-labelledby": "node-settings-h" },
    h("div", { class: "text" }, h("div", { class: "row" }, h("h2", { id: "node-settings-h" }, "Node settings"), badge), h("p", {}, text)),
    h("div", { class: "row" }, actions),
  );
}

function report({ device, installed, config, port, readAt }) {
  const running = installed.slots.find((s) => s.starts);
  const other = installed.slots.find((s) => !s.starts);
  const chip = chipName(device.chip);
  const boot = installed.bootloader;
  return [
    h("div", { class: "title-row" }, h("h1", {}, `${chip} on ${port}`), h("span", { class: "soft" }, `Read at ${clock(readAt)}, then reset into its app`)),
    settingsBand(config),
    h(
      "div",
      { class: "specs" },
      specTable([
        ["Chip", device.revision ? `${chip}, revision ${device.revision}` : chip],
        ["Flash", mb(device.flash_size)],
        ["MAC address", device.mac?.toUpperCase() ?? "Not reported"],
        ["USB", device.usb_serial_jtag ? "USB-Serial-JTAG" : "Serial adapter"],
        ["Radio", radio(device.features)],
      ]),
      specTable([
        ["Running app", running.used ? `${appName(running.app)}, slot ${running.name}` : `None in ${running.name}`],
        ["Built", running.app ? `${running.app.date} ${running.app.time}` : "Unknown"],
        ["Other slot", other.used ? `${other.name}, ${appName(other.app)}` : `${other.name}, empty`],
        ["Bootloader", boot ? `${boot.mhz} MHz, ${boot.spi}` : "None"],
      ]),
    ),
    installedDrawing(state.board, installed, config),
  ];
}

function renderBody() {
  const body = $("device-body");
  if (state.device) {
    body.replaceChildren(...report(state.device));
    return;
  }
  const empty = (...children) => body.replaceChildren(h("div", { class: "empty" }, ...children));
  if (state.reading) {
    empty(h("h1", {}, `Reading ${state.port}`), h("p", {}, "This takes about two seconds. The node restarts into its app after it."));
  } else if (state.deviceError) {
    empty(
      h("h1", {}, `No answer on ${state.port}`),
      h("div", { class: "box", role: "alert" }, h("b", {}, "The tool reported"), sentence(state.deviceError)),
      h("p", {}, "Close other programs that use this port, then read it again. If the board stays silent, follow the steps on the left."),
    );
  } else if (state.port) {
    empty(
      h("h1", {}, "Nothing read yet"),
      h("p", {}, `Read the node on ${state.port} to see its firmware and settings. Reading restarts the node, and changes nothing on it.`),
    );
  } else {
    empty(h("h1", {}, "No port chosen"), h("p", {}, "Plug a node into this computer with a USB cable. It shows up on the left."));
  }
}

let drawn = [];

function render(force = false) {
  const busy = isBusy();
  const now = [state.ports, state.port, state.device, state.reading, state.deviceError, state.board, busy];
  if (!force && now.every((v, i) => v === drawn[i])) return;
  drawn = now;
  renderPorts();
  renderBody();
  const read = $("read-device");
  read.textContent = state.reading ? "Reading…" : state.device ? "Read again" : "Read device";
  read.classList.toggle("primary", !state.device);
  read.disabled = busy || !state.port;
  $("refresh-ports").disabled = busy;
}

export function initDevice() {
  $("read-device").addEventListener("click", () => {
    confirmErase = false;
    readDevice();
  });
  $("refresh-ports").addEventListener("click", () => refreshPorts().catch((e) => notice(`The ports could not be listed: ${e}`)));
  onChange(() => render());
  render(true);
}
