// Axes and downsampling for the vibration chart. No drawing here.

/** Round tick values 1, 2, 5 × 10^n inside [lo, hi]. */
export function logTicks(lo, hi) {
  const ticks = [];
  for (let e = Math.floor(Math.log10(lo)); e <= Math.ceil(Math.log10(hi)); e++) {
    for (const m of [1, 2, 5]) {
      const v = Number((m * 10 ** e).toPrecision(1));
      if (v >= lo && v <= hi) ticks.push(v);
    }
  }
  return ticks;
}

/** A round step that splits [0, hi] into at most `most` parts, and the multiples of it. */
export function linearTicks(hi, most = 5) {
  const raw = hi / most;
  const base = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 2.5, 5, 10].map((m) => m * base).find((s) => s >= raw * 0.999);
  const ticks = [];
  for (let i = 0; i * step < hi + step * 0.999; i++) ticks.push(Number((i * step).toPrecision(6)));
  return ticks;
}

/** The value range to show, with room over the highest peak. */
export function domain(kind, points) {
  let top = 0;
  let low = Infinity;
  for (const p of points) {
    if (p.peak == null) continue;
    top = Math.max(top, p.peak, p.high ?? 0);
    if (p.rms > 0) low = Math.min(low, p.rms);
  }
  if (kind === "linear") {
    const ticks = linearTicks(Math.max(top, 0.02));
    return { lo: 0, hi: ticks.at(-1), ticks };
  }
  const lo = Math.max(1e-4, Math.min(Number.isFinite(low) ? low * 0.8 : 0.002, 0.004));
  const hi = Math.max(top * 1.5, 0.03);
  return { lo, hi, ticks: logTicks(lo, hi) };
}

/** Maps a value to 0 (bottom) … 1 (top). */
export function fraction(kind, { lo, hi }, v) {
  if (kind === "linear") return (v - lo) / (hi - lo);
  return (Math.log10(Math.max(v, lo)) - Math.log10(lo)) / (Math.log10(hi) - Math.log10(lo));
}

/** Drops ticks that would sit closer than `gap` px to the one below. */
export function spaced(ticks, y, gap) {
  const kept = [];
  for (const v of ticks) {
    if (!kept.length || Math.abs(y(v) - y(kept.at(-1))) >= gap) kept.push(v);
  }
  return kept;
}

/** Splits points where reports stopped for longer than `gap` ms, so no line bridges a reset. */
export function runs(points, gap = 1500) {
  const out = [];
  for (const p of points) {
    const run = out.at(-1);
    if (run && p.at - run.at(-1).at <= gap) run.push(p);
    else out.push([p]);
  }
  return out;
}

/** At most about two points per `px` pixels, keeping each bucket's lowest and highest peak: a
 *  spike must never vanish because the window is long. */
export function thin(points, x, px = 1.5) {
  if (points.length < 3) return points;
  const width = x(points.at(-1).at) - x(points[0].at);
  if (points.length <= (2 * width) / px) return points;
  const out = [];
  let bucket = [];
  let edge = x(points[0].at) + px;
  const flush = () => {
    if (!bucket.length) return;
    let lo = bucket[0];
    let hi = bucket[0];
    for (const p of bucket) {
      if (p.peak < lo.peak) lo = p;
      if (p.peak > hi.peak) hi = p;
    }
    if (lo === hi) out.push(lo);
    else out.push(...(lo.at < hi.at ? [lo, hi] : [hi, lo]));
    bucket = [];
  };
  for (const p of points) {
    if (x(p.at) > edge) {
      flush();
      edge = x(p.at) + px;
    }
    bucket.push(p);
  }
  flush();
  return out;
}

/** The index of the point nearest to time `at`; points are in time order. */
export function nearest(points, at) {
  let lo = 0;
  let hi = points.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (points[mid].at < at) lo = mid + 1;
    else hi = mid;
  }
  return lo > 0 && at - points[lo - 1].at <= points[lo].at - at ? lo - 1 : lo;
}

/** Groups flagged reports into the events the backend numbered, oldest first. */
export function eventsIn(points) {
  const events = [];
  for (const p of points) {
    if (p.event == null) continue;
    let e = events.at(-1);
    if (!e || e.id !== p.event) {
      e = { id: p.event, from: p.at, to: p.at, reports: 0, top: p, z: 0 };
      events.push(e);
    }
    e.to = p.at;
    e.reports += 1;
    if (p.peak > e.top.peak) e.top = p;
    if (Math.abs(p.z ?? 0) > Math.abs(e.z)) e.z = p.z;
  }
  return events;
}
