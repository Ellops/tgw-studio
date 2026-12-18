//! `tgw-studio` on the command line: everything the desktop app does, for scripts, factory
//! batches and bench work.

use std::io::{self, Write as _};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;

use clap::{Args, Parser, Subcommand};
use tgw_studio_core::board::{self, Board};
use tgw_studio_core::config::{
    DEFAULT_GATEWAY_PORT, DEFAULT_HEARTBEAT_EVERY, DEFAULT_SAMPLE_INTERVAL_SECS, NodeSettings,
    RecordState,
};
use tgw_studio_core::flash::{FlashEvent, Part, Session};
use tgw_studio_core::keys::parse_uid;
use tgw_studio_core::monitor::{DEFAULT_BAUD, Monitor, MonitorEvent, Telemetry};
use tgw_studio_core::package::{Package, PackageInfo, TrustedKey, VerifiedPackage};
use tgw_studio_core::ports;
use tgw_studio_core::provision::{self, Prepared, Ready};
use zeroize::Zeroizing;

#[derive(Parser)]
#[command(
    version,
    about = "Flash, provision and monitor TGW telemetry nodes over USB"
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List serial ports, likely nodes first.
    Ports,
    /// Show the chip on a port, the apps on its flash and its config record.
    Info(PortArgs),
    /// Show what a firmware package holds, and check it if an OTA key is given.
    Inspect {
        /// The .tgwpkg file.
        package: PathBuf,
        /// OTA public key the package must be signed with.
        #[arg(long, env = "TGW_OTA_PUBKEY")]
        ota_key: Option<String>,
        #[arg(long, default_value = "esp32c3-4mb")]
        /// Board to check the package for.
        board: String,
    },
    /// Check a firmware package and flash it, with a full image. Add node settings to provision
    /// the node in the same pass.
    Flash {
        /// The .tgwpkg file.
        package: PathBuf,
        /// OTA public key the package must be signed with.
        #[arg(long, env = "TGW_OTA_PUBKEY")]
        ota_key: String,
        #[command(flatten)]
        port: PortArgs,
        #[command(flatten)]
        node: NodeArgs,
        /// Open the monitor afterwards.
        #[arg(long)]
        monitor: bool,
    },
    /// Write a node's config record: UID, Wi-Fi, gateway and a command key.
    Provision {
        #[command(flatten)]
        port: PortArgs,
        #[command(flatten)]
        node: NodeArgs,
        /// Open the monitor afterwards.
        #[arg(long)]
        monitor: bool,
    },
    /// Erase a node's config record; it falls back to its build-time settings.
    Unprovision(PortArgs),
    /// Show a node's log and reports. Stop with Ctrl+C.
    Monitor {
        #[command(flatten)]
        port: PortArgs,
        /// Reset the node first, to see its boot log.
        #[arg(long)]
        reset: bool,
        /// Print report lines as the node sends them.
        #[arg(long)]
        raw: bool,
    },
}

#[derive(Args)]
struct PortArgs {
    /// Serial port, such as COM4 or /dev/ttyACM0. Defaults to the only likely node.
    #[arg(long, short)]
    port: Option<String>,
    /// Board profile.
    #[arg(long, default_value = "esp32c3-4mb")]
    board: String,
}

#[derive(Args)]
struct NodeArgs {
    /// Node UID, such as 0x32000001.
    #[arg(long, value_parser = uid_arg)]
    uid: Option<u32>,
    /// Wi-Fi network. The password comes from `TGW_WIFI_PASSWORD` or a prompt.
    #[arg(long)]
    ssid: Option<String>,
    /// The network has no password.
    #[arg(long)]
    open_network: bool,
    /// Gateway address, `IP` or `IP:port` (port 9000 by default).
    #[arg(long, value_parser = gateway_arg)]
    gateway: Option<SocketAddrV4>,
    /// Seconds between samples.
    #[arg(long, default_value_t = DEFAULT_SAMPLE_INTERVAL_SECS)]
    interval: u16,
    /// Send a heartbeat in place of every Nth sample (0: never).
    #[arg(long, default_value_t = DEFAULT_HEARTBEAT_EVERY)]
    heartbeat: u16,
    /// Key file to add the node's command key to, for the gateway's `keys:import`.
    #[arg(long)]
    keys: Option<PathBuf>,
    /// Draw a new command key even if the key file has one for this UID.
    #[arg(long)]
    new_key: bool,
}

