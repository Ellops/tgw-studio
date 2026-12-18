// A flash or provision job, built up from the backend's `flash:progress` events.

/** Needs this long before a speed means anything, ms. */
const MEASURE_FOR = 1000;

const NAMES = {
  bootloader: "the bootloader",
  partition_table: "the partition table",
  app: "the app",
  config: "the node settings",
  ota_data: "the boot choice",
};

/** `parts` lists what the job touches: `{ bootloader: 20560, ota_data: null, ... }`, with the
 *  bytes it writes or null for what it only erases. */
export function newJob(parts, now) {
  return {
    phase: "connecting",
    parts: Object.fromEntries(
      Object.entries(parts).map(([part, size]) => [part, { state: size == null ? "erase" : "next", done: 0, size }]),
    ),
    total: Object.values(parts).reduce((sum, size) => sum + (size ?? 0), 0),
    current: null,
    startedAt: now,
    writingSince: null,
    endedAt: null,
    /** The board's flash was changed, so a failure may leave it without a working app. */
    touched: false,
    error: null,
    report: null,
  };
}

const withPart = (job, part, change) => ({
  ...job,
  current: part,
  touched: true,
  parts: { ...job.parts, [part]: { ...job.parts[part], ...change } },
});

/** The job after one event. */
export function apply(job, event, now) {
  switch (event.stage) {
    case "erasing":
      return { ...withPart(job, event.part, { state: "erased" }), phase: "erasing" };
    case "planned":
      return { ...job, phase: "writing", total: event.total, writingSince: now };
    case "writing":
      return {
        ...withPart(job, event.part, { state: "writing", done: event.done, size: event.total }),
        phase: "writing",
      };
    case "verifying":
      return { ...withPart(job, event.part, { state: "checking" }), phase: "checking" };
    case "written":
      return {
        ...withPart(job, event.part, { state: "written", done: event.size, size: event.size, skipped: event.skipped }),
        phase: "writing",
      };
    case "resetting":
      return { ...job, phase: "resetting", current: null };
    default:
      return job;
  }
}

export const finish = (job, report, now) => ({ ...job, phase: "done", report, current: null, endedAt: now });
export const fail = (job, error, now) => ({ ...job, phase: "failed", error: String(error), endedAt: now });
export const isRunning = (job) => job != null && job.phase !== "done" && job.phase !== "failed";

/** What the progress bar says. `left` and `rate` are null until they can be measured. */
export function progress(job, now) {
  const done = Object.values(job.parts).reduce((sum, p) => sum + p.done, 0);
  const percent = job.total ? Math.min(100, Math.round((100 * done) / job.total)) : 0;
  const writing = job.writingSince == null ? 0 : now - job.writingSince;
  const measured = writing >= MEASURE_FOR && done > 0;
  const rate = measured ? (done / writing) * 1000 : null;
  return {
    done,
    total: job.total,
    percent,
    rate,
    left: measured ? ((job.total - done) / rate) * 1000 : null,
    elapsed: (job.endedAt ?? now) - job.startedAt,
  };
}

/** The heading over a running job. */
export function title(job) {
  const name = NAMES[job.current] ?? "the node";
  switch (job.phase) {
    case "connecting":
      return "Connecting to the board";
    case "erasing":
      return job.total ? "Getting the flash ready" : `Erasing ${name}`;
    case "writing":
      return `Writing ${job.current ? name : "the node"}`;
    case "checking":
      return `Checking ${name}`;
    case "resetting":
      return "Restarting the node";
    case "done":
      return "Done";
    default:
      return "The job stopped";
  }
}
