// Backend check page: calls every command once by hand. Phase 5 replaces it.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);
const show = (id, value) => {
  $(id).textContent = typeof value === "string" ? value : JSON.stringify(value, null, 2);
};
const BOARD = "esp32c3-4mb";
const logLines = [];

async function run(target, job) {
  try {
    show(target, await job());
  } catch (e) {
    show(target, `error: ${e}`);
  }
}

async function refreshPorts() {
  const ports = await invoke("list_ports");
  $("port").replaceChildren(
    ...ports.map((p) => {
      const option = document.createElement("option");
      option.value = p.name;
      option.textContent = `${p.name} (${p.kind}${p.product ? ", " + p.product : ""})`;
      return option;
    }),
  );
}

$("refresh").onclick = () => refreshPorts();
$("info").onclick = () =>
  run("device", () => invoke("device_info", { port: $("port").value, board: BOARD }));

$("mon-start").onclick = () =>
  run("log", () => invoke("monitor_start", { port: $("port").value }).then(() => "monitor started"));
$("mon-reset").onclick = () => run("log", () => invoke("monitor_reset").then(() => ""));
$("mon-stop").onclick = () => run("log", () => invoke("monitor_stop").then(() => "monitor stopped"));

$("inspect").onclick = () =>
  run("package", () =>
    invoke("inspect_package", { path: $("pkg").value, otaKey: $("key").value, board: BOARD }),
  );
$("flash").onclick = () =>
  run("package", () =>
    invoke("flash_firmware", {
      port: $("port").value,
      board: BOARD,
      package: $("pkg").value,
      otaKey: $("key").value,
      node: null,
    }),
  );

listen("monitor:event", ({ payload }) => {
  if (payload.kind === "telemetry") {
    show("report", payload);
    return;
  }
  logLines.push(payload.kind === "log" ? payload.text : JSON.stringify(payload));
  if (logLines.length > 200) logLines.shift();
  show("log", logLines.join("\n"));
});

listen("flash:progress", ({ payload }) => {
  show("device", payload);
});

refreshPorts();