impl NodeArgs {
    fn given(&self) -> bool {
        self.uid.is_some() || self.ssid.is_some() || self.gateway.is_some()
    }
}

fn uid_arg(text: &str) -> Result<u32, String> {
    parse_uid(text).ok_or_else(|| format!("{text:?} is not a UID such as 0x32000001"))
}

fn gateway_arg(text: &str) -> Result<SocketAddrV4, String> {
    text.parse::<SocketAddrV4>()
        .or_else(|_| {
            text.parse::<Ipv4Addr>()
                .map(|ip| SocketAddrV4::new(ip, DEFAULT_GATEWAY_PORT))
        })
        .map_err(|_| format!("{text:?} is not an IPv4 address or IPv4:port"))
}

type Res<T> = Result<T, String>;

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Res<()> {
    match cli.command {
        Cmd::Ports => list_ports(),
        Cmd::Info(args) => info(&args),
        Cmd::Inspect {
            package,
            ota_key,
            board,
        } => inspect(&package, ota_key.as_deref(), &board),
        Cmd::Flash {
            package,
            ota_key,
            port,
            node,
            monitor,
        } => {
            let board = find_board(&port.board)?;
            let verified = load(&package, &ota_key, board)?;
            let node = if node.given() {
                Some(prepare(&node)?)
            } else {
                None
            };
            let port_name = pick_port(port.port)?;
            let session = connect(&port_name, board)?;
            let node = node.map(save_key).transpose()?;
            session
                .flash_firmware(&verified, node.as_ref().map(Ready::record), &mut show)
                .map_err(|e| e.to_string())?;
            finish_job(node.as_ref(), &port_name, monitor)
        }
        Cmd::Provision {
            port,
            node,
            monitor,
        } => {
            let board = find_board(&port.board)?;
            let node = prepare(&node)?;
            let port_name = pick_port(port.port)?;
            let session = connect(&port_name, board)?;
            let node = save_key(node)?;
            session
                .write_config(node.record(), &mut show)
                .map_err(|e| e.to_string())?;
            finish_job(Some(&node), &port_name, monitor)
        }
        Cmd::Unprovision(args) => {
            let board = find_board(&args.board)?;
            let port_name = pick_port(args.port)?;
            connect(&port_name, board)?
                .erase_config(&mut show)
                .map_err(|e| e.to_string())?;
            println!("Config erased. The node now runs on its build-time settings.");
            Ok(())
        }
        Cmd::Monitor { port, reset, raw } => monitor(&pick_port(port.port)?, reset, raw),
    }
}

fn find_board(id: &str) -> Res<&'static Board> {
    board::find(id).ok_or_else(|| {
        let known: Vec<_> = board::BOARDS.iter().map(|b| b.id).collect();
        format!("unknown board {id:?}; known boards: {}", known.join(", "))
    })
}

fn list_ports() -> Res<()> {
    let ports = ports::list().map_err(|e| e.to_string())?;
    if ports.is_empty() {
        println!("No serial ports.");
    }
    for p in ports {
        let ids = match (p.vid, p.pid) {
            (Some(vid), Some(pid)) => format!("{vid:04X}:{pid:04X}"),
            _ => "-".into(),
        };
        let mark = if p.likely_node { "*" } else { " " };
        let product = p.product.unwrap_or_default();
        let kind = format!("{:?}", p.kind);
        println!("{mark} {:<14} {ids:<10} {kind:<14} {product}", p.name);
    }
    Ok(())
}

