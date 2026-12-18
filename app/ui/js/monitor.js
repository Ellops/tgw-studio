// The Monitor screen: live readings, flagged vibration and the node's log.

import * as backend from "./backend.js";
import { Chart, sparkPath } from "./chart.js";
import { $, h, notice, press, setText } from "./dom.js";
import { clock, count, duration, isWarning, parseLog, reading } from "./format.js";
import { eventsIn, nearest } from "./scale.js";
import { isBusy, onChange, onResume, saveSettings, state, updateMonitor } from "./store.js";

/** 30 minutes at 5 reports a second, the same history the backend keeps. */
const KEEP_REPORTS = 9000;
const KEEP_LINES = 2000;
const KEEP_EVENTS = 50;
/** Matches EVENT_GAP_MS in the core's watch.rs. */
const EVENT_GAP = 2000;
const SILENT_AFTER = 3000;
const HINT = "Point at the chart to read one report.";

let points = [];
let latest = null;
let threshold = 3.5;
let scale = "log";
let span = 60;
let selected = null;
let visible = false;
let dirty = false;
let chart;

// Readings

const since = (ms) => {
  const from = (points.at(-1)?.at ?? 0) - ms;
  let i = points.length;
  while (i > 0 && points[i - 1].at >= from) i--;
  return points.slice(i);
};

function rangeNote(recent, key, digits, unit) {
  const values = recent.map((p) => p[key]).filter((v) => v != null);
  if (!values.length) return { values, text: "The node has no such sensor" };
  const [lo, hi] = [Math.min(...values), Math.max(...values)].map((v) => v.toFixed(digits));
  return { values, text: lo === hi ? `${lo} ${unit} for 60 s` : `${lo} to ${hi} ${unit} in 60 s` };
}

function renderStats() {
  if (!latest) {
    for (const id of ["vib", "temp", "press", "n"]) {
      setText($(`stat-${id}`), "–");
      setText($(`stat-${id}-note`), "\u00a0");
    }
    for (const id of ["temp", "press"]) $(`spark-${id}`).firstElementChild.setAttribute("d", "");
    return;
  }
  const recent = since(60_000);
  setText($("stat-vib"), reading(latest.vib_peak_g, 3, "g"));
  setText($("stat-vib-note"), latest.vib_rms_g == null ? "The node has no accelerometer" : `peak, RMS ${reading(latest.vib_rms_g, 3, "g")}`);
  for (const [id, key, field, digits, unit, least] of [
    ["temp", "temp", "temp_c", 2, "°C", 0.05],
    ["press", "press", "press_hpa", 2, "hPa", 0.1],
  ]) {
    const { values, text } = rangeNote(recent, key, digits, unit);
    setText($(`stat-${id}`), reading(latest[field], digits, unit));
    setText($(`stat-${id}-note`), text);
    $(`spark-${id}`).firstElementChild.setAttribute("d", sparkPath(values, 220, 40, least));
  }
  setText($("stat-n"), count(latest.n));
  const parts = [...new Set([latest.imu, latest.temp_src].filter(Boolean))].join(", ");
  setText($("stat-n-note"), `up ${duration(latest.up_ms)}${parts ? `, ${parts}` : ""}`);
}

function describe(p) {
  if (!p) return HINT;
  const z = p.z == null ? "still learning what is normal" : `${p.z.toFixed(1)} σ from normal`;
  const flag = p.event == null ? "" : `, flagged in event ${p.event}`;
  return `${clock(p.at)}, report ${count(p.n)}: peak ${reading(p.peak, 4, "g")}, RMS ${reading(p.rms, 4, "g")}, ${z}${flag}`;
}

let shownEvents = "";

function renderEvents() {
  const all = eventsIn(points);
  const flagged = points.reduce((n, p) => n + (p.event == null ? 0 : 1), 0);
  const learning = points.length > 0 && points.at(-1).high == null;
  setText(
    $("events-note"),
    !points.length
      ? "Reports that stand out from the node's usual vibration are listed here."
      : learning
        ? "Learning the usual vibration from the first 30 reports."
        : `${count(flagged)} of ${count(points.length)} reports flagged. Flags under 2 s apart count as one event.`,
  );
  const now = points.at(-1)?.at ?? 0;
  // Newest first: the event that matters is the one happening.
  const rows = all.slice(-KEEP_EVENTS).reverse().map((e) => ({ ...e, going: state.monitor.live && now - e.to <= EVENT_GAP }));
  const key = JSON.stringify(rows.map((e) => [e.id, e.reports, e.top.seq, e.going]));
  if (key === shownEvents) return;
  shownEvents = key;
  const focused = document.activeElement?.dataset?.event;
  $("events").replaceChildren(
    ...rows.map((e) =>
      h(
        "tr",
        {},
        h(
          "td",
          {},
          h("button", { type: "button", class: "btn tag", "data-event": e.id, "aria-label": `Show event ${e.id} on the chart`, onclick: () => showEvent(e) }, String(e.id)),
        ),
        h("td", {}, clock(e.from), e.going ? h("small", {}, "still going") : null),
        h("td", {}, String(e.reports)),
        h("td", {}, reading(e.top.peak, 3, "g")),
        h("td", {}, e.z.toFixed(Math.abs(e.z) < 100 ? 1 : 0)),
      ),
    ),
  );
  if (focused) $("events").querySelector(`[data-event="${focused}"]`)?.focus();
}

