use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io;
use std::net::UdpSocket;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::json;

use crate::DEFAULT_SAMPLE_EDGE;
use crate::guard::{self, Baseline};
use crate::process::{ReflectionProfile, WorkerProfile, WorkerRequest, WorkerResult};
use crate::util::{self, invalid};

const PREMAP: &str = "HAMMERR_PRIVATE_PREMAP_READY";
const READY: &str = "HAMMERR_CUBEMAP_READY";
const BEGIN: &str = "HAMMERR_CUBEMAP_CAPTURE_BEGIN";
const RETURNED: &str = "HAMMERR_CUBEMAP_CAPTURE_RETURNED";
const DISCONNECTED: &str = "HAMMERR_CUBEMAP_DISCONNECTED";
const PRIVATE_PROFILE: &str = "hammerr_private_launch.cfg";
const SAMPLE_CVAR: &str = "mat_envmaptgasize";
// CS:S snaps to unity at zero. A negative rate clamps the blend to zero
// so each draw uses the exposure buildcubemaps divides by on readback.
const HDR_CAPTURE_RATE: (&str, i32) = ("mat_hdr_manual_tonemap_rate", -1);

fn capture_controls(channel: crate::CaptureChannel) -> [(&'static str, u16); 4] {
    [
        ("sv_lan", 1),
        ("mat_hdr_level", u16::from(channel.hdr_level())),
        ("mat_fullbright", 0),
        (SAMPLE_CVAR, DEFAULT_SAMPLE_EDGE),
    ]
}

fn control_help(channel: crate::CaptureChannel, separator: &str) -> String {
    capture_controls(channel)
        .map(|(name, _)| format!("help {name}"))
        .join(separator)
}

fn observer_script(request: &WorkerRequest) -> String {
    let help = control_help(request.channel(), "; ");
    let (camera, settle) = match &request.profile {
        WorkerProfile::Reflection(_) => (String::new(), ""),
        WorkerProfile::View(view) => (
            view.camera_commands(),
            r#"SendToConsole("getpos; fov"); ready_at = Time() + 0.5;"#,
        ),
    };
    format!(
        r#"
stage <- 0;
ready_at <- 0.0;
function HammeRRCaptureThink() {{
    local player = Entities.FindByClassname(null, "player");
    if (player == null) return 0.5;
    if (stage == 0) {{
        SendToConsole("toggle sv_cheats 1; toggle sv_lan 1; toggle joystick 0; toggle bot_quota 0; bot_kick; jointeam 2; joinclass 1; hidepanel info; hidepanel team; hidepanel class_ter; hidepanel class_ct; toggle r_drawvgui 0; gameui_hide; toggle cl_drawhud 0; toggle r_drawviewmodel 0; toggle mat_fullbright 0; toggle {SAMPLE_CVAR} {DEFAULT_SAMPLE_EDGE}");
        ready_at = Time() + 6.0;
        stage = 1;
    }}
    if (stage == 1 && Time() > ready_at && player.GetTeam() == 2 && player.GetHealth() > 0) {{
        SendToConsole("noclip; {camera}{help}");
        ready_at = Time() + 3.0;
        stage = 2;
    }}
    if (stage == 2 && Time() > ready_at) {{
        {settle}
        stage = 3;
    }}
    if (stage == 3 && Time() > ready_at) {{
        printl("{READY}");
        stage = 4;
    }}
    if (stage == 4) SendToConsole("exec hammerr_capture_once.cfg");
    return 0.5;
}}
"#
    )
}

pub(crate) fn game_directory(directory: &Path, request: &WorkerRequest) -> io::Result<PathBuf> {
    let game = directory.join("cstrike");
    if game.exists() {
        return Err(invalid("Private native game directory already exists"));
    }
    let root = request.environment.engine_root.canonicalize()?;
    if directory.starts_with(&root) || root.starts_with(directory) {
        return Err(invalid(
            "Private native output overlaps configured installation",
        ));
    }
    for subdirectory in [
        "maps",
        "cfg",
        "scripts/vscripts",
        "download",
        "materials",
        "materialsrc",
    ] {
        fs::create_dir_all(game.join(subdirectory))?;
    }
    let engine_bin = root.join("bin");
    std::os::unix::fs::symlink(engine_bin, directory.join("bin"))?;
    let mut mounts = vec![
        format!("\"game\" \"{}\"", game.display()),
        "\"mod+mod_write+default_write_path\" \"|gameinfo_path|.\"".into(),
        format!("\"game+game_write\" \"{}\"", game.display()),
        format!("\"game+download\" \"{}\"", game.join("download").display()),
        format!("\"gamebin\" \"{}\"", root.join("cstrike/bin").display()),
    ];
    for mount in &request.environment.mounts {
        let path = guard::content_mount_path(mount)?;
        let ids = ["game", "mod", "platform"]
            .into_iter()
            .filter(|id| mount.ids.iter().any(|mounted| mounted.as_str() == *id))
            .collect::<Vec<_>>();
        if !ids.is_empty() {
            mounts.push(format!("\"{}\" \"{}\"", ids.join("+"), path.display()));
        }
    }
    let info = format!(
        "\"GameInfo\" {{ game \"HammeRR private capture\" title \"Counter-Strike Source\" type multiplayer_only nomodels 1 nohimodel 1 bots 1 nodegraph 0 FileSystem {{ SteamAppId 240 SearchPaths {{\n{}\n}} }} }}\n",
        mounts.join("\n")
    );
    util::atomic_write(&game.join("gameinfo.txt"), info.as_bytes())?;
    for name in ["config.cfg", "autoexec.cfg"] {
        util::atomic_write(&game.join("cfg").join(name), b"")?;
    }
    let help = control_help(request.channel(), "\n");
    let postmap = format!(
        "toggle sv_lan 1\ntoggle mat_fullbright 0\ntoggle {SAMPLE_CVAR} {DEFAULT_SAMPLE_EDGE}\n{help}\n"
    );
    for name in [
        "server.cfg",
        "listenserver.cfg",
        "hammerr_capture_postmap.cfg",
    ] {
        util::atomic_write(&game.join("cfg").join(name), postmap.as_bytes())?;
    }
    util::atomic_write(&game.join("motd.txt"), b"HammeRR private capture\n")?;
    util::atomic_write(
        &game.join("scripts/vscripts/mapspawn.nut"),
        b"printl(\"HAMMERR_MAPSPAWN\");\n",
    )?;
    let observer = observer_script(request);
    guard::reject_writes(&observer, false)?;
    util::atomic_write(
        &game.join("scripts/vscripts/hammerr_capture.nut"),
        observer.as_bytes(),
    )?;
    util::atomic_write(
        &game.join("cfg/hammerr_capture_once.cfg"),
        b"echo HAMMERR_CUBEMAP_WAITING\n",
    )?;
    let launch_profile = format!(
        "toggle con_logfile hammerr-capture.log\ntoggle sv_cheats 1\ntoggle sv_lan 1\ntoggle mat_hdr_level {}\ntoggle mat_fullbright 0\ntoggle {SAMPLE_CVAR} {DEFAULT_SAMPLE_EDGE}\ntoggle fps_max 60\ntoggle servercfgfile hammerr_capture_postmap.cfg\n{help}\necho {PREMAP}\nmap {}\n",
        request.channel().hdr_level(),
        request.map_name()
    );
    guard::reject_writes(&launch_profile, false)?;
    util::atomic_write(
        &game.join("cfg").join(PRIVATE_PROFILE),
        launch_profile.as_bytes(),
    )?;
    util::atomic_write(&game.join("cfg/valve.rc"), b"stuffcmds\n")?;
    fs::copy(
        directory.join("staged.bsp"),
        game.join("maps")
            .join(format!("{}.bsp", request.map_name())),
    )?;
    Ok(game)
}

fn verify_control(text: &str, name: &str, expected: i32) -> io::Result<()> {
    let pattern = Regex::new(&format!(r#""{name}" = "([^"]+)""#)).map_err(io::Error::other)?;
    let actual = pattern
        .captures_iter(text)
        .last()
        .and_then(|capture| capture.get(1))
        .and_then(|value| value.as_str().parse::<f64>().ok());
    if actual != Some(f64::from(expected)) {
        return Err(invalid(format!(
            "Native capture did not prove {name}={expected}"
        )));
    }
    Ok(())
}

fn verify_controls(text: &str, channel: crate::CaptureChannel) -> io::Result<()> {
    for (name, expected) in capture_controls(channel) {
        verify_control(text, name, expected.into())?;
    }
    Ok(())
}

impl ReflectionProfile {
    fn passes(&self) -> usize {
        if self.feedback_namespace.is_some() {
            crate::FEEDBACK_PASSES
        } else {
            1
        }
    }
}

fn finish_commands(request: &WorkerRequest) -> String {
    let mut help = control_help(request.channel(), "\n");
    if matches!(request.profile, WorkerProfile::Reflection(_))
        && request.channel() == crate::CaptureChannel::Hdr
    {
        help.push_str(&format!("\nhelp {}", HDR_CAPTURE_RATE.0));
    }
    format!("echo {RETURNED}\n{help}\ndisconnect\necho {DISCONNECTED}\nquit\n")
}

fn capture_commands(request: &WorkerRequest) -> String {
    let WorkerProfile::Reflection(profile) = &request.profile else {
        // The server sends the FOV back to the client after this command buffer runs.
        return format!("echo {BEGIN}\ngetpos\nfov\n");
    };
    let mut cfg = String::new();
    if profile.channel == crate::CaptureChannel::Hdr {
        let (name, rate) = HDR_CAPTURE_RATE;
        cfg = format!("toggle {name} {rate}\nhelp {name}\n");
    }
    format!(
        "{cfg}echo {BEGIN}\nbuildcubemaps {}\n{}",
        profile.passes(),
        finish_commands(request)
    )
}

fn verify_markers(text: &str, request: &WorkerRequest) -> io::Result<()> {
    let mut previous = None;
    for marker in [
        PREMAP,
        "HAMMERR_MAPSPAWN",
        READY,
        BEGIN,
        RETURNED,
        DISCONNECTED,
    ] {
        let offset = text
            .find(marker)
            .ok_or_else(|| invalid(format!("Missing native capture marker {marker}")))?;
        if let Some(start) = previous {
            if offset <= start {
                return Err(invalid("Native capture handshake is out of order"));
            }
            if marker == RETURNED
                && let WorkerProfile::View(view) = &request.profile
            {
                view.check_camera(&text[start..offset])?;
            }
            if matches!(request.profile, WorkerProfile::Reflection(_))
                && request.channel() == crate::CaptureChannel::Hdr
                && matches!(marker, BEGIN | DISCONNECTED)
            {
                let (name, rate) = HDR_CAPTURE_RATE;
                verify_control(&text[start..offset], name, rate)?;
            }
        }
        previous = Some(offset);
    }
    if text.matches(PREMAP).count() != 1 || text.matches(BEGIN).count() != 1 {
        return Err(invalid("Native launch profile or capture repeated"));
    }
    if text.contains("Host_WriteConfiguration: Wrote") {
        return Err(invalid("Native capture wrote archived configuration"));
    }
    verify_controls(text, request.channel())
}

pub(crate) fn private_launch_options(command: &mut Command) {
    command.args([
        "-default",
        "-condebug",
        "+exec",
        PRIVATE_PROFILE,
        "-insecure",
    ]);
}

pub(crate) fn verify_native_diagnostics(text: &str) -> io::Result<()> {
    for message in [
        "Host_Error:",
        "ValidateLump:",
        "vtex failed to compile cubemap",
        "Can't load vtex_dll",
        "Can't load bsppack",
        "Cube map buffer size",
        "Can't resample",
        "Host_WriteConfiguration: Wrote",
        "trying a fall back to a non-HDR version.",
        "Couldn't get HDR '",
        "Trying non HDR '",
        "Failed, using default cubemap '",
    ] {
        if text.contains(message) {
            return Err(invalid(format!(
                "Native client reported a capture/configuration failure: {message}"
            )));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CaptureViewport {
    width: u32,
    height: u32,
}

const DEFAULT_VIEWPORT: CaptureViewport = CaptureViewport {
    width: 1280,
    height: 720,
};
const LARGE_VIEWPORT: CaptureViewport = CaptureViewport {
    height: 1024,
    ..DEFAULT_VIEWPORT
};
const VIEWPORT_TOOL_BYTES: usize = 64 * 1024;

impl CaptureViewport {
    fn for_largest(largest: u16) -> io::Result<Self> {
        if !largest.is_power_of_two() || largest > crate::MAX_CUBE_EDGE {
            return Err(invalid(
                "Unsupported private reflection viewport sample size",
            ));
        }
        Ok(if largest > DEFAULT_SAMPLE_EDGE {
            LARGE_VIEWPORT
        } else {
            DEFAULT_VIEWPORT
        })
    }

    fn verify_png(self, image: &[u8], largest: u16) -> io::Result<()> {
        if image.len() < 24 || image[..8] != *b"\x89PNG\r\n\x1a\n" || image[12..16] != *b"IHDR" {
            return Err(invalid("Private viewport observation is not a PNG"));
        }
        let width = u32::from_be_bytes(image[16..20].try_into().map_err(io::Error::other)?);
        let height = u32::from_be_bytes(image[20..24].try_into().map_err(io::Error::other)?);
        if width != self.width
            || height != self.height
            || width.min(height) < u32::from(largest) * 4
        {
            return Err(invalid(format!(
                "Actual private viewport {width}×{height} does not match the verified {}×{} capture setup and native sample-size gate",
                self.width, self.height
            )));
        }
        Ok(())
    }
}

fn viewport_tool(
    directory: &Path,
    request: &WorkerRequest,
    command: &mut Command,
    label: &str,
) -> io::Result<Vec<u8>> {
    if cancelled(directory, request) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Private viewport command cancelled before launch",
        ));
    }
    let stdout_path = directory.join(format!("{label}.stdout"));
    let stderr_path = directory.join(format!("{label}.stderr"));
    let stdout = File::create(&stdout_path)?;
    let stderr = File::create(&stderr_path)?;
    command
        .current_dir(directory)
        .env_remove("DISPLAY")
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .process_group(0);
    util::json_write(
        &directory.join(format!("{label}.json")),
        &json!({"program":command.get_program().to_string_lossy(),"args":command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect::<Vec<_>>(),"private_runtime":directory.join("wayland"),"wayland_display":std::env::var_os("WAYLAND_DISPLAY").map(|value| value.to_string_lossy().into_owned())}),
    )?;
    let mut child = command.spawn()?;
    let started = Instant::now();
    let result = (|| {
        loop {
            if cancelled(directory, request) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Private viewport command cancelled",
                ));
            }
            if fs::metadata(&stdout_path)?.len() > VIEWPORT_TOOL_BYTES as u64
                || fs::metadata(&stderr_path)?.len() > VIEWPORT_TOOL_BYTES as u64
            {
                return Err(invalid(
                    "Private viewport command exceeds its output budget",
                ));
            }
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    return Err(invalid(format!(
                        "Private viewport command {label} failed with {status}"
                    )));
                }
                return Ok(());
            }
            if started.elapsed() > Duration::from_secs(5) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Private viewport command timed out",
                ));
            }
            thread::sleep(Duration::from_millis(50));
        }
    })();
    let cleanup = crate::process::stop_group(&mut child);
    match (result, cleanup) {
        (Ok(()), Ok(())) => {}
        (Err(a), Err(b)) => return Err(invalid(format!("{a}; viewport command cleanup: {b}"))),
        (Err(error), _) | (_, Err(error)) => return Err(error),
    }
    util::read(&stderr_path, VIEWPORT_TOOL_BYTES)?;
    util::read(&stdout_path, VIEWPORT_TOOL_BYTES)
}

