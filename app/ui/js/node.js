// The node settings form: text fields in, a request for the backend out. These checks name the
// field to fix; the backend and the firmware check the values again.

const UID = /^(0x[0-9a-f_]{1,9}|[0-9_]{1,12})$/i;
const bytesOf = (text) => new TextEncoder().encode(text).length;

function parseUid(text) {
  const clean = text.trim().replaceAll("_", "");
  return UID.test(clean) ? Number(clean) : NaN;
}

function isAddress(text) {
  const parts = text.split(".");
  const fine = parts.length === 4 && parts.every((p) => /^(0|[1-9]\d{0,2})$/.test(p) && Number(p) <= 255);
  return fine && text !== "0.0.0.0" && text !== "255.255.255.255";
}

const whole = (text, min) => /^\d{1,5}$/.test(text) && Number(text) >= min && Number(text) <= 65535;

/** The first problem with the Wi-Fi password, or null. Same rules as the firmware. */
function passwordProblem(text) {
  const length = bytesOf(text);
  if (length === 0) return null;
  if (length === 64) return /^[0-9a-f]{64}$/i.test(text) ? null : "A 64 character Wi-Fi password must be all hex digits.";
  if (length < 8 || length > 64) return "The Wi-Fi password must have 8 to 63 characters, or none for an open network.";
  return /^[\x20-\x7e]+$/.test(text) ? null : "The Wi-Fi password can only have plain letters, digits and symbols, without accents.";
}

/** Checks the form's text fields. Returns `{ settings }` or `{ problem: { field, message } }`. */
export function readNode(form) {
  const uid = parseUid(form.uid);
  const password = passwordProblem(form.password);
  const ssid = bytesOf(form.ssid);
  const checks = [
    ["uid", uid > 0 && uid < 0xffffffff, "Enter the device UID, such as 0x32000001."],
    ["ssid", ssid >= 1 && ssid <= 32, "Enter the Wi-Fi network's name, up to 32 characters."],
    ["password", !password, password],
    ["gateway", isAddress(form.gateway.trim()), "Enter the gateway's IP address, such as 192.168.1.50."],
    ["gateway-port", whole(form.gatewayPort, 1), "The gateway's port must be 1 to 65535."],
    ["interval", whole(form.interval, 1), "Report every 1 to 65535 seconds."],
    ["heartbeat", whole(form.heartbeat, 0), "The heartbeat must be 0 (off) to 65535."],
    ["key-file", fileNameFine(form.keyFile), "Enter a name for the key file, such as nodes.tgwkeys.json."],
  ];
  const bad = checks.find(([, fine]) => !fine);
  if (bad) return { problem: { field: bad[0], message: bad[2] } };
  return {
    settings: {
      device_uid: form.uid.trim(),
      wifi_ssid: form.ssid,
      wifi_password: form.password,
      gateway: `${form.gateway.trim()}:${Number(form.gatewayPort)}`,
      sample_interval_secs: Number(form.interval),
      heartbeat_every: Number(form.heartbeat),
    },
  };
}

/** A plain file name: no folder, nothing Windows refuses. */
export function fileNameFine(name) {
  return /^[^\\/:*?"<>|\x00-\x1f]+$/.test(name) && !/^\.+$/.test(name) && !/[. ]$/.test(name);
}

/** Splits `192.168.1.50:9000`. */
export function splitGateway(text) {
  const [address, port] = (text ?? "").split(":");
  return { address: address ?? "", port: port ?? "" };
}
