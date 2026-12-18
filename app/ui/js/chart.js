// Draws the vibration chart on a canvas, at the size it has on screen.

import { domain, eventsIn, fraction, runs, spaced, thin } from "./scale.js";

const INK = "#000";
const SOFT = "#465050";
const RULE = "#C9D0CE";
const SHEET = "#F4F6F6";
const RMS = "#B9C2C0";
const RED = "#C8102E";
const BAND = "rgb(200 16 46 / 8%)";
const FONT = '500 14px "Barlow Condensed", "Segoe UI", sans-serif';

const PAD = { left: 52, right: 14, top: 44, bottom: 24 };
/** Event marks closer than this are drawn without their number. */
const MARK_WIDTH = 26;
/** Space around a flagged stretch, so a single report still has a visible band. */
const BAND_PAD = 3;

const STEP = { 60: [15, "s", 1], 300: [60, "min", 60], 1800: [300, "min", 60] };

/** `0.0113`: three significant digits. */
const short = (v) => Number(v.toPrecision(3)).toString();

export class Chart {
  constructor(canvas) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    this.view = null;
  }

  /** Fits the backing store to the size on screen. */
  resize() {
    const ratio = window.devicePixelRatio || 1;
    const { clientWidth: width, clientHeight: height } = this.canvas;
    const [w, h] = [Math.round(width * ratio), Math.round(height * ratio)];
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    this.ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    return { width, height };
  }

  /** The time under a horizontal position, ms. */
  timeAt(px) {
    const { x0, x1, from, to } = this.view;
    return from + ((px - x0) / (x1 - x0)) * (to - from);
  }

  /** `points` are the reports in the window, oldest first; the window ends at `now`. */
  draw({ points, now, seconds, kind, threshold, selected }) {
    const { ctx } = this;
    const { width, height } = this.resize();
    ctx.clearRect(0, 0, width, height);
    if (width < 120 || height < 90) return;

    const box = { x0: PAD.left, x1: width - PAD.right, y0: PAD.top, y1: height - PAD.bottom };
    const from = now - seconds * 1000;
    const x = (at) => box.x0 + ((at - from) / (now - from)) * (box.x1 - box.x0);
    const scale = domain(kind, points);
    const y = (v) => box.y1 - Math.min(1, Math.max(0, fraction(kind, scale, v))) * (box.y1 - box.y0);
    this.view = { ...box, from, to: now };

    ctx.font = FONT;
    ctx.lineJoin = "round";
    this.axes(box, scale, kind, x, y, now, seconds);

    const events = eventsIn(points);
    for (const e of events) {
      ctx.fillStyle = BAND;
      const [a, b] = this.band(e, x, box);
      ctx.fillRect(a, box.y0, b - a, box.y1 - box.y0);
    }

    const drawn = runs(points.filter((p) => p.peak != null)).map((run) => thin(run, x));
    for (const run of drawn) this.area(run, x, y, box);
    this.lines(drawn, x, y, INK, 1.6);
    // The flagged stretches again, in red, over the black line.
    if (events.length) {
      ctx.save();
      ctx.beginPath();
      for (const e of events) {
        const [a, b] = this.band(e, x, box);
        ctx.rect(a, 0, b - a, height);
      }
      ctx.clip();
      this.lines(drawn, x, y, RED, 2.2);
      ctx.restore();
    }

    this.flagLine(drawn, events, x, y, box, threshold);
    this.marks(events, x, box);
    if (selected) this.cursor(selected, x, y, box);
  }

  band(e, x, box) {
    return [Math.max(box.x0, x(e.from) - BAND_PAD), Math.min(box.x1 + BAND_PAD, x(e.to) + BAND_PAD)];
  }

  axes(box, scale, kind, x, y, now, seconds) {
    const { ctx } = this;
    ctx.strokeStyle = RULE;
    ctx.lineWidth = 1;
    ctx.fillStyle = SOFT;
    ctx.textAlign = "right";
    ctx.textBaseline = "middle";
    for (const v of spaced(scale.ticks, y, 20)) {
      const at = Math.round(y(v)) + 0.5;
      ctx.beginPath();
      ctx.moveTo(box.x0, at);
      ctx.lineTo(box.x1, at);
      ctx.stroke();
      ctx.fillText(kind === "linear" && v === 0 ? "0" : short(v), box.x0 - 8, at);
    }
    const [step, unit, per] = STEP[seconds];
    ctx.textBaseline = "alphabetic";
    for (let back = seconds; back >= 0; back -= step) {
      const last = back === 0;
      ctx.textAlign = last ? "right" : back === seconds ? "left" : "center";
      const label = last ? "now" : `−${back / per} ${unit}`;
      ctx.fillText(label, x(now - back * 1000), box.y1 + 18);
    }
  }

  area(run, x, y, box) {
    const known = run.filter((p) => p.rms != null);
    if (known.length < 2) return;
    const { ctx } = this;
    ctx.beginPath();
    ctx.moveTo(x(known[0].at), box.y1);
    for (const p of known) ctx.lineTo(x(p.at), y(p.rms));
    ctx.lineTo(x(known.at(-1).at), box.y1);
    ctx.closePath();
    ctx.fillStyle = RMS;
    ctx.fill();
  }

  lines(drawn, x, y, color, width) {
    const { ctx } = this;
    ctx.beginPath();
    for (const run of drawn) {
      ctx.moveTo(x(run[0].at), y(run[0].peak));
      for (const p of run) ctx.lineTo(x(p.at), y(p.peak));
    }
    ctx.strokeStyle = color;
    ctx.lineWidth = width;
    ctx.stroke();
  }

  /** The limit each report was judged by. It moves as the baseline learns. */
  flagLine(drawn, events, x, y, box, threshold) {
    const { ctx } = this;
    let first = null;
    let last = null;
    ctx.beginPath();
    for (const run of drawn) {
      let pen = false;
      for (const p of run) {
        if (p.high == null) continue;
        if (pen) ctx.lineTo(x(p.at), y(p.high));
        else ctx.moveTo(x(p.at), y(p.high));
        pen = true;
        first ??= p;
        last = p;
      }
    }
    if (!last) return;
    ctx.setLineDash([7, 4]);
    ctx.strokeStyle = INK;
    ctx.lineWidth = 1.2;
    ctx.stroke();
    ctx.setLineDash([]);

    // The label goes over the widest stretch of the line without flags.
    const text = `Flag line, ${threshold} σ = ${short(last.high)} g`;
    const width = ctx.measureText(text).width + 12;
    let edge = x(first.at);
    let gap = [edge, edge];
    const bands = events.map((e) => this.band(e, x, box));
    for (const [a, b] of [...bands, [box.x1, box.x1]]) {
      if (a - edge > gap[1] - gap[0]) gap = [edge, a];
      edge = Math.max(edge, b);
    }
    if (gap[1] - gap[0] < width) return;
    const middle = (gap[0] + gap[1]) / 2;
    const top = y(last.high) - 24;
    ctx.globalAlpha = 0.85;
    ctx.fillStyle = SHEET;
    ctx.fillRect(middle - width / 2, top, width, 19);
    ctx.globalAlpha = 1;
    ctx.fillStyle = INK;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillText(text, middle, top + 10);
  }

  /** Brackets with numbered warning signs over the plot. */
  marks(events, x, box) {
    const { ctx } = this;
    ctx.strokeStyle = RED;
    ctx.fillStyle = RED;
    ctx.lineWidth = 1.5;
    ctx.textAlign = "center";
    ctx.textBaseline = "alphabetic";
    let free = -Infinity;
    // Newest first, so the latest event keeps its number where marks are crowded.
    for (const e of [...events].reverse()) {
      const [a, b] = this.band(e, x, box);
      const top = box.y0 - 10;
      ctx.beginPath();
      ctx.moveTo(a, top + 6);
      ctx.lineTo(a, top);
      ctx.lineTo(b, top);
      ctx.lineTo(b, top + 6);
      ctx.stroke();
      const middle = (a + b) / 2;
      if (free !== -Infinity && free - middle < MARK_WIDTH) continue;
      free = middle;
      ctx.beginPath();
      ctx.moveTo(middle, top - 25);
      ctx.lineTo(middle + 12, top - 4);
      ctx.lineTo(middle - 12, top - 4);
      ctx.closePath();
      ctx.stroke();
      ctx.save();
      ctx.font = `600 ${e.id > 99 ? 9 : e.id > 9 ? 11 : 13}px "Barlow Condensed", "Segoe UI", sans-serif`;
      ctx.fillText(String(e.id), middle, top - 7);
      ctx.restore();
    }
  }

  cursor(p, x, y, box) {
    const { ctx } = this;
    const at = x(p.at);
    if (at < box.x0 || at > box.x1 + 1) return;
    ctx.strokeStyle = INK;
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(at, box.y0);
    ctx.lineTo(at, box.y1);
    ctx.stroke();
    if (p.peak == null) return;
    ctx.beginPath();
    ctx.arc(at, y(p.peak), 4.5, 0, 2 * Math.PI);
    ctx.fillStyle = p.event == null ? INK : RED;
    ctx.fill();
    ctx.strokeStyle = SHEET;
    ctx.lineWidth = 1.5;
    ctx.stroke();
  }
}

/** A small line of one reading over time, scaled to its own range. */
export function sparkPath(values, width = 220, height = 40, least = 0) {
  if (values.length < 2) return "";
  const lo = Math.min(...values);
  const hi = Math.max(...values);
  const span = Math.max(hi - lo, least) || 1;
  const base = (lo + hi) / 2 - span / 2;
  const points = values.map((v, i) => {
    const px = (i / (values.length - 1)) * width;
    const py = height - 3 - ((v - base) / span) * (height - 6);
    return `${px.toFixed(1)} ${py.toFixed(1)}`;
  });
  return `M${points.join("L")}`;
}