#[derive(serde::Deserialize)]
struct PrivateOutput {
    name: String,
    enabled: bool,
    scale: f64,
    transform: String,
    modes: Vec<PrivateMode>,
}

#[derive(serde::Deserialize)]
struct PrivateMode {
    width: u32,
    height: u32,
    current: bool,
}

fn private_output(bytes: &[u8]) -> io::Result<PrivateOutput> {
    let outputs: Vec<PrivateOutput> = serde_json::from_slice(bytes).map_err(io::Error::other)?;
    let [output]: [PrivateOutput; 1] = outputs.try_into().map_err(|_: Vec<PrivateOutput>| {
        invalid("Private capture requires exactly one headless output")
    })?;
    if !output.enabled
        || output.scale != 1.0
        || output.transform != "normal"
        || !output.name.strip_prefix("HEADLESS-").is_some_and(|suffix| {
            !suffix.is_empty()
                && suffix.len() <= 8
                && suffix.bytes().all(|byte| byte.is_ascii_digit())
        })
    {
        return Err(invalid(
            "Private capture output identity or transform is unsupported",
        ));
    }
    Ok(output)
}

fn configure_viewport(
    directory: &Path,
    request: &WorkerRequest,
    selected: CaptureViewport,
) -> io::Result<()> {
    if selected == DEFAULT_VIEWPORT {
        return Ok(());
    }
    if std::env::var_os("WAYLAND_DISPLAY").as_deref() != Some(std::ffi::OsStr::new("wayland-0")) {
        return Err(invalid(
            "Private output management requires the owned Wayland socket",
        ));
    }
    let before = viewport_tool(
        directory,
        request,
        Command::new("wlr-randr").arg("--json"),
        "output-before",
    )?;
    let output = private_output(&before)?;
    let mode = format!("{}x{}@60Hz", selected.width, selected.height);
    viewport_tool(
        directory,
        request,
        Command::new("wlr-randr").args(["--output", &output.name, "--custom-mode", &mode]),
        "output-mode",
    )?;
    let after = viewport_tool(
        directory,
        request,
        Command::new("wlr-randr").arg("--json"),
        "output-after",
    )?;
    let resized = private_output(&after)?;
    let current = resized
        .modes
        .iter()
        .filter(|mode| mode.current)
        .collect::<Vec<_>>();
    if resized.name != output.name
        || current.len() != 1
        || current[0].width != selected.width
        || current[0].height != selected.height
    {
        return Err(invalid(
            "Private headless output did not accept the selected capture mode",
        ));
    }
    Ok(())
}

