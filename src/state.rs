use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

use anyhow::{Context, Result};
use chrono::{DateTime, FixedOffset};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone)]
pub struct StatePaths {
    pub state_path: PathBuf,
    pub lock_path: PathBuf,
    pub log_path: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub struct StateFile {
    pub scheduler_running: bool,
    pub scheduler_pid: Option<u32>,
    pub target_session: Option<String>,
    pub target_session_id: Option<String>,
    pub challenge_pid: Option<u32>,
    pub active_challenge: bool,
    pub posting: bool,
    pub stop_requested: bool,
    pub skip_requested: bool,
    pub challenge_started_at: Option<DateTime<FixedOffset>>,
    pub challenge_deadline_at: Option<DateTime<FixedOffset>>,
    pub next_challenge_at: Option<DateTime<FixedOffset>>,
    pub last_gist_url: Option<String>,
    pub last_posted_filename: Option<String>,
}

pub struct LockedState {
    _lock_file: File,
    paths: StatePaths,
    pub state: StateFile,
}

impl StatePaths {
    pub fn for_socket(socket_path: &str) -> Result<Self> {
        let socket_hash = socket_hash(socket_path);

        let dir = state_home().join("tmux-real");
        fs::create_dir_all(&dir)
            .with_context(|| format!("failed to create state dir {}", dir.display()))?;

        Ok(Self {
            state_path: dir.join(format!("{socket_hash}.json")),
            lock_path: dir.join(format!("{socket_hash}.lock")),
            log_path: dir.join(format!("{socket_hash}.log")),
        })
    }
}

impl LockedState {
    pub fn open(paths: &StatePaths) -> Result<Self> {
        let lock_file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&paths.lock_path)
            .with_context(|| format!("failed to open lock file {}", paths.lock_path.display()))?;
        lock_file
            .lock_exclusive()
            .with_context(|| format!("failed to lock {}", paths.lock_path.display()))?;

        let state = if paths.state_path.exists() {
            let raw = fs::read_to_string(&paths.state_path).with_context(|| {
                format!("failed to read state file {}", paths.state_path.display())
            })?;
            serde_json::from_str(&raw).with_context(|| {
                format!("failed to parse state file {}", paths.state_path.display())
            })?
        } else {
            StateFile::default()
        };

        Ok(Self {
            _lock_file: lock_file,
            paths: paths.clone(),
            state,
        })
    }

    pub fn save(&self) -> Result<()> {
        let raw =
            serde_json::to_string_pretty(&self.state).context("failed to serialize state file")?;
        let dir = self
            .paths
            .state_path
            .parent()
            .context("state path has no parent")?;
        let mut file = tempfile::NamedTempFile::new_in(dir)
            .context("failed to create temporary state file")?;
        file.write_all(raw.as_bytes())
            .context("failed to write temporary state file")?;
        file.persist(&self.paths.state_path).with_context(|| {
            format!(
                "failed to write state file {}",
                self.paths.state_path.display()
            )
        })?;
        Ok(())
    }
}

pub fn log_event(paths: &StatePaths, message: &str) -> Result<()> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options
        .open(&paths.log_path)
        .with_context(|| format!("failed to open log file {}", paths.log_path.display()))?;
    writeln!(file, "{message}")
        .with_context(|| format!("failed to append log file {}", paths.log_path.display()))
}

pub fn socket_hash(socket_path: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(socket_path.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn state_home() -> PathBuf {
    if let Some(path) = env::var_os("XDG_STATE_HOME").filter(|p| Path::new(p).is_absolute()) {
        return PathBuf::from(path);
    }

    if let Some(home) = env::var_os("HOME") {
        return Path::new(&home).join(".local").join("state");
    }

    PathBuf::from(".")
}

#[cfg(test)]
mod tests {
    use super::{socket_hash, StateFile};

    #[test]
    fn reads_state_written_before_owner_fields_were_added() {
        let mut stored = serde_json::to_value(StateFile::default()).unwrap();
        let fields = stored.as_object_mut().unwrap();
        fields.remove("target_session_id");
        fields.remove("challenge_pid");
        let loaded: StateFile = serde_json::from_value(stored).unwrap();
        assert!(loaded.target_session_id.is_none());
        assert!(loaded.challenge_pid.is_none());
    }

    #[test]
    fn socket_hash_is_stable() {
        let hash1 = socket_hash("/tmp/tmux-1000/default");
        let hash2 = socket_hash("/tmp/tmux-1000/default");
        let hash3 = socket_hash("/tmp/tmux-1000/other");
        assert_eq!(hash1, hash2);
        assert_ne!(hash1, hash3);
    }
}