/** Marks an event's highest report, in a window long enough to show it. */
function showEvent(e) {
  const age = (points.at(-1).at - e.from) / 1000;
  setSpan([60, 300, 1800].find((s) => s >= Math.max(age, span)) ?? 1800);
  selected = e.top;
  drawSoon();
}

// Chart

function drawSoon() {
  if (dirty || !visible) return;
  dirty = true;
  requestAnimationFrame(() => {
    dirty = false;
    if (!visible) return;
    const now = points.at(-1)?.at ?? Date.now();
    const shown = since(span * 1000);
    if (selected && (!shown.length || selected.at < shown[0].at)) selected = null;
    chart.draw({ points: shown, now, seconds: span, kind: scale, threshold, selected });
    setText($("readout"), describe(selected));
    const empty = !shown.length
      ? state.monitor.on
        ? "Waiting for the first report"
        : "Start the monitor to see the node's vibration"
      : shown.every((p) => p.peak == null)
        ? "This node has no accelerometer"
        : "";
    setText($("plot-empty"), empty);
    $("chart").setAttribute(
      "aria-label",
      `Vibration in the last ${span < 120 ? `${span} seconds` : `${span / 60} minutes`}: ${count(shown.length)} reports, ${eventsIn(shown).length} flagged events. Use the left and right arrow keys to read single reports.`,
    );
  });
}

function setSpan(seconds) {
  span = seconds;
  press(document.querySelectorAll("[data-window]"), "window", span);
  drawSoon();
}

function setScale(kind) {
  scale = kind;
  press(document.querySelectorAll("[data-scale]"), "scale", scale);
  drawSoon();
}

function initChart() {
  const canvas = $("chart");
  chart = new Chart(canvas);
  new ResizeObserver(drawSoon).observe(canvas);
  document.fonts.load('500 14px "Barlow Condensed"').then(drawSoon, drawSoon);
  canvas.addEventListener("pointermove", (e) => {
    const shown = since(span * 1000);
    if (!shown.length || !chart.view) return;
    selected = shown[nearest(shown, chart.timeAt(e.offsetX))];
    drawSoon();
  });
  canvas.addEventListener("pointerleave", () => {
    selected = null;
    drawSoon();
  });
  canvas.addEventListener("keydown", (e) => {
    const step = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
    if (e.key === "Escape") selected = null;
    else if (!step || !points.length) return;
    else {
      const at = selected ? nearest(points, selected.at) + step : points.length - 1;
      selected = points[Math.min(points.length - 1, Math.max(0, at))];
    }
    e.preventDefault();
    drawSoon();
  });
  for (const b of document.querySelectorAll("[data-window]")) b.addEventListener("click", () => setSpan(Number(b.dataset.window)));
  for (const b of document.querySelectorAll("[data-scale]")) b.addEventListener("click", () => setScale(b.dataset.scale));
}

async function applyThreshold() {
  const input = $("threshold");
  const wanted = Number(input.value);
  const fine = input.value !== "" && wanted >= 1 && wanted <= 20;
  input.setAttribute("aria-invalid", String(!fine));
  if (!fine || wanted === threshold) return;
  try {
    const verdicts = await backend.monitorThreshold(wanted);
    threshold = wanted;
    const bySeq = new Map(verdicts.map((v) => [v.seq, v]));
    // Reports without a peak were never judged and have no verdict to replace.
    points = points.map((p) => (bySeq.has(p.seq) ? { ...p, ...judged(bySeq.get(p.seq)) } : p));
    selected = null;
    refresh();
    await saveSettings({ threshold });
  } catch (e) {
    notice(`The threshold could not be changed: ${e}`);
  }
}

// Log

let lines = 0;
let warnings = 0;
let following = true;
let lastTop = 0;

