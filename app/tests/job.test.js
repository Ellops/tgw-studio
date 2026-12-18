import assert from "node:assert/strict";
import { test } from "node:test";
import { apply, fail, finish, isRunning, newJob, progress, title } from "../ui/js/job.js";

const PARTS = { bootloader: 100, ota_data: null, app: 900 };
const run = (events, job = newJob(PARTS, 0)) => events.reduce((j, [e, at]) => apply(j, e, at), job);

test("a job counts the bytes of all its parts", () => {
  const job = run([
    [{ stage: "erasing", part: "ota_data" }, 900],
    [{ stage: "planned", total: 1000 }, 1000],
    [{ stage: "writing", part: "bootloader", done: 100, total: 100 }, 1100],
    [{ stage: "written", part: "bootloader", offset: 0, size: 100, skipped: false }, 1200],
    [{ stage: "writing", part: "app", done: 400, total: 900 }, 2000],
  ]);
  const p = progress(job, 2000);
  assert.equal(p.percent, 50);
  assert.equal(p.rate, 500);
  assert.equal(p.left, 1000);
  assert.equal(p.elapsed, 2000);
  assert.equal(job.parts.ota_data.state, "erased");
  assert.equal(job.parts.bootloader.state, "written");
  assert.equal(title(job), "Writing the app");
});

test("no speed before there is anything to measure", () => {
  const p = progress(newJob(PARTS, 0), 5000);
  assert.deepEqual([p.percent, p.rate, p.left], [0, null, null]);
  const early = run([[{ stage: "planned", total: 1000 }, 0], [{ stage: "writing", part: "app", done: 10, total: 900 }, 10]]);
  assert.equal(progress(early, 10).left, null);
});

test("a failure before the first write leaves the board untouched", () => {
  const job = fail(newJob(PARTS, 0), "no answer", 50);
  assert.equal(job.touched, false);
  assert.equal(isRunning(job), false);
  const later = fail(run([[{ stage: "erasing", part: "ota_data" }, 10]]), "cable", 50);
  assert.equal(later.touched, true);
});

test("a finished job keeps its time", () => {
  const job = finish(newJob(PARTS, 0), {}, 5600);
  assert.equal(progress(job, 99_999).elapsed, 5600);
  assert.equal(title(job), "Done");
});
