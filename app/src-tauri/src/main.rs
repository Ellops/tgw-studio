//! TGW Studio, the desktop app: Tauri commands over `tgw-studio-core`.
//!
//! Serial work blocks, so it runs on Tauri's blocking pool. Flash progress goes out as
//! `flash:progress` events ([`FlashEvent`]) and the monitor's output as `monitor:event` events
//! ([`Seen`]). One job runs at a time. A job checks its arguments, then stops the monitor so it
//! can open the port.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![expect(
    clippy::needless_pass_by_value,
    reason = "Tauri commands receive owned, deserialized arguments"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow, WindowEvent};
use tauri_plugin_dialog::DialogExt;
use tgw_studio_core::apps::Installed;
use tgw_studio_core::board::{self, Board};
use tgw_studio_core::config::{NodeSettings, RecordState};
use tgw_studio_core::flash::{self, DeviceSummary, FlashEvent, MapEntry, Session};
use tgw_studio_core::keys::{KeyFile, parse_uid};
use tgw_studio_core::monitor::{DEFAULT_BAUD, Monitor, MonitorEvent};
use tgw_studio_core::package::{Package, PackageInfo, TrustedKey};
use tgw_studio_core::ports::{self, PortInfo};
use tgw_studio_core::provision::{self, Prepared, ProvisionReport, Ready};
use tgw_studio_core::watch::{DEFAULT_THRESHOLD, Verdict, Watch};

/// Event carrying a [`FlashEvent`].
const FLASH_EVENT: &str = "flash:progress";
/// Event carrying what the monitor [`Seen`].
const MONITOR_EVENT: &str = "monitor:event";
/// Event telling the UI that closing the window was refused because a job is running.
const CLOSE_BLOCKED_EVENT: &str = "app:close-blocked";

type Res<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Default)]
struct AppState {
    monitor: Mutex<Option<Monitor>>,
    /// Judges the running monitor's reports.
    watch: Mutex<Option<Arc<Mutex<Watch>>>>,
    busy: AtomicBool,
}

/// Marks a job as running until dropped.
struct Busy<'a>(&'a AtomicBool);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl AppState {
    fn claim(&self) -> Res<Busy<'_>> {
        if self.busy.swap(true, Ordering::AcqRel) {
            return Err("another job is running".into());
        }
        Ok(Busy(&self.busy))
    }

    /// Stops the monitor, so a job can open the port.
    fn stop_monitor(&self) {
        let monitor = self.monitor.lock().ok().and_then(|mut slot| slot.take());
        if let Some(monitor) = monitor {
            monitor.stop();
        }
    }
}

/// Runs serial work off the UI thread.
async fn blocking<T: Send + 'static>(job: impl FnOnce() -> Res<T> + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(job)
        .await
        .map_err(err)?
}

fn find_board(id: &str) -> Res<&'static Board> {
    board::find(id).ok_or_else(|| format!("unknown board {id:?}"))
}

fn read_package(path: &str) -> Res<Package> {
    let bytes = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    Package::parse(bytes).map_err(err)
}

fn progress(app: &AppHandle) -> impl FnMut(FlashEvent) + '_ {
    move |event| {
        let _ = app.emit(FLASH_EVENT, &event);
    }
}

#[derive(Serialize)]
struct BoardEntry {
    id: &'static str,
    name: &'static str,
    flash_size: u32,
    map: Vec<MapEntry>,
}

/// The boards the app can flash, with the layout of their flash.
#[tauri::command]
fn list_boards() -> Res<Vec<BoardEntry>> {
    board::BOARDS
        .iter()
        .map(|b| {
            Ok(BoardEntry {
                id: b.id,
                name: b.name,
                flash_size: b.flash_size,
                map: flash::flash_map(b).map_err(err)?,
            })
        })
        .collect()
}

/// Serial ports, likely nodes first.
#[tauri::command]
fn list_ports() -> Res<Vec<PortInfo>> {
    ports::list().map_err(err)
}

/// Reads an OTA public key and returns its short ID.
#[tauri::command]
fn check_ota_key(key: String) -> Res<String> {
    TrustedKey::from_hex(&key)
        .map(|k| k.short_id())
        .map_err(err)
}