fn viewport(
    directory: &Path,
    request: &WorkerRequest,
    selected: CaptureViewport,
    largest: u16,
) -> io::Result<()> {
    let image = directory.join("viewport.png");
    viewport_tool(
        directory,
        request,
        Command::new("grim").arg(&image),
        "viewport-command",
    )?;
    read_viewport(directory, selected, largest).map(|_| ())
}

pub(crate) fn read_view(directory: &Path) -> io::Result<Vec<u8>> {
    read_viewport(directory, DEFAULT_VIEWPORT, 0)
}

fn read_viewport(directory: &Path, selected: CaptureViewport, largest: u16) -> io::Result<Vec<u8>> {
    let image = util::read(&directory.join("viewport.png"), 16 * 1024 * 1024)?;
    selected.verify_png(&image, largest)?;
    Ok(image)
}

pub(crate) fn loader_budget(directory: &Path) -> io::Result<()> {
    let mut count = 0usize;
    let mut bytes = 0u64;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with("loader.") {
            count += 1;
            bytes = bytes
                .checked_add(entry.metadata()?.len())
                .ok_or_else(|| invalid("Loader byte count overflow"))?;
            if count > 16 || bytes > 8 * 1024 * 1024 {
                return Err(invalid(
                    "Native loader diagnostics exceed their live budget",
                ));
            }
        }
    }
    Ok(())
}

