use std::env;
use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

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
    pub server_pid: Option<u32>,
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

        let dir = state_home(env::var_os("XDG_STATE_HOME"), env::var_os("HOME"))?.join("tmux-real");
        let mut builder = DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        builder.mode(0o700);
        builder
            .create(&dir)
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
        let mut options = OpenOptions::new();
        options.create(true).read(true).write(true).truncate(false);
        #[cfg(unix)]
        options.mode(0o600);
        let lock_file = options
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

fn state_home(xdg_state_home: Option<OsString>, home: Option<OsString>) -> Result<PathBuf> {
    let absolute = |path: Option<OsString>| path.map(PathBuf::from).filter(|p| p.is_absolute());
    absolute(xdg_state_home)
        .or_else(|| absolute(home).map(|home| home.join(".local").join("state")))
        .context(
            "cannot locate the state directory; set HOME or XDG_STATE_HOME to an absolute path",
        )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{socket_hash, state_home, StateFile};

    #[test]
    fn state_home_requires_an_absolute_path() {
        let resolve = |xdg: Option<&str>, home: Option<&str>| {
            state_home(xdg.map(Into::into), home.map(Into::into))
        };
        assert_eq!(resolve(Some("/x"), Some("/h")).unwrap(), Path::new("/x"));
        for xdg in [None, Some(""), Some("relative")] {
            assert_eq!(
                resolve(xdg, Some("/h")).unwrap(),
                Path::new("/h/.local/state")
            );
        }
        for home in [None, Some(""), Some("relative")] {
            assert!(resolve(None, home).is_err());
        }
    }

    #[test]
    fn reads_state_written_before_owner_fields_were_added() {
        let mut stored = serde_json::to_value(StateFile::default()).unwrap();
        let fields = stored.as_object_mut().unwrap();
        fields.remove("target_session_id");
        fields.remove("challenge_pid");
        fields.remove("server_pid");
        let loaded: StateFile = serde_json::from_value(stored).unwrap();
        assert!(loaded.target_session_id.is_none());
        assert!(loaded.challenge_pid.is_none());
        assert!(loaded.server_pid.is_none());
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