#[derive(Serialize)]
struct PackageCheck {
    ok: bool,
    key_id: String,
    message: String,
}

#[derive(Serialize)]
struct PackageReport {
    info: PackageInfo,
    check: Option<PackageCheck>,
}

/// What a package holds, checked against `ota_key` when one is given.
#[tauri::command]
async fn inspect_package(
    path: String,
    ota_key: Option<String>,
    board: String,
) -> Res<PackageReport> {
    blocking(move || {
        let board = find_board(&board)?;
        let package = read_package(&path)?;
        let info = package.info();
        let key = ota_key.as_deref().map(str::trim).filter(|k| !k.is_empty());
        let check = match key {
            None => None,
            Some(key) => {
                let key = TrustedKey::from_hex(key).map_err(err)?;
                let key_id = key.short_id();
                Some(match package.verify(&key, board) {
                    Ok(_) => PackageCheck {
                        ok: true,
                        message: format!("Signed by {key_id}, image intact, fits {}.", board.name),
                        key_id,
                    },
                    Err(e) => PackageCheck {
                        ok: false,
                        message: e.to_string(),
                        key_id,
                    },
                })
            }
        };
        Ok(PackageReport { info, check })
    })
    .await
}

#[derive(Serialize)]
struct DeviceReport {
    device: DeviceSummary,
    installed: Installed,
    config: RecordState,
}

/// Connects to the chip on `port`, reads its apps and config record, and resets it into its app.
#[tauri::command]
async fn device_info(state: State<'_, AppState>, port: String, board: String) -> Res<DeviceReport> {
    let board = find_board(&board)?;
    let _busy = state.claim()?;
    state.stop_monitor();
    blocking(move || {
        let mut session = Session::connect(&port, board).map_err(err)?;
        let installed = session.read_apps().map_err(err)?;
        let config = session.read_config().map_err(err)?;
        let device = session.device().clone();
        session.finish(&mut |_| {}).map_err(err)?;
        Ok(DeviceReport {
            device,
            installed,
            config,
        })
    })
    .await
}

#[derive(Serialize)]
struct KeyStatus {
    /// The file has a command key for this node.
    known: bool,
    /// Nodes in the file; 0 when there is no file yet.
    nodes: usize,
}

/// Whether the key file already has a key for a node. Reads the file, writes nothing.
#[tauri::command]
fn key_status(key_file: PathBuf, uid: String) -> Res<KeyStatus> {
    let uid = parse_uid(&uid).ok_or_else(|| format!("{uid:?} is not a UID such as 0x32000001"))?;
    let keys = KeyFile::read_or_new(&key_file).map_err(err)?;
    Ok(KeyStatus {
        known: keys.get(uid).is_some(),
        nodes: keys.len(),
    })
}

/// The folder key files go to unless the user picks another: `tgw` in their documents.
#[tauri::command]
fn default_key_folder(app: AppHandle) -> Res<PathBuf> {
    Ok(app.path().document_dir().map_err(err)?.join("tgw"))
}

/// Asks for a firmware package. `None` when the user cancels.
#[tauri::command]
async fn pick_package(window: WebviewWindow) -> Res<Option<PathBuf>> {
    blocking(move || {
        window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title("Choose a firmware package")
            .add_filter("TGW firmware package", &["tgwpkg"])
            .blocking_pick_file()
            .map(|file| file.into_path().map_err(err))
            .transpose()
    })
    .await
}

