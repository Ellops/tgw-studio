import assert from "node:assert/strict";
import { test } from "node:test";
import { duration, hex, joinPath, kb, parseLog, reading, shortFolder, splitPath } from "../ui/js/format.js";

test("sizes and addresses read like a partition table", () => {
  assert.equal(kb(0x1e0000), "1,920 KB");
  assert.equal(hex(0x10000), "0x010000");
  assert.equal(hex(0, 1), "0x0");
});

test("durations show their two largest units", () => {
  assert.equal(duration(0), "0 s");
  assert.equal(duration(124_854), "2 min 4 s");
  assert.equal(duration(3_600_000), "1 h");
  assert.equal(duration(90_061_000), "1 d 1 h");
});

test("a missing reading is a dash, not a zero", () => {
  assert.equal(reading(null, 2, "g"), "–");
  assert.equal(reading(undefined, 2, "g"), "–");
  assert.equal(reading(0, 3, "g"), "0.000 g");
});

test("log levels come from the firmware's and the bootloader's formats", () => {
  assert.deepEqual(parseLog("WARN - OTA updates disabled"), { level: "WARN", text: "OTA updates disabled" });
  assert.deepEqual(parseLog("I (24) boot: chip revision: v0.4"), { level: "INFO", text: "boot: chip revision: v0.4" });
  assert.deepEqual(parseLog("ESP-ROM:esp32c3-api1"), { level: "", text: "ESP-ROM:esp32c3-api1" });
});

test("paths split and join with their own separator", () => {
  const path = "C:\\Users\\me\\Documents\\tgw\\bench.tgwkeys.json";
  const { folder, file } = splitPath(path);
  assert.equal(file, "bench.tgwkeys.json");
  assert.equal(joinPath(folder, file), path);
  assert.equal(shortFolder(folder), "Documents\\tgw");
  assert.equal(joinPath("/home/me/tgw", "a.json"), "/home/me/tgw/a.json");
  assert.equal(joinPath("C:\\", "a.json"), "C:\\a.json");
});