fn modules(
    directory: &Path,
    root: &Path,
    native_pid: u32,
    profile: &WorkerProfile,
) -> io::Result<()> {
    let mut found = BTreeSet::new();
    let mut count = 0;
    let mut bytes = 0;
    let pattern = Regex::new(r"file=(.+?) \[\d+\];\s+generating link map|calling init:\s*(.+)$")
        .map_err(io::Error::other)?;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_name() != format!("loader.{native_pid}").as_str() {
            continue;
        }
        count += 1;
        bytes += entry.metadata()?.len();
        if count > 16 || bytes > 8 * 1024 * 1024 {
            return Err(invalid("Native loader diagnostics exceed their budget"));
        }
        for line in util::diagnostic_text(&entry.path(), 8 * 1024 * 1024)?.lines() {
            let Some(captures) = pattern.captures(line) else {
                continue;
            };
            let Some(path) = captures.get(1).or_else(|| captures.get(2)) else {
                continue;
            };
            let path = PathBuf::from(path.as_str().trim());
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !matches!(name, "engine.so" | "vtex_dll.so" | "bsppack.so") {
                continue;
            }
            let actual = if path.is_absolute() {
                path.clone()
            } else {
                root.join(&path)
            }
            .canonicalize()?;
            if actual != root.join("bin/linux64").join(name).canonicalize()? {
                return Err(invalid(format!(
                    "Native module {name} loaded from an unexpected path"
                )));
            }
            found.insert(name.to_owned());
        }
    }
    if !found.contains("engine.so")
        || matches!(profile, WorkerProfile::Reflection(_)) && found.len() != 3
    {
        return Err(invalid(
            "Did not positively observe all pinned native capture modules",
        ));
    }
    Ok(())
}

