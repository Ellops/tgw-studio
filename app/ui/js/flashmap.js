// Draws a board's flash as a dimensioned strip. Everything comes from the board's partition map:
// the large slots to scale, and the small partitions around them enlarged as details.

import { bytes, hex, kb, mb } from "./format.js";
import { h } from "./dom.js";

/** A partition this share of the flash or larger is drawn to scale on the whole strip. */
const LARGE = 1 / 8;

/** Splits the map into large slots and runs of small partitions, in address order. */
export function layout(board) {
  const groups = [];
  board.map.forEach((entry, i) => {
    const item = { ...entry, number: i + 1 };
    if (entry.size >= board.flash_size * LARGE) {
      groups.push({ large: true, items: [item], offset: entry.offset, size: entry.size });
      return;
    }
    const last = groups.at(-1);
    if (last && !last.large) {
      last.items.push(item);
      last.size += entry.size;
    } else {
      groups.push({ large: false, items: [item], offset: entry.offset, size: entry.size });
    }
  });
  const end = groups.at(-1);
  const free = board.flash_size - (end.offset + end.size);
  if (free > 0) {
    if (end.large) groups.push({ large: false, items: [], offset: end.offset + end.size, size: free, free });
    else Object.assign(end, { free, size: end.size + free });
  }
  let letter = 0;
  for (const g of groups) if (!g.large && g.items.length) g.letter = String.fromCharCode(65 + letter++);
  return groups;
}

const grow = (n) => ({ flexGrow: String(n) });
const share = (part, whole) => `${Math.min(100, (100 * part) / whole)}%`;

/** Flash is erased and written in whole sectors. */
const SECTOR = 4096;

/** The part of a cell a job writes: hatched as far as it got, dashed for the rest. */
function fills(entry, part) {
  if (!part || part.state === "kept") return [];
  const size = Math.min(entry.size, Math.ceil((part.size ?? entry.size) / SECTOR) * SECTOR);
  if (part.state === "erase" || part.state === "erased") return [h("div", { class: "fill", style: { width: "100%" } })];
  const all = share(size, entry.size);
  const full = size >= entry.size * 0.98 ? " full" : "";
  if (part.state === "written" || part.state === "checking") {
    return [h("div", { class: `fill hatch${full}`, style: { width: all } })];
  }
  const out = [h("div", { class: "fill dashed", style: { width: all } })];
  if (part.done) out.push(h("div", { class: "fill hatch", style: { width: share((size * part.done) / part.size, entry.size) } }));
  return out;
}

function detail(group, parts) {
  const first = group.offset === 0;
  const named = Math.max(...group.items.map((p) => p.size));
  // Free space can be far longer than the partitions before it, so it is cut short.
  const free = group.free ? Math.min(group.free, named * 1.25) : 0;
  const whole = group.items.reduce((sum, p) => sum + p.size, 0) + free;
  const about = first ? `first ${kb(group.size)}` : `data at ${hex(group.offset)}`;
  return h(
    "figure",
    { class: `map-figure${group.items.length > 3 ? " wide-one" : ""}` },
    h("figcaption", {}, h("b", {}, `Detail ${group.letter}`), `, ${about}`),
    h(
      "div",
      { class: "bar low", role: "img", "aria-label": `Detail ${group.letter}: ${group.items.map((p) => `${p.number} ${p.name}`).join(", ")}` },
      group.items.map((p) =>
        h("div", { class: "cell", style: grow(p.size) }, fills(p, parts[p.part]), h("span", { class: "ball" }, String(p.number))),
      ),
      free ? h("div", { class: "cell free", style: grow(free) }, `free, ${kb(group.free)}`) : null,
    ),
    h(
      "div",
      { class: "offsets", "aria-hidden": "true" },
      group.items.map((p) => h("span", { style: grow(p.size) }, p.size / whole >= 0.12 ? hex(p.offset, first ? 1 : 6) : "")),
      free ? h("span", { class: "end", style: grow(free) }, hex(group.offset + group.size)) : null,
    ),
  );
}

