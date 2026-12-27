use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const DEFAULT_SAMPLE_EDGE: u16 = 128;
pub const MAX_CUBE_EDGE: u16 = 256;
pub const FEEDBACK_PASSES: usize = 2;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContentMount {
    pub ids: Vec<String>,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureEnvironment {
    pub engine_root: PathBuf,
    pub steam_root: PathBuf,
    pub mounts: Vec<ContentMount>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureSample {
    pub origin: [i32; 3],
    pub dimension: u16,
    pub texture: String,
    pub bootstrap_sha256: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureChannel {
    #[default]
    Ldr,
    Hdr,
}

impl CaptureChannel {
    pub const ALL: [Self; 2] = [Self::Ldr, Self::Hdr];

    pub const fn hdr_level(self) -> u8 {
        match self {
            Self::Ldr => 0,
            Self::Hdr => 2,
        }
    }

    pub const fn texture_suffix(self) -> &'static str {
        match self {
            Self::Ldr => ".vtf",
            Self::Hdr => ".hdr.vtf",
        }
    }
}

pub struct CaptureRequest {
    pub channel: CaptureChannel,
    pub feedback_namespace: Option<String>,
    pub environment: CaptureEnvironment,
    pub bsp: Vec<u8>,
    pub map_name: String,
    pub samples: Vec<CaptureSample>,
}

pub struct ViewRequest {
    pub environment: CaptureEnvironment,
    pub bsp: Vec<u8>,
    pub map_name: String,
    pub channel: CaptureChannel,
    pub position: [f32; 3],
    pub pitch: f32,
    pub yaw: f32,
    pub vertical_fov: f32,
}

pub struct ViewFrame {
    pub png: Vec<u8>,
    pub elapsed_ms: u64,
}

pub struct CaptureReceipt {
    pub channel: CaptureChannel,
    pub feedback_namespace: Option<String>,
    pub bsp: Vec<u8>,
    pub staged_bsp: Vec<u8>,
    pub artifacts: PathBuf,
    pub elapsed_ms: u64,
    pub verified_controls: bool,
    pub preservation_passed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupDisposition {
    Confirmed,
    Unconfirmed,
}

#[derive(Debug)]
pub struct CaptureFailure {
    pub error: io::Error,
    pub cleanup: CleanupDisposition,
}

impl std::fmt::Display for CaptureFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.error, formatter)
    }
}

impl std::error::Error for CaptureFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

pub trait CaptureObserver {
    fn checkpoint(&mut self) -> io::Result<()>;
    fn sample_progress(&mut self, current: usize, total: usize);
}

mod adapter;
#[cfg(target_os = "linux")]
mod guard;
#[cfg(target_os = "linux")]
mod isolation;
#[cfg(target_os = "linux")]
mod process;
#[cfg(not(target_os = "linux"))]
mod unsupported;
mod util;
#[cfg(target_os = "linux")]
mod vdf;
#[cfg(target_os = "linux")]
mod view;
#[cfg(target_os = "linux")]
mod worker;

pub use adapter::{capture_staging_bsp, capture_staging_bsp_for_channel, preflight_vmf};
#[cfg(target_os = "linux")]
pub use guard::{resolve_environment, validate_environment};
#[cfg(target_os = "linux")]
pub use process::{capture, capture_with_cleanup, render_view};
#[cfg(not(target_os = "linux"))]
pub use unsupported::{
    capture, capture_with_cleanup, render_view, resolve_environment, validate_environment,
    worker_entry,
};

#[cfg(target_os = "linux")]
pub fn worker_entry(arguments: Vec<std::ffi::OsString>) -> io::Result<()> {
    match arguments.as_slice() {
        [mode, root, steam] if mode == "--steam-identity" => {
            let identity =
                guard::identity_worker(std::path::Path::new(root), std::path::Path::new(steam))?;
            println!(
                "HAMMERR_STEAM_IDENTITY {}",
                serde_json::to_string(&identity).map_err(io::Error::other)?
            );
            Ok(())
        }
        [mode, directory] if mode == "--capture-supervisor" => {
            process::supervise(std::path::Path::new(directory))
        }
        [mode, directory] if mode == "--capture-worker" => {
            worker::run(std::path::Path::new(directory))
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Native runtime expects an owned capture worker or read-only Steam identity",
        )),
    }
}

pub fn fingerprint(path: &std::path::Path) -> io::Result<String> {
    util::hash_file(path, util::MAX_BSP)
}
