// Small DOM helpers. Text always goes in as text, never as HTML: node logs and package fields
// come from outside.

export const $ = (id) => document.getElementById(id);

const SVG = "http://www.w3.org/2000/svg";

/** `h("p", { class: "soft", onclick: f, style: { width: "40%" } }, "text", child)` */
export function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [name, value] of Object.entries(props)) {
    if (value == null || value === false) continue;
    if (name.startsWith("on")) el.addEventListener(name.slice(2), value);
    else if (name === "style") Object.assign(el.style, value); // the CSP blocks style attributes
    else el.setAttribute(name, value === true ? "" : value);
  }
  el.append(...children.flat(Infinity).filter((c) => c != null && c !== false));
  return el;
}

/** A line icon from one path. */
export function icon(d, size = 16) {
  const svg = document.createElementNS(SVG, "svg");
  const path = document.createElementNS(SVG, "path");
  for (const [k, v] of Object.entries({ width: size, height: size, viewBox: "0 0 16 16", class: "line", "aria-hidden": "true" })) {
    svg.setAttribute(k, v);
  }
  path.setAttribute("d", d);
  svg.append(path);
  return svg;
}

export const TICK = "M2.5 8.5l3.5 3.5 7.5-8";
export const CROSS = "M3 3l10 10M13 3L3 13";

/** A two-column table of facts. */
export function specTable(rows) {
  return h(
    "table",
    { class: "t spec" },
    h(
      "tbody",
      {},
      rows.map(([name, value]) => h("tr", {}, h("th", { scope: "row" }, name), h("td", {}, value))),
    ),
  );
}

export function setText(el, text) {
  if (el.textContent !== text) el.textContent = text;
}

/** Shows which buttons of a group are pressed. `key` is the data attribute they carry. */
export function press(buttons, key, value) {
  for (const b of buttons) b.setAttribute("aria-pressed", String(b.dataset[key] === String(value)));
}

/** A message over the screen, for what has no place of its own. */
export function notice(text) {
  $("notice-text").textContent = text;
  $("notice").hidden = !text;
}
