// Numbers, times and log lines as the screens show them.

const whole = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 });

export const count = (n) => whole.format(n);
export const bytes = (n) => `${count(n)} bytes`;
/** Flash sizes are powers of two: 1 KB is 1,024 bytes here, as in a partition table. */
export const kb = (n) => `${count(n / 1024)} KB`;
export const mb = (n) => `${count(n / 1024 / 1024)} MB`;
export const hex = (n, digits = 6) => `0x${n.toString(16).toUpperCase().padStart(digits, "0")}`;
/** A reading, or a dash when the node has none. */
export const reading = (v, digits, unit) => (v == null ? "–" : `${v.toFixed(digits)} ${unit}`);

const two = (n) => String(n).padStart(2, "0");

/** Local time of day. */
export function clock(ms) {
  const d = new Date(ms);
  return `${two(d.getHours())}:${two(d.getMinutes())}:${two(d.getSeconds())}`;
}

/** The two largest units of a duration. */
export function duration(ms) {
  const s = Math.floor(ms / 1000);
  const parts = [
    [Math.floor(s / 86400), "d"],
    [Math.floor(s / 3600) % 24, "h"],
    [Math.floor(s / 60) % 60, "min"],
    [s % 60, "s"],
  ];
  const first = parts.findIndex(([n]) => n > 0);
  if (first < 0) return "0 s";
  return parts
    .slice(first, first + 2)
    .filter(([n]) => n > 0)
    .map(([n, unit]) => `${n} ${unit}`)
    .join(" ");
}

/** Splits a node's log line into its level and text. Handles the firmware's `WARN - ` and the
 *  bootloader's `W (123) `. */
export function parseLog(text) {
  const app = /^(TRACE|DEBUG|INFO|WARN|ERROR) - (.*)$/s.exec(text);
  if (app) return { level: app[1], text: app[2] };
  const boot = /^([VDIWE]) \((\d+)\) (.*)$/s.exec(text);
  if (boot) {
    const level = { V: "TRACE", D: "DEBUG", I: "INFO", W: "WARN", E: "ERROR" }[boot[1]];
    return { level, text: boot[3] };
  }
  return { level: "", text };
}

export const isWarning = (level) => level === "WARN" || level === "ERROR";

/** Error texts start in lower case; on their own they are sentences. */
export const sentence = (text) => text.charAt(0).toUpperCase() + text.slice(1);

/** Splits a path into its folder and file name, for either separator. */
export function splitPath(path) {
  const at = Math.max(path.lastIndexOf("\\"), path.lastIndexOf("/"));
  return at < 0 ? { folder: "", file: path } : { folder: path.slice(0, at), file: path.slice(at + 1) };
}

export function joinPath(folder, file) {
  if (!folder) return file;
  const sep = folder.includes("\\") ? "\\" : "/";
  return folder.endsWith(sep) ? folder + file : folder + sep + file;
}

/** The last two folders of a path, enough to recognise it. */
export function shortFolder(folder) {
  const parts = folder.split(/[\\/]/).filter(Boolean);
  return parts.length <= 2 ? folder : parts.slice(-2).join(folder.includes("\\") ? "\\" : "/");
}
