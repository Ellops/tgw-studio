// The Tauri commands and events, by name. Every command rejects with a message for people.

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

export const listBoards = () => invoke("list_boards");
export const listPorts = () => invoke("list_ports");
export const deviceInfo = (port, board) => invoke("device_info", { port, board });

export const getSettings = () => invoke("get_settings");
export const saveSettings = (settings) => invoke("save_settings", { settings });
export const checkOtaKey = (key) => invoke("check_ota_key", { key });

export const pickPackage = () => invoke("pick_package");
export const inspectPackage = (path, otaKey, board) => invoke("inspect_package", { path, otaKey, board });
export const defaultKeyFolder = () => invoke("default_key_folder");
export const pickKeyFolder = (current) => invoke("pick_key_folder", { current });
export const keyStatus = (keyFile, uid) => invoke("key_status", { keyFile, uid });

export const flashFirmware = (port, board, pkg, otaKey, node) =>
  invoke("flash_firmware", { port, board, package: pkg, otaKey, node });
export const provision = (port, board, node) => invoke("provision", { port, board, node });
export const unprovision = (port, board) => invoke("unprovision", { port, board });

export const monitorStart = (port, threshold) => invoke("monitor_start", { port, threshold });
export const monitorStop = () => invoke("monitor_stop");
export const monitorReset = () => invoke("monitor_reset");
export const monitorThreshold = (threshold) => invoke("monitor_threshold", { threshold });

export const onFlashProgress = (f) => listen("flash:progress", (e) => f(e.payload));
export const onMonitorEvent = (f) => listen("monitor:event", (e) => f(e.payload));
export const onCloseBlocked = (f) => listen("app:close-blocked", () => f());
