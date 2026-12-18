import assert from "node:assert/strict";
import { test } from "node:test";
import { domain, eventsIn, fraction, linearTicks, logTicks, nearest, runs, spaced, thin } from "../ui/js/scale.js";

test("ticks are round numbers", () => {
  assert.deepEqual(logTicks(0.0015, 0.25), [0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2]);
  assert.deepEqual(linearTicks(0.151), [0, 0.05, 0.1, 0.15, 0.2]);
  assert.deepEqual(linearTicks(0.02), [0, 0.005, 0.01, 0.015, 0.02]);
});

test("the range holds every peak and the flag line", () => {
  const points = [{ peak: 0.006, rms: 0.004, high: 0.0115 }, { peak: 0.9, rms: 0.3, high: 0.0115 }];
  for (const kind of ["log", "linear"]) {
    const d = domain(kind, points);
    assert.ok(fraction(kind, d, 0.9) <= 1 && fraction(kind, d, 0.0115) > 0, kind);
  }
  // Nothing to show yet, or a node without an accelerometer.
  for (const kind of ["log", "linear"]) {
    const d = domain(kind, [{ peak: null }]);
    assert.ok(d.hi > d.lo && d.ticks.length > 1, kind);
  }
});

test("crowded ticks are dropped", () => {
  assert.deepEqual(spaced([1, 2, 3, 10], (v) => v, 2), [1, 3, 10]);
});

test("a line never bridges a silence", () => {
  const points = [0, 200, 400, 5000, 5200].map((at) => ({ at }));
  assert.deepEqual(runs(points).map((r) => r.length), [3, 2]);
  assert.deepEqual(runs([]), []);
});

test("thinning keeps a one-report spike", () => {
  const points = Array.from({ length: 9000 }, (_, i) => ({ at: i * 200, peak: 0.005 + (i % 7) * 1e-4 }));
  points[4321].peak = 0.9;
  const x = (at) => (at / 1_800_000) * 600;
  const thinned = thin(points, x);
  assert.ok(thinned.length < 900, String(thinned.length));
  assert.ok(thinned.includes(points[4321]));
  assert.ok(thinned.every((p, i) => i === 0 || p.at > thinned[i - 1].at), "still in time order");
  const short = points.slice(0, 300);
  assert.equal(thin(short, (at) => at / 70), short, "a short window is drawn as it is");
});

test("nearest finds the closest report", () => {
  const points = [0, 200, 400].map((at) => ({ at }));
  assert.equal(nearest(points, -50), 0);
  assert.equal(nearest(points, 290), 1);
  assert.equal(nearest(points, 310), 2);
  assert.equal(nearest(points, 9999), 2);
});

test("flagged reports group by the backend's event number", () => {
  const p = (at, peak, event, z) => ({ at, peak, event, z });
  const events = eventsIn([p(0, 0.02, 1, 5), p(200, 0.006, null, 0), p(400, 0.15, 1, 90), p(9000, 0.012, 2, 3.8)]);
  assert.equal(events.length, 2);
  assert.deepEqual([events[0].reports, events[0].top.peak, events[0].z, events[0].to], [2, 0.15, 90, 400]);
});
