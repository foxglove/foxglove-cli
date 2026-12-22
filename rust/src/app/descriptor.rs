//! The file in which the desktop app describes itself to the CLI.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

const SCHEMA_VERSION: u64 = 1;
/// Selects another descriptor, for development builds of the app and for tests.
const PATH_VARIABLE: &str = "FOXGLOVE_APP_DESCRIPTOR";
/// The app writes to the user's profile folder. Git Bash can set `HOME` to another folder on
/// Windows.
const HOME_VARIABLE: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(super) enum State {
    Listening,
    Disabled,
    Closed,
    Error,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Descriptor {
    pub(super) executable_path: PathBuf,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(super) bundle_path: Option<PathBuf>,
    /// The process that listens at `endpoint`.
    #[serde(default)]
    pub(super) pid: u32,
    pub(super) state: State,
    pub(super) endpoint: Option<String>,
    pub(super) error: Option<String>,
}

/// Why the CLI has no usable desktop app.
#[derive(Debug)]
pub(super) enum DescriptorError {
    Missing,
    Unreadable(PathBuf, String),
    UnsupportedSchema(u64),
    ExecutableMissing(PathBuf),
}

impl fmt::Display for DescriptorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => formatter.write_str(
                "The Foxglove desktop app is necessary. Install it from https://foxglove.dev/download, then open it once.",
            ),
            Self::Unreadable(path, reason) => write!(
                formatter,
                "Failed to read {}: {reason}. Open the Foxglove desktop app to write the file again.",
                path.display()
            ),
            Self::UnsupportedSchema(version) => write!(
                formatter,
                "This version of the Foxglove desktop app needs a newer CLI (descriptor version {version}). Update the Foxglove CLI."
            ),
            Self::ExecutableMissing(path) => write!(
                formatter,
                "The Foxglove desktop app is not at {}. Install it from https://foxglove.dev/download, then open it once.",
                path.display()
            ),
        }
    }
}

fn path() -> Option<PathBuf> {
    let variable = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    variable(PATH_VARIABLE).map(PathBuf::from).or_else(|| {
        variable(HOME_VARIABLE).map(|home| Path::new(&home).join(".foxglove").join("app.json"))
    })
}

/// Read the descriptor and check that the app it names is installed.
pub(super) fn load() -> Result<Descriptor, DescriptorError> {
    load_from(&path().ok_or(DescriptorError::Missing)?)
}

fn load_from(path: &Path) -> Result<Descriptor, DescriptorError> {
    let unreadable = |reason: String| DescriptorError::Unreadable(path.to_owned(), reason);
    let raw = std::fs::read(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => DescriptorError::Missing,
        _ => unreadable(error.to_string()),
    })?;
    // Check the version alone first, because a later version can change any other field.
    let version = serde_json::from_slice::<Version>(&raw)
        .map_err(|error| unreadable(error.to_string()))?
        .schema_version;
    if version > SCHEMA_VERSION {
        return Err(DescriptorError::UnsupportedSchema(version));
    }
    let descriptor: Descriptor =
        serde_json::from_slice(&raw).map_err(|error| unreadable(error.to_string()))?;
    if !descriptor.executable_path.is_file() {
        return Err(DescriptorError::ExecutableMissing(
            descriptor.executable_path,
        ));
    }
    Ok(descriptor)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Version {
    schema_version: u64,
}
