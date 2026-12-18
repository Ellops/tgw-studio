//! Everything `tgw-studio` does to a node, without any UI: the desktop app and the command line
//! tool are thin layers over this crate.

pub mod apps;
pub mod board;
pub mod config;
pub mod flash;
pub mod hex;
pub mod keys;
pub mod monitor;
pub mod package;
pub mod ports;
pub mod provision;
pub mod watch;
