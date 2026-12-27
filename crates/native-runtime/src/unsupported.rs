use std::ffi::OsString;
use std::io;

use crate::{
    CaptureEnvironment, CaptureFailure, CaptureObserver, CaptureReceipt, CaptureRequest,
    CleanupDisposition, ViewFrame, ViewRequest,
};

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "Native CS:S views and reflection capture require the Linux Steam client, Cage, grim and Bubblewrap",
    )
}

pub fn resolve_environment(_environment: &CaptureEnvironment) -> io::Result<CaptureEnvironment> {
    Err(unsupported())
}

pub fn validate_environment(_environment: &CaptureEnvironment) -> io::Result<()> {
    Err(unsupported())
}

pub fn capture(
    request: CaptureRequest,
    observer: &mut dyn CaptureObserver,
) -> io::Result<CaptureReceipt> {
    capture_with_cleanup(request, observer).map_err(|failure| failure.error)
}

pub fn capture_with_cleanup(
    _request: CaptureRequest,
    observer: &mut dyn CaptureObserver,
) -> Result<CaptureReceipt, CaptureFailure> {
    let error = observer.checkpoint().err().unwrap_or_else(unsupported);
    Err(CaptureFailure {
        error,
        cleanup: CleanupDisposition::Confirmed,
    })
}

pub fn worker_entry(_arguments: Vec<OsString>) -> io::Result<()> {
    Err(unsupported())
}

pub fn render_view(
    _request: ViewRequest,
    observer: &mut dyn CaptureObserver,
) -> Result<ViewFrame, CaptureFailure> {
    Err(CaptureFailure {
        error: observer.checkpoint().err().unwrap_or_else(unsupported),
        cleanup: CleanupDisposition::Confirmed,
    })
}