const wantsWarnings = () => $("log-lines").classList.contains("warnings");

function countLines() {
  setText($("log-count"), wantsWarnings() ? `${count(warnings)} of ${count(lines)} lines` : lines === 1 ? "1 line" : `${count(lines)} lines`);
}

function toBottom() {
  const box = $("log-lines");
  if (following) box.scrollTop = box.scrollHeight;
  lastTop = box.scrollTop;
}

/** `kind` is "app" for the studio's own lines. */
function addLine(at, level, text, kind = "") {
  const box = $("log-lines");
  const wrong = isWarning(level);
  box.append(h("div", { class: `log-line${wrong ? " wrong" : ""}${kind ? ` ${kind}` : ""}` }, h("span", {}, clock(at)), h("span", {}, level === "ERROR" ? "ERR" : level.slice(0, 5)), h("span", {}, text)));
  lines += 1;
  if (wrong) warnings += 1;
  if (lines > KEEP_LINES) {
    if (box.firstChild.classList.contains("wrong")) warnings -= 1;
    box.firstChild.remove();
    lines -= 1;
  }
  countLines();
  toBottom();
}

function initLog() {
  const box = $("log-lines");
  const follow = $("log-follow");
  const setFollow = (on) => {
    following = on;
    follow.checked = on;
    toBottom();
  };
  follow.addEventListener("change", () => setFollow(follow.checked));
  box.addEventListener("scroll", () => {
    // Scrolling up to read something stops the log from jumping; going back down resumes it.
    const below = box.scrollHeight - box.clientHeight - box.scrollTop;
    if (following && box.scrollTop < lastTop - 4 && below > 4) setFollow(false);
    else if (!following && below <= 4 && box.scrollTop > lastTop) setFollow(true);
    lastTop = box.scrollTop;
  });
  const buttons = document.querySelectorAll("[data-level]");
  const setLevel = (level) => {
    box.classList.toggle("warnings", level === "warnings");
    press(buttons, "level", level);
    countLines();
    toBottom();
  };
  for (const b of buttons) b.addEventListener("click", () => setLevel(b.dataset.level));
  setLevel("all");

  $("log-copy").addEventListener("click", async () => {
    const rows = [...box.children].filter((row) => !wantsWarnings() || row.classList.contains("wrong"));
    const text = rows.map((row) => [...row.children].map((c) => c.textContent).filter(Boolean).join(" ")).join("\n");
    try {
      await navigator.clipboard.writeText(text);
      $("log-copy").textContent = "Copied";
    } catch (e) {
      notice(`The log could not be copied: ${e}`);
    }
    setTimeout(() => ($("log-copy").textContent = "Copy"), 1500);
  });

  const log = $("log");
  const grip = $("log-grip");
  const resize = (height) => {
    // The log may take what the chart can spare above its smallest height in app.css.
    const room = log.offsetHeight + document.querySelector(".watch").offsetHeight - 264;
    log.style.height = `${Math.round(Math.min(Math.max(height, 96), Math.max(room, 96)))}px`;
    toBottom();
  };
  let drag = null;
  grip.addEventListener("pointerdown", (e) => {
    grip.setPointerCapture(e.pointerId);
    drag = { y: e.clientY, height: log.offsetHeight };
  });
  grip.addEventListener("pointermove", (e) => drag && resize(drag.height + drag.y - e.clientY));
  for (const end of ["pointerup", "pointercancel"]) grip.addEventListener(end, () => (drag = null));
  grip.addEventListener("keydown", (e) => {
    const step = { ArrowUp: 24, ArrowDown: -24 }[e.key];
    if (!step) return;
    e.preventDefault();
    resize(log.offsetHeight + step);
  });
  window.addEventListener("resize", () => log.style.height && resize(log.offsetHeight));
}

// The port

function status() {
  const { on, live, opening, error } = state.monitor;
  if (error) return error;
  if (!on) return state.port ? `Reads the node over USB (${state.port}) without restarting it` : "Plug in a board to monitor it";
  if (isBusy()) return "Paused while the port is in use";
  if (opening) return `Opening ${state.port}`;
  const last = points.at(-1);
  const quiet = Date.now() - (last?.at ?? startedAt);
  if (live && last && quiet < SILENT_AFTER) {
    const recent = since(5000);
    const rate = recent.length > 2 ? ((recent.length - 1) * 1000) / (last.at - recent[0].at) : null;
    return `Receiving over USB (${state.port}) from ${latest.uid}${rate ? `, ${rate.toFixed(rate < 1 ? 1 : 0)} reports a second` : ""}`;
  }
  if (quiet < SILENT_AFTER) return `Listening over USB (${state.port})`;
  return `No reports over USB (${state.port}) for ${duration(quiet)}`;
}

