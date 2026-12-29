//! Shared account, read-only discovery, Drive controls and native window helpers.
mod auth;
pub mod discovery;
pub mod drive;
pub mod ipc;
pub mod registry;
pub mod ui;

use cupertino_kit::{Accent, Appearance};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

pub type Result<T> = std::result::Result<T, String>;
pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .expect("absolute HOME required")
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn run<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(f)
}

pub(crate) fn private_dir(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    let meta = path.symlink_metadata()?;
    if !meta.is_dir()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o077 != 0
    {
        return Err(io::Error::other("Expected a private, owner-only directory"));
    }
    Ok(())
}
pub fn save(path: &Path, data: &impl Serialize) -> Result<()> {
    let dir = path.parent().ok_or("Missing directory")?;
    let write = || -> io::Result<()> {
        private_dir(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut file, data)?;
        file.flush()?;
        file.persist(path)?;
        Ok(())
    };
    write().map_err(|e| format!("Could not save {}: {e}", path.display()))
}
pub fn load<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let file = fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() || file.metadata().ok()?.len() > 1024 * 1024 {
        return None;
    }
    serde_json::from_reader(io::BufReader::new(file)).ok()
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Preferences {
    pub appearance: Appearance,
    pub accent: Accent,
    pub low_power: bool,
    pub reduced_transparency: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            accent: Accent::Blue,
            low_power: true,
            reduced_transparency: false,
        }
    }
}
impl Preferences {
    fn path() -> PathBuf {
        home().join(".config/apple-ecosystem/preferences.json")
    }
    pub fn read() -> Self {
        load(&Self::path()).unwrap_or_default()
    }
    pub fn write(&self) -> Result<()> {
        save(&Self::path(), self)
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Service {
    Passwords,
    Messages,
    Music,
    Drive,
}
impl Service {
    pub const ALL: [Self; 4] = [Self::Passwords, Self::Messages, Self::Music, Self::Drive];
    pub fn name(self) -> &'static str {
        match self {
            Self::Passwords => "Passwords",
            Self::Messages => "Messages",
            Self::Music => "Music",
            Self::Drive => "iCloud Drive",
        }
    }
    pub fn step(self) -> &'static str {
        match self {
            Self::Passwords => "Confirm your device passcode in Passwords to join iCloud Keychain.",
            Self::Messages => {
                "Complete device registration in Messages. Hardware signing may be required."
            }
            Self::Music => "Authorize Apple Music in Lyra.",
            Self::Drive => "Approve web access and complete verification in iCloud Drive.",
        }
    }
}
#[derive(Clone, Default, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Account {
    pub apple_id: String,
    pub display_name: String,
    pub dsid: String,
    pub signed_in: bool,
    pub updated_unix: u64,
    pub service_links: BTreeMap<Service, bool>,
}
impl Account {
    fn path() -> PathBuf {
        home().join(".local/state/apple-ecosystem/account.json")
    }
    pub fn read() -> Self {
        load(&Self::path()).unwrap_or_default()
    }
    fn write(&mut self) -> Result<()> {
        self.updated_unix = now();
        save(&Self::path(), self)
    }
    pub fn mock() -> Self {
        Self {
            apple_id: "sam@example.com".into(),
            display_name: "Sam Rivera".into(),
            dsid: "12345678".into(),
            signed_in: true,
            updated_unix: now(),
            service_links: Service::ALL.into_iter().map(|s| (s, true)).collect(),
        }
    }
}
/// Pipes are drained concurrently with the child. A deadline cancels the wait and kills
/// the direct child even if a CLI wrapper or one of its descendants holds a pipe open.
async fn output(mut cmd: Command, input: Option<&[u8]>, secs: u64) -> Result<Output> {
    cmd.kill_on_drop(true)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    timeout(Duration::from_secs(secs), async {
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Could not run command: {e}"))?;
        if let Some(data) = input {
            let mut stdin = child.stdin.take().ok_or("No input pipe")?;
            stdin
                .write_all(data)
                .await
                .map_err(|_| "Could not provide command input")?;
        }
        child
            .wait_with_output()
            .await
            .map_err(|_| "Could not read command output".into())
    })
    .await
    .map_err(|_| "Command timed out")?
}
#[cfg(test)]
mod tests;
