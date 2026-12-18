# TGW Studio

A desktop app, with a command line twin, that sets up telemetry nodes over USB. It flashes signed
firmware, gives each node its own Wi-Fi settings and command key, and shows what the node measures.
Written in Rust with [Tauri 2](https://tauri.app).

![The Monitor screen: live readings, a vibration chart with flagged knocks in red, and the node's log](docs/images/monitor.png)

The nodes are ESP32-C3 boards running
[`telemetry-node-esp32`](https://github.com/Ellops/telemetry-node-esp32). They report to
[`telemetry-gateway`](https://github.com/Ellops/telemetry-gateway), and their firmware packages are
signed with [`tgw-control-ota`](https://github.com/Ellops/tgw-control-ota).

## What it does

**Device.** Reads the chip, the app in each of the two update slots, which one starts, and whether
the node has its own settings.

![The Device screen: chip facts, node settings and a map of what is on the flash](docs/images/device.png)

**Flash & provision.** Checks a package's Ed25519 signature, SHA-256, hardware revision and size
before it opens the port. Then it writes the bootloader, partition table, app and node settings in
one job, and checks each part on the chip. The map shows what is written, erased and kept.

![The Flash & provision screen during a job: progress, a map of the flash and a table of its partitions](docs/images/flash.png)

**Monitor.** Plots the vibration peaks the node sends five times a second and flags the ones that
stand out, using [`spikeguard`](https://github.com/Ellops/spikeguard). The dashed line is the real
limit each report was judged by: the baseline keeps learning, so it moves. A new threshold judges the
last 30 minutes again.

The screenshots replay readings recorded from a real board. Its MAC address is masked.

## Install

Installers for Windows, macOS and Linux are on the
[releases page](https://github.com/Ellops/tgw-studio/releases), next to the command line tool.

**They are not signed**, so the system warns you the first time:

- **Windows:** SmartScreen says it protected your PC. Click *More info*, then *Run anyway*.
- **macOS:** open the app once, then allow it in *System Settings, Privacy & Security*.
- **Linux:** your user needs access to serial ports: `sudo usermod -aG dialout $USER`
  (`uucp` on Arch), then log in again.

## Set up a node

1. Plug the board in. In **Device**, click *Read device*.
2. In **App settings**, paste the OTA public key your packages are signed with. Only flashing
   firmware needs it.
3. In **Flash & provision**, choose a package, fill in the node's settings and start the job. To
   change only the settings, untick *Write the firmware*.
4. Import the key file on the gateway with the command the app shows, then delete the file.

Or from a terminal. It asks for the Wi-Fi password, or reads it from `TGW_WIFI_PASSWORD`:

```bash
tgw-studio ports
tgw-studio info --port COM4
tgw-studio flash --help      # and provision, unprovision, inspect
tgw-studio monitor --port COM4 --raw
```

### Where secrets go

- The **Wi-Fi password** goes to the node and nowhere else. It is never saved on the computer or
  written to a log.
- Each node gets its own random **command key**. It goes to the node and to a key file for the
  gateway, and the file is saved before the node is written, so a key never exists only on a chip.
- The node keeps both in plain flash: flash encryption is not set up. Someone holding the board can
  read them, which is why no two boards share a command key.

## How it is built

| Part | What it holds |
| --- | --- |
| `crates/tgw-studio-core` | Everything that matters: package checks, flashing through `espflash`, node settings, key files, the monitor and the spike watch. No UI. |
| `crates/tgw-studio-cli` | The command line tool. |
| `app/src-tauri` | Tauri commands over the core. One job at a time, and the window stays open until it ends. |
| `app/ui` | The screens, in plain JavaScript modules without a build step. |

The node settings format, the wire protocol and the signature checks come from the same crates the
firmware uses, pinned to the commits this tool was tested with. `unsafe` code is forbidden.

```bash
cargo test --workspace            # the core, without hardware
cd app && npm test                # the UI's logic: axes, job progress, form checks
npx @tauri-apps/cli@2.13.1 build  # in app/: the app and its installer
```

Linux also needs `libudev-dev`, `libwebkit2gtk-4.1-dev` and `librsvg2-dev`.

## Limits

- One board profile so far: ESP32-C3 with 4 MB flash. Others go in
  [`board.rs`](crates/tgw-studio-core/src/board.rs).
- Tried on real hardware on Windows only, with an ESP32-C3 SuperMini, an MPU-9250 and a BMP280. The
  macOS and Linux builds come from CI.

## License

[MIT](LICENSE). The app bundles the Barlow typeface under the
[SIL Open Font License](app/ui/fonts/OFL.txt), and an ESP-IDF bootloader by Espressif under the
[Apache License 2.0](crates/tgw-studio-core/assets/esp32c3-4mb/LICENSE-bootloader).