function renderBar() {
  const { on } = state.monitor;
  const toggle = $("monitor-toggle");
  setText(toggle, on ? "Stop monitor" : "Start monitor");
  toggle.disabled = isBusy() || state.monitor.opening || (!on && !state.port);
  $("reset-ask").disabled = !on || state.monitor.opening || isBusy();
  if (!on) confirmReset(false);
  const text = $("monitor-status");
  setText(text, status());
  text.className = state.monitor.error ? "error" : "";
}

function confirmReset(asking) {
  const had = !$("reset-confirm").hidden;
  if (had === asking) return;
  $("reset-confirm").hidden = !asking;
  $("reset-idle").hidden = asking;
}

const judged = ({ z, high_g, event }) => ({ z, high: high_g, event });
let startedAt = 0;

async function start() {
  if (!state.port) return;
  points = [];
  latest = null;
  selected = null;
  startedAt = Date.now();
  updateMonitor({ on: true, live: false, opening: true, error: null });
  refresh();
  const { port } = state;
  try {
    // Waits a few seconds for a port that is coming back from a reset.
    await backend.monitorStart(port, threshold);
    startedAt = Date.now();
    updateMonitor({ opening: false });
    addLine(Date.now(), "", `Monitor started on ${port}`, "app");
  } catch (e) {
    updateMonitor({ on: false, live: false, opening: false, error: `The monitor could not start: ${e}` });
  }
}

async function stop() {
  updateMonitor({ on: false, live: false, opening: false, error: null });
  await backend.monitorStop();
  addLine(Date.now(), "", "Monitor stopped", "app");
}

function refresh() {
  renderStats();
  renderEvents();
  renderBar();
  drawSoon();
}

function onEvent(event) {
  const at = event.at_ms;
  switch (event.kind) {
    case "telemetry": {
      const restarted = latest && event.n < latest.n;
      latest = event;
      if (restarted) addLine(at, "", "The node restarted", "app");
      points.push({
        at,
        n: event.n,
        peak: event.vib_peak_g ?? null,
        rms: event.vib_rms_g ?? null,
        temp: event.temp_c ?? null,
        press: event.press_hpa ?? null,
        seq: event.verdict?.seq ?? null,
        ...(event.verdict ? judged(event.verdict) : { z: null, high: null, event: null }),
      });
      if (points.length > KEEP_REPORTS) points.shift();
      if (!state.monitor.live) updateMonitor({ live: true });
      if (visible) refresh();
      break;
    }
    case "log": {
      const { level, text } = parseLog(event.text);
      if (text.trim()) addLine(at, level, text);
      break;
    }
    case "bad_report":
      addLine(at, "WARN", `A report could not be read (${event.error}): ${event.text}`);
      break;
    case "reconnected":
      addLine(at, "", "The port went away and came back", "app");
      break;
    case "closed":
      if (event.error) {
        addLine(at, "ERROR", `The monitor stopped: ${event.error}`, "app");
        updateMonitor({ on: false, live: false, error: `The monitor stopped: ${event.error}` });
      }
      break;
  }
}

export function showMonitor(shown) {
  visible = shown;
  if (!shown) return;
  refresh();
  toBottom();
}

export function initMonitor() {
  threshold = state.settings.threshold ?? threshold;
  $("threshold").value = threshold;
  initChart();
  initLog();
  setScale(scale);
  setSpan(span);
  $("threshold").addEventListener("change", applyThreshold);
  $("monitor-toggle").addEventListener("click", () => (state.monitor.on ? stop() : start()));
  $("reset-ask").addEventListener("click", () => {
    confirmReset(true);
    $("reset-yes").focus();
  });
  $("reset-no").addEventListener("click", () => {
    confirmReset(false);
    $("reset-ask").focus();
  });
  $("reset-yes").addEventListener("click", async () => {
    confirmReset(false);
    try {
      await backend.monitorReset();
    } catch (e) {
      notice(`The node could not be restarted: ${e}`);
    }
  });
  backend.onMonitorEvent(onEvent);
  onResume(start);
  let { port } = state;
  onChange(() => {
    if (state.port !== port) {
      port = state.port;
      // The monitor belongs to the port it was started on.
      if (state.monitor.on) stop();
    }
    if (visible) renderBar();
  });
  setInterval(() => visible && state.monitor.on && refresh(), 1000);
}