/** The whole strip plus its details. `parts` maps a job part to `{ state, done, size }`. */
export function flashDrawing(board, parts) {
  const groups = layout(board);
  return [
    h(
      "figure",
      { class: "map-figure" },
      h("figcaption", {}, `Whole flash, ${mb(board.flash_size)}`),
      h(
        "div",
        { class: "letters", "aria-hidden": "true" },
        groups.map((g) => h("span", { style: { ...grow(g.size), minWidth: "12px" } }, g.letter ?? "")),
      ),
      h(
        "div",
        { class: "bar", role: "img", "aria-label": `Flash map, ${mb(board.flash_size)}: ${board.map.map((p) => p.name).join(", ")}` },
        groups.map((g) =>
          h(
            "div",
            { class: "cell", style: grow(g.size) },
            g.large ? [fills(g.items[0], parts[g.items[0].part]), h("span", { class: "name" }, g.items[0].name)] : null,
          ),
        ),
      ),
      h(
        "div",
        { class: "offsets", "aria-hidden": "true" },
        groups.map((g, i) => {
          const last = i === groups.length - 1;
          const text = g.large ? hex(g.offset) : last ? mb(board.flash_size) : "";
          return h("span", { class: last && !g.large ? "end" : "", style: { ...grow(g.size), minWidth: "12px" } }, text);
        }),
      ),
    ),
    h("div", { class: "details" }, groups.filter((g) => g.letter).map((g) => detail(g, parts))),
  ];
}

const KEPT_NOTE = { tgwstate: "Kept: the node's update history", tgwcfg: "Kept: the node's settings" };

/** What the job does to one partition, in words. */
function words(entry, part, running, what) {
  if (!part) return { text: KEPT_NOTE[entry.name] ?? "Kept", kind: "kept" };
  const size = part.size == null ? "" : bytes(part.size);
  const subject = { app: what.app, config: "node settings" }[entry.part];
  const named = subject ? `${subject}, ${size}` : size;
  switch (part.state) {
    case "erase":
      return { text: entry.part === "ota_data" ? "Erase, so the node starts from ota_0" : "Erase" };
    case "erased":
      return { text: entry.part === "ota_data" ? "Erased, so the node starts from ota_0" : "Erased" };
    case "next":
      return { text: running ? `Next: ${named}` : `Write ${named}` };
    case "writing":
      return { text: `Writing ${subject ?? entry.name}, ${bytes(part.done).replace(" bytes", "")} of ${size}`, kind: "now" };
    case "checking":
      return { text: `Checking ${size}`, kind: "now" };
    default:
      return { text: part.skipped ? `Already there, ${size}, checked` : `Written, ${size}, checked` };
  }
}

/** The partition table, numbered like the details. */
export function flashTable(board, parts, { running = false, app = "firmware" } = {}) {
  const head = ["Item", "Partition", "Address", "Size", "This job"];
  return h(
    "table",
    { class: "t" },
    h("thead", {}, h("tr", {}, head.map((t) => h("th", { scope: "col" }, t)))),
    h(
      "tbody",
      {},
      board.map.map((entry, i) => {
        const { text, kind } = words(entry, parts[entry.part], running, { app });
        return h(
          "tr",
          { class: kind },
          h("td", {}, String(i + 1)),
          h("th", { scope: "row" }, entry.name),
          h("td", {}, hex(entry.offset)),
          h("td", {}, kb(entry.size)),
          h("td", {}, text),
        );
      }),
    ),
  );
}

/** What a read found on the flash: the slots to scale, and whether there are node settings. */
export function installedDrawing(board, installed, config) {
  const groups = layout(board);
  const slot = (name) => installed.slots.find((s) => s.name === name);
  const label = (g) => {
    const s = slot(g.items[0].name);
    const title = !s?.used ? "empty" : s.starts ? "running" : "not running";
    const note = s?.used ? `${kb(s.used).replace(" KB", "")} of ${kb(s.size)} used` : "Room for an update over Wi-Fi";
    const last = groups.filter((x) => x.large).at(-1) === g;
    return h("span", { class: last ? "before-end" : "", style: grow(g.size) }, h("b", {}, g.items[0].name), `, ${title}`, h("small", {}, note));
  };
  const settings = { blank: ["blank", "Node settings go here"], provisioned: ["written", "Node settings"], damaged: ["damaged", "Node settings can't be read"] }[config.state];
  return h(
    "figure",
    { class: "map-figure" },
    h("figcaption", { class: "big" }, "On the flash now"),
    h(
      "div",
      { class: "bar", role: "img", "aria-label": `Flash contents: ${installed.slots.map((s) => `${s.name} ${s.used ? "holds an app" : "empty"}`).join(", ")}, node settings ${settings[0]}` },
      groups.map((g, i) => {
        const s = g.large ? slot(g.items[0].name) : null;
        const tail = !g.large && i === groups.length - 1;
        return h(
          "div",
          { class: `cell${s || tail ? " blank" : ""}`, style: grow(g.size) },
          s?.used ? h("div", { class: "fill hatch", style: { width: share(s.used, s.size) } }) : null,
        );
      }),
    ),
    h(
      "div",
      { class: "now-labels" },
      groups.map((g) => (g.large ? label(g) : h("span", { class: "gap", style: grow(g.size) }))),
      h("span", { class: "end" }, h("b", {}, "tgwcfg"), `, ${settings[0]}`, h("small", {}, settings[1])),
    ),
  );
}