pub(crate) fn cancelled(directory: &Path, request: &WorkerRequest) -> bool {
    directory.join("cancel").exists()
        || crate::process::start_time(request.supervisor)
            .ok()
            .as_deref()
            != Some(&request.supervisor_start)
}

fn sample_progress(text: &str, passes: usize, samples: usize) -> io::Result<usize> {
    let Some((_, body)) = text.split_once(BEGIN) else {
        return Ok(0);
    };
    let mut current = 0;
    for line in body
        .split_inclusive('\n')
        .take_while(|line| !line.contains(RETURNED))
    {
        if !line.ends_with('\n') || !line.starts_with("bounce:") {
            continue;
        }
        let pass = current / samples + 1;
        let sample = current % samples + 1;
        if pass > passes
            || line.trim_end() != format!("bounce: {pass}/{passes} sample: {sample}/{samples}")
        {
            return Err(invalid(format!(
                "Unexpected native reflection progress: {}",
                line.trim_end()
            )));
        }
        current += 1;
    }
    Ok(current)
}

fn check_sample_loads(text: &str, profile: &ReflectionProfile) -> io::Result<()> {
    for sample in &profile.samples {
        let name = sample
            .texture
            .trim_start_matches("materials/")
            .trim_end_matches(".vtf");
        for namespace in std::iter::once(&profile.map_name).chain(&profile.feedback_namespace) {
            let path = name.replacen(&profile.map_name, namespace, 1);
            if text.contains(&format!("Error reading texture data \"{path}\""))
                || text.contains(&format!("couldn't find {path}"))
            {
                return Err(invalid(format!(
                    "Native engine rejected reflection texture {path}"
                )));
            }
        }
    }
    Ok(())
}