/// Asks for the folder the key file lives in. `None` when the user cancels.
#[tauri::command]
async fn pick_key_folder(window: WebviewWindow, current: PathBuf) -> Res<Option<PathBuf>> {
    blocking(move || {
        let mut dialog = window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title("Choose the folder for the key file");
        if let Some(dir) = current.ancestors().find(|dir: &&Path| dir.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        dialog
            .blocking_pick_folder()
            .map(|folder| folder.into_path().map_err(err))
            .transpose()
    })
    .await
}

/// A node to provision: its settings, the key file, and whether to draw a new key.
#[derive(Deserialize)]
struct NodeRequest {
    settings: NodeSettings,
    key_file: PathBuf,
    #[serde(default)]
    renew_key: bool,
}

/// Checks the node's settings and builds its record. Nothing is written yet.
fn prepare(node: NodeRequest) -> Res<Prepared> {
    provision::prepare(&node.settings, &node.key_file, node.renew_key).map_err(err)
}

/// Saves a new command key to the key file, once the node answers and right before the record
/// goes to it.
fn save_key(prepared: Prepared) -> Res<Ready> {
    prepared.save_key().map_err(err)
}

#[derive(Serialize)]
struct JobReport {
    device: DeviceSummary,
    provisioned: Option<ProvisionReport>,
}

/// Checks a package and flashes a full image, provisioning the node too if `node` is given.
#[tauri::command]
async fn flash_firmware(
    app: AppHandle,
    state: State<'_, AppState>,
    port: String,
    board: String,
    package: String,
    ota_key: String,
    node: Option<NodeRequest>,
) -> Res<JobReport> {
    let board = find_board(&board)?;
    let key = TrustedKey::from_hex(&ota_key).map_err(err)?;
    let (verified, prepared) = blocking(move || {
        let verified = read_package(&package)?.verify(&key, board).map_err(err)?;
        Ok((verified, node.map(prepare).transpose()?))
    })
    .await?;
    let _busy = state.claim()?;
    state.stop_monitor();
    blocking(move || {
        let session = Session::connect(&port, board).map_err(err)?;
        let device = session.device().clone();
        let ready = prepared.map(save_key).transpose()?;
        session
            .flash_firmware(
                &verified,
                ready.as_ref().map(Ready::record),
                &mut progress(&app),
            )
            .map_err(err)?;
        Ok(JobReport {
            device,
            provisioned: ready.map(|r| r.report().clone()),
        })
    })
    .await
}

/// Writes a node's config record and saves its command key to the key file.
#[tauri::command]
async fn provision(
    app: AppHandle,
    state: State<'_, AppState>,
    port: String,
    board: String,
    node: NodeRequest,
) -> Res<JobReport> {
    let board = find_board(&board)?;
    let prepared = blocking(move || prepare(node)).await?;
    let _busy = state.claim()?;
    state.stop_monitor();
    blocking(move || {
        let session = Session::connect(&port, board).map_err(err)?;
        let device = session.device().clone();
        let ready = save_key(prepared)?;
        session
            .write_config(ready.record(), &mut progress(&app))
            .map_err(err)?;
        Ok(JobReport {
            device,
            provisioned: Some(ready.report().clone()),
        })
    })
    .await
}

/// Erases a node's config record.
#[tauri::command]
async fn unprovision(
    app: AppHandle,
    state: State<'_, AppState>,
    port: String,
    board: String,
) -> Res<DeviceSummary> {
    let board = find_board(&board)?;
    let _busy = state.claim()?;
    state.stop_monitor();
    blocking(move || {
        let session = Session::connect(&port, board).map_err(err)?;
        let device = session.device().clone();
        session.erase_config(&mut progress(&app)).map_err(err)?;
        Ok(device)
    })
    .await
}

/// Something the monitor saw, with when it arrived and what the spike watch makes of it.
#[derive(Serialize)]
struct Seen {
    /// Arrival on this computer, ms since the Unix epoch. The node has no clock.
    at_ms: u64,
    #[serde(flatten)]
    event: MonitorEvent,
    /// For reports with a vibration peak.
    #[serde(skip_serializing_if = "Option::is_none")]
    verdict: Option<Verdict>,
}

impl Seen {
    fn now(event: MonitorEvent, watch: &Mutex<Watch>) -> Self {
        let at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        let peak = match &event {
            MonitorEvent::Telemetry { report, .. } => report.vib_peak_g,
            _ => None,
        };
        let verdict = peak.map(|peak| {
            watch
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .judge(at_ms, peak)
        });
        Self {
            at_ms,
            event,
            verdict,
        }
    }
}

/// Starts the monitor on `port`, replacing a running one. The spike watch starts over.
#[tauri::command]
async fn monitor_start(
    app: AppHandle,
    state: State<'_, AppState>,
    port: String,
    threshold: Option<f64>,
) -> Res<()> {
    if state.busy.load(Ordering::Acquire) {
        return Err("a job is using the port".into());
    }
    let watch = Watch::new(threshold.unwrap_or(DEFAULT_THRESHOLD)).map_err(err)?;
    let watch = Arc::new(Mutex::new(watch));
    state.stop_monitor();
    let judge = Arc::clone(&watch);
    let monitor = blocking(move || {
        Monitor::start(&port, DEFAULT_BAUD, move |event: MonitorEvent| {
            let _ = app.emit(MONITOR_EVENT, &Seen::now(event, &judge));
        })
        .map_err(err)
    })
    .await?;
    if let Ok(mut slot) = state.watch.lock() {
        *slot = Some(watch);
    }
    if let Ok(mut slot) = state.monitor.lock() {
        *slot = Some(monitor);
    }
    Ok(())
}

/// Changes the spike threshold and judges the reports seen so far again.
#[tauri::command]
fn monitor_threshold(state: State<'_, AppState>, threshold: f64) -> Res<Vec<Verdict>> {
    let slot = state.watch.lock().map_err(err)?;
    let Some(watch) = slot.as_ref() else {
        // Nothing was monitored yet: only check the number.
        Watch::new(threshold).map_err(err)?;
        return Ok(Vec::new());
    };
    watch
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .set_threshold(threshold)
        .map_err(err)
}

/// Stops the monitor.
#[tauri::command]
fn monitor_stop(state: State<'_, AppState>) {
    state.stop_monitor();
}

/// Resets the monitored node into its app.
#[tauri::command]
fn monitor_reset(state: State<'_, AppState>) -> Res<()> {
    let slot = state.monitor.lock().map_err(err)?;
    let monitor = slot.as_ref().ok_or("the monitor is not running")?;
    monitor.reset();
    Ok(())
}

/// What the app remembers between runs. Never a Wi-Fi password or a command key.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct StudioSettings {
    board: Option<String>,
    ota_key: Option<String>,
    key_file: Option<String>,
    gateway: Option<String>,
    wifi_ssid: Option<String>,
    sample_interval_secs: Option<u16>,
    heartbeat_every: Option<u16>,
    threshold: Option<f64>,
}

