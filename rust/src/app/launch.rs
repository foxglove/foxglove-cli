//! Start the desktop app as a process that outlives the CLI.

use std::path::Path;
use std::process::{Command, Stdio};

use tokio::time::Instant;

use super::descriptor::Descriptor;
use super::{AppError, Failure};

/// Agents that run in an editor extension can pass these on. With the first, the app starts as
/// plain Node.js. With the others, the app acts as a Snap or Flatpak build, which opens no socket.
const REMOVED_VARIABLES: [&str; 3] = ["ELECTRON_RUN_AS_NODE", "SNAP", "FLATPAK_ID"];

/// Start the app, which opens `file` in a new tab. If the app already runs, that app opens the
/// file.
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    allow(clippy::unused_async, unused_variables)
)]
pub(super) async fn launch(
    descriptor: &Descriptor,
    file: Option<&Path>,
    deadline: Instant,
) -> Result<(), AppError> {
    let mut command = launch_command(descriptor, file)?;
    for variable in REMOVED_VARIABLES {
        command.env_remove(variable);
    }
    // The app must not keep the folder of the CLI in use.
    if let Some(folder) = descriptor.executable_path.parent() {
        command.current_dir(folder);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(any(windows, target_os = "macos"))]
    return wait_for_launcher(command, deadline).await;
    #[cfg(not(any(windows, target_os = "macos")))]
    command
        .spawn()
        .map(drop)
        .map_err(|error| launch_error(&error.to_string()))
}

#[cfg(not(any(windows, target_os = "macos")))]
#[allow(clippy::unnecessary_wraps)]
fn launch_command(descriptor: &Descriptor, file: Option<&Path>) -> Result<Command, AppError> {
    use std::os::unix::process::CommandExt;

    let mut command = Command::new(&descriptor.executable_path);
    // Ctrl+C and a closed terminal stop only the process group of the CLI.
    command.process_group(0).args(file);
    Ok(command)
}

#[cfg(target_os = "macos")]
fn launch_command(descriptor: &Descriptor, file: Option<&Path>) -> Result<Command, AppError> {
    let bundle = descriptor
        .bundle_path
        .as_ref()
        .ok_or_else(|| launch_error("the app did not say where its bundle is"))?;
    let mut command = Command::new("/usr/bin/open");
    command.arg("-a").arg(bundle).args(file);
    Ok(command)
}

/// Rust passes every inheritable handle to a child process, also when the child's own streams are
/// null. The app would then hold the output pipe of the program that runs the CLI, and that
/// program would wait until the app quits. `Start-Process` passes no handles.
#[cfg(windows)]
#[allow(clippy::unnecessary_wraps)]
fn launch_command(descriptor: &Descriptor, file: Option<&Path>) -> Result<Command, AppError> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const SCRIPT: &str = "$ErrorActionPreference = 'Stop'; \
        $exe = $env:FOXGLOVE_LAUNCH_EXE; $file = $env:FOXGLOVE_LAUNCH_FILE; \
        Remove-Item Env:FOXGLOVE_LAUNCH_*; \
        if ($file) { Start-Process -FilePath $exe -ArgumentList ('\"' + $file + '\"') } \
        else { Start-Process -FilePath $exe }";
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let powershell =
        Path::new(&system_root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut command = Command::new(powershell);
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("FOXGLOVE_LAUNCH_EXE", &descriptor.executable_path)
        .env_remove("FOXGLOVE_LAUNCH_FILE")
        // PowerShell 7 sets module folders that Windows PowerShell cannot load.
        .env_remove("PSModulePath")
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(file) = file {
        command.env("FOXGLOVE_LAUNCH_FILE", file);
    }
    Ok(command)
}

#[cfg(any(windows, target_os = "macos"))]
async fn wait_for_launcher(command: Command, deadline: Instant) -> Result<(), AppError> {
    let mut command = tokio::process::Command::from(command);
    let mut launcher = command
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| launch_error(&error.to_string()))?;
    let status = tokio::time::timeout_at(deadline, launcher.wait())
        .await
        .map_err(|_| {
            AppError::new(
                Failure::Timeout,
                "The Foxglove desktop app did not start in time.".to_owned(),
            )
        })?
        .map_err(|error| launch_error(&error.to_string()))?;
    if status.success() {
        return Ok(());
    }
    Err(launch_error(&format!("the launcher ended with {status}")))
}

fn launch_error(reason: &str) -> AppError {
    AppError::new(
        Failure::Unavailable,
        format!("Failed to start the Foxglove desktop app: {reason}"),
    )
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::path::{Path, PathBuf};

    use super::launch_command;
    use crate::app::descriptor::{Descriptor, State};

    #[test]
    fn macos_opens_the_file_with_the_bundle() {
        let descriptor = Descriptor {
            executable_path: PathBuf::from("/Applications/Foxglove.app/Contents/MacOS/Foxglove"),
            bundle_path: Some(PathBuf::from("/Applications/Foxglove.app")),
            pid: 1,
            state: State::Closed,
            endpoint: None,
            error: None,
        };
        let command = launch_command(&descriptor, Some(Path::new("/data/a b.mcap"))).unwrap();
        assert_eq!(command.get_program(), "/usr/bin/open");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["-a", "/Applications/Foxglove.app", "/data/a b.mcap"]
        );
    }
}