fn execute(directory: &Path, request: &WorkerRequest) -> io::Result<()> {
    if request.version != crate::process::WORKER_VERSION
        || directory.file_name().and_then(|n| n.to_str()) != Some(&request.nonce)
    {
        return Err(invalid("Invalid private worker protocol identity"));
    }
    util::validate_name(request.map_name())?;
    if std::env::var_os("WAYLAND_DISPLAY").is_none()
        || std::env::var_os("XDG_RUNTIME_DIR").as_deref()
            != Some(directory.join("wayland").as_os_str())
    {
        return Err(invalid("Native worker requires its private compositor"));
    }
    guard::validate_environment(&request.environment)?;
    let (largest, selected_viewport) = match &request.profile {
        WorkerProfile::Reflection(profile) => {
            if !(1..=32).contains(&profile.samples.len()) {
                return Err(invalid("Invalid native reflection sample count"));
            }
            let largest = profile
                .samples
                .iter()
                .map(|sample| sample.dimension)
                .max()
                .unwrap_or(DEFAULT_SAMPLE_EDGE);
            (largest, CaptureViewport::for_largest(largest)?)
        }
        WorkerProfile::View(view) => {
            view.validate()?;
            (0, DEFAULT_VIEWPORT)
        }
    };
    configure_viewport(directory, request, selected_viewport)?;
    let game = game_directory(directory, request)?;
    for name in ["config", "cache", "data"] {
        fs::create_dir_all(directory.join("settings").join(name))?;
    }
    let root = request.environment.engine_root.canonicalize()?;
    let port_socket = UdpSocket::bind("127.0.0.1:0")?;
    let port = port_socket.local_addr()?.port();
    drop(port_socket);
    let log = File::create(directory.join("launcher.log"))?;
    let executable = root.join("cstrike_linux64").canonicalize()?;
    let mut isolated = crate::isolation::Launch::new(directory, &executable)?;
    let command = &mut isolated.command;
    command
        .current_dir(&root)
        .args(["-game"])
        .arg(&game)
        .args(["-windowed", "-w"])
        .arg(selected_viewport.width.to_string())
        .arg("-h")
        .arg(selected_viewport.height.to_string())
        .arg("-novid");
    command
        .args(["-nomaster", "-nojoy", "-console", "-port"])
        .arg(port.to_string());
    private_launch_options(command);
    command
        .env("LD_LIBRARY_PATH", root.join("bin/linux64"))
        .env("LD_DEBUG", "files")
        .env("LD_DEBUG_OUTPUT", directory.join("loader"))
        .env("SteamAppId", "240")
        .env("SteamGameId", "240")
        .env("SDL_VIDEODRIVER", "x11")
        .env("XDG_CONFIG_HOME", directory.join("settings/config"))
        .env("XDG_CACHE_HOME", directory.join("settings/cache"))
        .env("XDG_DATA_HOME", directory.join("settings/data"))
        .env_remove("LD_PRELOAD")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    util::json_write(
        &directory.join("command.json"),
        &json!({"program":command.get_program().to_string_lossy(),"args":command.get_args().map(|arg|arg.to_string_lossy().into_owned()).collect::<Vec<_>>(),"native_program":executable,"cwd":root,"native_default_sample_size":DEFAULT_SAMPLE_EDGE,"largest_sample":largest,"viewport":{"width":selected_viewport.width,"height":selected_viewport.height},"desktop_input":false,"filesystem_isolation":{"external_paths":"read_only","writable_capture_directory":directory}}),
    )?;
    guard::ensure_no_client(&root)?;
    if cancelled(directory, request) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Native capture caller exited or cancelled before launch",
        ));
    }
    let mut child = isolated.spawn()?;
    let started = Instant::now();
    let console = game.join("hammerr-capture.log");
    let mut armed = false;
    let mut disarmed = false;
    let mut native = None;
    let result = (|| {
        loop {
            if cancelled(directory, request) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Native capture cancelled or parent exited",
                ));
            }
            if native.is_none()
                && let Some(identity) = isolated.identity(&child, &executable)?
            {
                util::json_write(&directory.join("native-process.json"), &identity)?;
                native = Some(identity);
            }
            let text = if console.exists() {
                util::diagnostic_text(&console, util::MAX_LOG)?
            } else {
                String::new()
            };
            verify_native_diagnostics(&text)?;
            if fs::metadata(directory.join("launcher.log"))?.len() > 8 * 1024 * 1024 {
                return Err(invalid("Native launcher log exceeds 8 MiB"));
            }

            loader_budget(directory)?;
            util::private_budget(directory, &root)?;
            if !armed && text.contains(READY) {
                if native.is_none() {
                    return Err(invalid(
                        "Native capture did not establish its isolated host process identity",
                    ));
                }
                if text
                    .find(PREMAP)
                    .zip(text.find("HAMMERR_MAPSPAWN"))
                    .is_none_or(|(a, b)| a >= b)
                {
                    return Err(invalid("Private controls were not applied before map load"));
                }
                verify_controls(&text, request.channel())?;
                if let WorkerProfile::View(view) = &request.profile {
                    view.check_camera(&text)?;
                }
                viewport(directory, request, selected_viewport, largest)?;
                if let WorkerProfile::Reflection(profile) = &request.profile {
                    check_sample_loads(&text, profile)?;
                }
                let cfg = capture_commands(request);
                util::atomic_write(&game.join("cfg/hammerr_capture_once.cfg"), cfg.as_bytes())?;
                armed = true;
            }
            if armed && !disarmed && text.contains(BEGIN) {
                let next = match request.profile {
                    WorkerProfile::Reflection(_) => "echo HAMMERR_CUBEMAP_DISARMED\n".to_string(),
                    WorkerProfile::View(_) => finish_commands(request),
                };
                util::atomic_write(&game.join("cfg/hammerr_capture_once.cfg"), next.as_bytes())?;
                disarmed = true;
            }
            if let WorkerProfile::Reflection(profile) = &request.profile {
                let passes = profile.passes();
                let samples = profile.samples.len();
                let current = sample_progress(&text, passes, samples)?;
                util::json_write(
                    &directory.join("progress.json"),
                    &[current, passes * samples],
                )?;
            }
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    let hint = match request.profile {
                        WorkerProfile::Reflection(_) => {
                            format!("Inspect {}", directory.join("launcher.log").display())
                        }
                        WorkerProfile::View(_) => {
                            "Check the CS:S installation and compiled map".to_owned()
                        }
                    };
                    return Err(invalid(format!(
                        "Isolated native client exited with {status}. {hint}"
                    )));
                }
                break;
            }
            if started.elapsed() > Duration::from_secs(180) {
                let message = if text.contains("HAMMERR_MAPSPAWN") && !text.contains(READY) {
                    "Native capture timed out before player readiness. Include a clear Terrorist spawn in the build and check team access"
                } else {
                    "Native capture exceeded 180 seconds"
                };
                return Err(io::Error::new(io::ErrorKind::TimedOut, message));
            }
            thread::sleep(Duration::from_millis(100));
        }
        let text = util::diagnostic_text(&console, util::MAX_LOG)?;
        verify_native_diagnostics(&text)?;
        verify_markers(&text, request)?;
        if let WorkerProfile::Reflection(profile) = &request.profile {
            check_sample_loads(&text, profile)?;
            let passes = profile.passes();
            let samples = profile.samples.len();
            if sample_progress(&text, passes, samples)? != passes * samples {
                return Err(invalid(
                    "Native capture did not report every pass and sample",
                ));
            }
        }
        let native =
            native.ok_or_else(|| invalid("Native capture has no isolated process receipt"))?;
        modules(directory, &root, native.pid, &request.profile)?;
        stop_client_group(&mut child)?;
        if let WorkerProfile::Reflection(profile) = &request.profile {
            let captured = game.join("maps").join(format!("{}.bsp", profile.map_name));
            if fs::metadata(&captured)?.len() > util::MAX_BSP as u64 {
                return Err(invalid("Native captured BSP exceeds its file budget"));
            }
            fs::rename(captured, directory.join("captured.bsp"))?;
        }
        util::private_budget(directory, &root)?;
        Ok(())
    })();
    let cleanup = stop_client_group(&mut child);
    match (result, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(a), Err(b)) => Err(invalid(format!("{a}; native process cleanup: {b}"))),
        (Err(e), _) | (_, Err(e)) => Err(e),
    }
}