fn settings_path(app: &AppHandle) -> Res<PathBuf> {
    Ok(app
        .path()
        .app_config_dir()
        .map_err(err)?
        .join("settings.json"))
}

/// The saved settings, or defaults.
#[tauri::command]
fn get_settings(app: AppHandle) -> Res<StudioSettings> {
    match fs::read_to_string(settings_path(&app)?) {
        Ok(json) => serde_json::from_str(&json).map_err(err),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(StudioSettings::default()),
        Err(e) => Err(err(e)),
    }
}

/// Saves the settings. An OTA key must parse.
#[tauri::command]
fn save_settings(app: AppHandle, settings: StudioSettings) -> Res<()> {
    if let Some(key) = settings.ota_key.as_deref().filter(|k| !k.trim().is_empty()) {
        TrustedKey::from_hex(key).map_err(err)?;
    }
    let path = settings_path(&app)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(err)?;
    }
    let json = serde_json::to_string_pretty(&settings).map_err(err)?;
    fs::write(path, json).map_err(err)
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .on_window_event(|window, event| {
            // Closing now would leave the board half flashed.
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.state::<AppState>().busy.load(Ordering::Acquire)
            {
                api.prevent_close();
                let _ = window.emit(CLOSE_BLOCKED_EVENT, ());
            }
        })
        .invoke_handler(tauri::generate_handler![
            list_boards,
            list_ports,
            check_ota_key,
            inspect_package,
            device_info,
            key_status,
            default_key_folder,
            pick_package,
            pick_key_folder,
            flash_firmware,
            provision,
            unprovision,
            monitor_start,
            monitor_threshold,
            monitor_stop,
            monitor_reset,
            get_settings,
            save_settings,
        ])
        .run(tauri::generate_context!())
        .expect("TGW Studio failed to start");
}
