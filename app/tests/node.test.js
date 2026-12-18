import assert from "node:assert/strict";
import { test } from "node:test";
import { fileNameFine, readNode, splitGateway } from "../ui/js/node.js";

const GOOD = {
  uid: "0x32000001",
  ssid: "bench-lab",
  password: "correct horse",
  gateway: "192.168.1.50",
  gatewayPort: "9000",
  interval: "5",
  heartbeat: "6",
  keyFile: "nodes.tgwkeys.json",
};
const problem = (change) => readNode({ ...GOOD, ...change }).problem?.field;

test("a good form becomes the backend's settings", () => {
  assert.deepEqual(readNode(GOOD).settings, {
    device_uid: "0x32000001",
    wifi_ssid: "bench-lab",
    wifi_password: "correct horse",
    gateway: "192.168.1.50:9000",
    sample_interval_secs: 5,
    heartbeat_every: 6,
  });
});

test("UIDs read as the backend reads them", () => {
  for (const uid of ["0x32000001", "838860801", " 0X3200_0001 "]) assert.equal(problem({ uid }), undefined, uid);
  for (const uid of ["", "0", "0x0", "0xFFFFFFFF", "4294967295", "99999999999", "node-1", "1e3", "-1"]) {
    assert.equal(problem({ uid }), "uid", uid);
  }
});

test("passwords follow the firmware's rules", () => {
  for (const password of ["", "12345678", "x".repeat(63), "a1".repeat(32)]) assert.equal(problem({ password }), undefined);
  for (const password of ["1234567", "x".repeat(65), "z".repeat(64), "senha-é-longa"]) {
    assert.equal(problem({ password }), "password", password);
  }
});

test("lengths count bytes, as the firmware does", () => {
  assert.equal(problem({ ssid: "é".repeat(16) }), undefined);
  assert.equal(problem({ ssid: "é".repeat(17) }), "ssid");
  assert.equal(problem({ ssid: "" }), "ssid");
});

test("gateway, port and counters stay in range", () => {
  for (const gateway of ["", "gateway.local", "192.168.1", "192.168.1.256", "0.0.0.0", "01.2.3.4"]) {
    assert.equal(problem({ gateway }), "gateway", gateway);
  }
  assert.equal(problem({ gatewayPort: "0" }), "gateway-port");
  assert.equal(problem({ gatewayPort: "70000" }), "gateway-port");
  assert.equal(problem({ interval: "0" }), "interval");
  assert.equal(problem({ interval: "" }), "interval");
  assert.equal(problem({ heartbeat: "0" }), undefined);
  assert.equal(problem({ heartbeat: "1.5" }), "heartbeat");
});

test("the key file is a name, not a path", () => {
  for (const name of ["nodes.tgwkeys.json", "bancada 2.json"]) assert.ok(fileNameFine(name), name);
  for (const name of ["", "..", "a/b.json", "C:\\a.json", "a?.json", "a.json "]) assert.ok(!fileNameFine(name), name);
});

test("a saved gateway splits into its fields", () => {
  assert.deepEqual(splitGateway("10.0.0.2:9000"), { address: "10.0.0.2", port: "9000" });
  assert.deepEqual(splitGateway(undefined), { address: "", port: "" });
});