pub(crate) fn stop_client_group(child: &mut std::process::Child) -> io::Result<()> {
    crate::process::stop_group(child)
}

pub(crate) fn run(directory: &Path) -> io::Result<()> {
    let directory = directory.canonicalize()?;
    let request: WorkerRequest = util::json_read(&directory.join("request.json"), 2 * 1024 * 1024)?;
    let baseline: Baseline = util::json_read(
        &directory.join("private-preservation-before.json"),
        util::MAX_CONFIG,
    )?;
    let started = Instant::now();
    unsafe {
        let limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        libc::setrlimit(libc::RLIMIT_CORE, &limit);
    }
    let result = execute(&directory, &request);
    let audit = guard::finish(&baseline, &directory, "worker");
    let error = match (&result, &audit) {
        (Ok(()), Ok(())) => None,
        (Err(a), Err(b)) => Some(format!("{a}; preservation audit: {b}")),
        (Err(e), _) | (_, Err(e)) => Some(e.to_string()),
    };
    util::json_write(
        &directory.join("result.json"),
        &WorkerResult {
            success: error.is_none(),
            error: error.clone(),
            elapsed_ms: started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
            verified_controls: result.is_ok(),
        },
    )?;
    if let Some(error) = error {
        Err(invalid(error))
    } else {
        Ok(())
    }
}