/// The port to use: the one given, or the only likely node.
fn pick_port(given: Option<String>) -> Res<String> {
    if let Some(port) = given {
        return Ok(port);
    }
    let nodes: Vec<_> = ports::list()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|p| p.likely_node)
        .collect();
    match nodes.as_slice() {
        [one] => Ok(one.name.clone()),
        [] => Err("no likely node found; plug one in or give --port".into()),
        many => Err(format!(
            "several likely nodes ({}); pick one with --port",
            many.iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn connect(port: &str, board: &'static Board) -> Res<Session> {
    println!("Connecting to {port}...");
    let session = Session::connect(port, board).map_err(|e| e.to_string())?;
    let d = session.device();
    println!(
        "  {} rev {}, {} MB flash, MAC {}{}",
        d.chip,
        d.revision.as_deref().unwrap_or("?"),
        d.flash_size / (1024 * 1024),
        d.mac.as_deref().unwrap_or("?"),
        if d.usb_serial_jtag {
            ", USB-Serial-JTAG"
        } else {
            ""
        }
    );
    Ok(session)
}

fn info(args: &PortArgs) -> Res<()> {
    let board = find_board(&args.board)?;
    let port = pick_port(args.port.clone())?;
    let mut session = connect(&port, board)?;
    let installed = session.read_apps().map_err(|e| e.to_string())?;
    for slot in &installed.slots {
        let what = match (&slot.app, slot.used) {
            (Some(app), Some(used)) => format!(
                "{} {} (built {} {}), {used} bytes",
                app.project, app.version, app.date, app.time
            ),
            (None, Some(used)) => format!("an app without a descriptor, {used} bytes"),
            _ => "empty".to_owned(),
        };
        let mark = if slot.starts { " <- starts" } else { "" };
        println!("{}: {what}{mark}", slot.name);
    }
    let state = session.read_config().map_err(|e| e.to_string())?;
    match &state {
        RecordState::Blank => println!("Config: none (build-time settings)"),
        RecordState::Provisioned(s) => println!(
            "Config: UID {}, Wi-Fi {:?}{}, gateway {}, every {} s, {}",
            s.device_uid,
            s.wifi_ssid,
            if s.wifi_password_set { "" } else { " (open)" },
            s.gateway,
            s.sample_interval_secs,
            match s.heartbeat_every {
                0 => "no heartbeat".to_owned(),
                n => format!("heartbeat every {n} samples"),
            }
        ),
        RecordState::Damaged { reason } => {
            println!("Config: damaged ({reason}); the node uses build-time settings");
        }
    }
    session.finish(&mut |_| {}).map_err(|e| e.to_string())
}

fn print_package(info: &PackageInfo) {
    if let Some(app) = &info.app {
        println!(
            "  app      {} {} (built {} {})",
            app.project, app.version, app.date, app.time
        );
    }
    println!("  version  {} (anti-rollback code)", info.version_code);
    println!("  hw rev   {}", info.hw_rev);
    println!("  image    {} bytes", info.image_size);
    println!("  sha256   {}", info.sha256);
}

fn read_package(path: &Path) -> Res<Package> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Package::parse(bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn inspect(path: &Path, key: Option<&str>, board: &str) -> Res<()> {
    let board = find_board(board)?;
    let package = read_package(path)?;
    println!("{}", path.display());
    print_package(&package.info());
    let Some(key) = key else {
        println!("Not checked: give --ota-key or set TGW_OTA_PUBKEY.");
        return Ok(());
    };
    let key = TrustedKey::from_hex(key).map_err(|e| e.to_string())?;
    package.verify(&key, board).map_err(|e| e.to_string())?;
    println!(
        "OK: signed by {}, image intact, fits {}.",
        key.short_id(),
        board.name
    );
    Ok(())
}

fn load(path: &Path, key: &str, board: &'static Board) -> Res<VerifiedPackage> {
    let key = TrustedKey::from_hex(key).map_err(|e| e.to_string())?;
    let package = read_package(path)?;
    let verified = package.verify(&key, board).map_err(|e| e.to_string())?;
    println!(
        "Package {} checked (key {}):",
        path.display(),
        key.short_id()
    );
    print_package(verified.info());
    Ok(verified)
}

/// Checks the node's settings and builds its record. Nothing is written yet.
fn prepare(args: &NodeArgs) -> Res<Prepared> {
    let uid = args.uid.ok_or("--uid is needed to provision a node")?;
    let ssid = args
        .ssid
        .clone()
        .ok_or("--ssid is needed to provision a node")?;
    let gateway = args
        .gateway
        .ok_or("--gateway is needed to provision a node")?;
    let keys_path = args
        .keys
        .clone()
        .ok_or("--keys is needed: the gateway must get the node's command key")?;
    let password = if args.open_network {
        Zeroizing::new(String::new())
    } else if let Ok(p) = std::env::var("TGW_WIFI_PASSWORD") {
        Zeroizing::new(p)
    } else {
        Zeroizing::new(
            rpassword::prompt_password(format!("Wi-Fi password for {ssid:?}: "))
                .map_err(|e| e.to_string())?,
        )
    };
    let settings = NodeSettings {
        device_uid: uid,
        wifi_ssid: ssid,
        wifi_password: password,
        gateway,
        sample_interval_secs: args.interval,
        heartbeat_every: args.heartbeat,
    };
    provision::prepare(&settings, &keys_path, args.new_key).map_err(|e| e.to_string())
}

/// Saves a new command key to the key file. Called once the node answers, right before the
/// record goes to it.
fn save_key(node: Prepared) -> Res<Ready> {
    node.save_key().map_err(|e| e.to_string())
}

/// Reports what was provisioned, and opens the monitor if asked.
fn finish_job(node: Option<&Ready>, port: &str, monitor_after: bool) -> Res<()> {
    println!("Done.");
    if let Some(node) = node {
        let r = node.report();
        println!(
            "Provisioned {}: Wi-Fi {:?}, gateway {}.",
            r.config.device_uid, r.config.wifi_ssid, r.config.gateway
        );
        let what = if r.new_key {
            "New command key"
        } else {
            "Command key (kept)"
        };
        println!(
            "{what} for {} is in {} ({} node(s)). Import it with\n  cargo loco task keys:import file:{}\nthen delete the file.",
            r.config.device_uid,
            r.key_file.display(),
            r.nodes_in_key_file,
            r.key_file.display()
        );
    }
    if monitor_after {
        monitor(port, false, false)?;
    }
    Ok(())
}

/// Prints flash progress on one line per part.
#[expect(
    clippy::needless_pass_by_value,
    reason = "progress callbacks take events by value"
)]
fn show(event: FlashEvent) {
    let name = |part: Part| match part {
        Part::Bootloader => "bootloader",
        Part::PartitionTable => "partition table",
        Part::App => "app",
        Part::Config => "config record",
        Part::OtaData => "otadata",
    };
    match event {
        FlashEvent::Planned { total } => println!("  {total} bytes to write"),
        FlashEvent::Writing { part, done, total } => {
            let pct = (done * 100).checked_div(total).unwrap_or(100);
            print!("\r  writing {:<16} {pct:>3}%", name(part));
        }
        FlashEvent::Verifying { part } => print!("\r  checking {:<15}     ", name(part)),
        FlashEvent::Written {
            part,
            offset,
            size,
            skipped,
        } => println!(
            "\r  {:<16} {size:>8} bytes at {offset:#08x} {}",
            name(part),
            if skipped { "(already there)" } else { "ok" }
        ),
        FlashEvent::Erasing { part } => println!("  erasing {}", name(part)),
        FlashEvent::Resetting => println!("  resetting into the app"),
    }
    let _ = io::stdout().flush();
}

fn monitor(port: &str, reset: bool, raw: bool) -> Res<()> {
    let (tx, rx) = mpsc::channel();
    let monitor = Monitor::start(port, DEFAULT_BAUD, move |event| {
        let _ = tx.send(event);
    })
    .map_err(|e| e.to_string())?;
    println!("Monitoring {port}. Ctrl+C to stop.");
    if reset {
        monitor.reset();
    }
    let mut out = io::stdout().lock();
    for event in rx {
        let line = match event {
            MonitorEvent::Log { text } => text,
            MonitorEvent::Telemetry { line, .. } if raw => line,
            MonitorEvent::Telemetry { report, .. } => report_line(&report),
            MonitorEvent::BadReport { text, error } => format!("{text}   <- bad report: {error}"),
            MonitorEvent::Reconnected => "[port reopened]".into(),
            MonitorEvent::Closed { error } => {
                return error.map_or(Ok(()), |e| Err(format!("monitor stopped: {e}")));
            }
        };
        // The reader of a pipe went away (`... | head`): that ends the monitor, it is no error.
        if writeln!(out, "{line}").is_err() {
            break;
        }
    }
    drop(monitor);
    Ok(())
}

fn report_line(t: &Telemetry) -> String {
    let num = |v: Option<f64>, digits: usize, unit: &str| {
        v.map_or_else(|| "-".to_owned(), |v| format!("{v:.digits$} {unit}"))
    };
    format!(
        "[{} #{} {:>7.1} s] vib peak {} rms {} | {} | {}",
        t.uid,
        t.n,
        std::time::Duration::from_millis(t.up_ms).as_secs_f64(),
        num(t.vib_peak_g, 3, "g"),
        num(t.vib_rms_g, 3, "g"),
        num(t.temp_c, 2, "°C"),
        num(t.press_hpa, 1, "hPa"),
    )
}
