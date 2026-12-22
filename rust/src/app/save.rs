//! Files that `foxglove app tool` writes.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use reqwest::redirect::Policy;
use reqwest::Url;

use super::AppError;
use crate::api::{is_loopback, transport_error, CONNECT_TIMEOUT, READ_TIMEOUT};
use crate::export::create_export_file;

const MAX_REDIRECTS: usize = 10;

/// A file that did not exist before. Dropping it before `finish` removes it.
struct NewFile {
    path: PathBuf,
    file: Option<File>,
}

impl NewFile {
    fn create(path: &Path) -> io::Result<Self> {
        Ok(Self {
            path: path.to_owned(),
            file: Some(create_export_file(path)?),
        })
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), AppError> {
        self.file
            .as_mut()
            .map_or(Ok(()), |file| file.write_all(bytes))
            .map_err(|error| write_error(&self.path, &error))
    }

    fn finish(mut self) {
        self.file = None;
    }
}

impl Drop for NewFile {
    fn drop(&mut self) {
        // Windows cannot remove an open file.
        if let Some(file) = self.file.take() {
            drop(file);
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Check that a file can be created at `path`, so that no tool runs when its result cannot be
/// saved.
pub(super) fn check_target(path: &Path) -> Result<(), AppError> {
    // A dangling symlink also counts as a file that exists.
    if fs::symlink_metadata(path).is_ok() {
        return Err(write_error(path, &io::ErrorKind::AlreadyExists.into()));
    }
    if path
        .as_os_str()
        .to_string_lossy()
        .ends_with(std::path::is_separator)
    {
        return Err(AppError::other(format!(
            "{} is not a file name.",
            path.display()
        )));
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if !parent.is_dir() {
        return Err(AppError::other(format!(
            "The folder {} does not exist.",
            parent.display()
        )));
    }
    Ok(())
}

pub(super) fn write_new(path: &Path, bytes: &[u8]) -> Result<(), AppError> {
    let mut file = NewFile::create(path).map_err(|error| write_error(path, &error))?;
    file.write(bytes)?;
    file.finish();
    Ok(())
}

/// Save to a new file in the temporary folder.
pub(super) fn write_temporary(bytes: &[u8], extension: &str) -> Result<PathBuf, AppError> {
    let directory = std::env::temp_dir();
    for number in 1_u32.. {
        let path = directory.join(format!(
            "foxglove-capture-{}-{number}.{extension}",
            std::process::id()
        ));
        match NewFile::create(&path) {
            Ok(mut file) => {
                file.write(bytes)?;
                file.finish();
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(write_error(&path, &error)),
        }
    }
    unreachable!("a file name is free")
}

/// Download a signed URL. The request has no Foxglove credentials, and the signature stays out of
/// errors and of the `Referer` header.
pub(super) async fn download(url: &str, path: &Path) -> Result<(), AppError> {
    let failed = |error| AppError::other(format!("Failed to download the file: {error}"));
    let transport = |error| failed(transport_error(error, true).to_string());
    let url = Url::parse(url).map_err(|error| failed(format!("invalid URL: {error}")))?;
    if !is_allowed(&url) {
        return Err(failed("the URL must use https".to_owned()));
    }
    let client = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .user_agent(crate::runtime::user_agent())
        .referer(false)
        .redirect(Policy::custom(|attempt| {
            if !is_allowed(attempt.url()) {
                attempt.error("the redirect URL must use https")
            } else if attempt.previous().len() > MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(transport)?;
    let mut response = client.get(url).send().await.map_err(transport)?;
    if !response.status().is_success() {
        return Err(failed(format!("unexpected status {}", response.status())));
    }
    let mut file = NewFile::create(path).map_err(|error| write_error(path, &error))?;
    while let Some(chunk) = response.chunk().await.map_err(transport)? {
        file.write(&chunk)?;
    }
    file.finish();
    Ok(())
}

fn is_allowed(url: &Url) -> bool {
    match url.scheme() {
        "https" => true,
        "http" => is_loopback(url),
        _ => false,
    }
}

fn write_error(path: &Path, error: &io::Error) -> AppError {
    if error.kind() == io::ErrorKind::AlreadyExists {
        return AppError::other(format!(
            "{} already exists. Choose another file for --output.",
            path.display()
        ));
    }
    AppError::other(format!("Failed to write {}: {error}", path.display()))
}
