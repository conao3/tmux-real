use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use chrono::{DateTime, Duration as ChronoDuration, FixedOffset, Local};
use rand::RngExt;
use tempfile::tempdir;
use which::which;

use crate::config::{self, RuntimeConfig};
use crate::gist;
use crate::state::{self, LockedState, StateFile, StatePaths};
use crate::tmux::{Session, TmuxClient};

const START_THRESHOLDS: [u64; 8] = [60, 30, 10, 5, 4, 3, 2, 1];

pub fn cmd_init() -> Result<()> {
    let tmux = TmuxClient::for_current_client()?;
    tmux.verify_server()?;
    config::ensure_defaults(&tmux)
}

pub fn cmd_check() -> Result<()> {
    let tmux = TmuxClient::for_current_client()?;
    tmux.verify_server()?;
    let config = RuntimeConfig::load(&tmux)?;
    find_gh(&config)?;
    println!("configuration: valid");
    Ok(())
}

pub fn cmd_status() -> Result<()> {
    let tmux = TmuxClient::for_server_context()?;
    tmux.verify_server()?;
    let paths = StatePaths::for_socket(tmux.socket_path())?;
    let mut locked = LockedState::open(&paths)?;
    normalize_stale_state(&mut locked.state, &paths, tmux.server_pid());
    locked.save()?;

    let state = &locked.state;
    let name = state
        .target_session_id
        .as_deref()
        .and_then(|id| tmux.session_name(id).ok())
        .or_else(|| state.target_session.clone());
    println!(
        "scheduler: {}",
        if state.scheduler_running {
            "running"
        } else {
            "stopped"
        }
    );
    println!("target_session: {}", name.as_deref().unwrap_or("none"));
    println!(
        "active_challenge: {}",
        if state.active_challenge { "yes" } else { "no" }
    );
    println!(
        "next_challenge_at: {}",
        format_optional_time(state.next_challenge_at.as_ref())
    );
    println!(
        "last_gist_url: {}",
        state.last_gist_url.as_deref().unwrap_or("none")
    );
    println!(
        "last_posted_filename: {}",
        state.last_posted_filename.as_deref().unwrap_or("none")
    );
    Ok(())
}

pub fn cmd_start() -> Result<()> {
    let (tmux, config, session) = prepare_capture()?;
    let paths = StatePaths::for_socket(tmux.socket_path())?;
    let mut locked = LockedState::open(&paths)?;
    let state = &mut locked.state;
    normalize_stale_state(state, &paths, tmux.server_pid());

    if state.scheduler_running && state.target_session_id.as_deref() == Some(&session.id) {
        return Ok(());
    }
    ensure!(
        !is_busy(state),
        "scheduler or challenge is already active or stopping"
    );

    clear_state(state);
    // Hold the state lock across spawning and registration; the child reads it before doing work.
    let mut child = spawn_daemon(&tmux, &session.id, state::lock_owner(&paths)?)?;
    state.server_pid = Some(tmux.server_pid());
    state.scheduler_running = true;
    state.scheduler_pid = Some(child.id());
    state.owner_lock = true;
    set_target(state, &session);
    state.next_challenge_at = Some(next_challenge_at(&config));
    if let Err(error) = locked.save() {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok(())
}

pub fn cmd_once() -> Result<()> {
    let (tmux, config, session) = prepare_capture()?;
    let paths = StatePaths::for_socket(tmux.socket_path())?;
    let (deadline, _owner_lock) = {
        let mut locked = LockedState::open(&paths)?;
        let state = &mut locked.state;
        normalize_stale_state(state, &paths, tmux.server_pid());
        ensure!(
            !is_busy(state),
            "cannot run once while scheduler or challenge is already active or stopping"
        );
        clear_state(state);
        state.server_pid = Some(tmux.server_pid());
        state.challenge_pid = Some(std::process::id());
        let owner_lock = state::lock_owner(&paths)?;
        state.owner_lock = true;
        let deadline = begin_challenge(state, &session, config.grace_seconds);
        locked.save()?;
        (deadline, owner_lock)
    };

    let result = run_challenge(&tmux, &paths, &session, deadline, config.grace_seconds);
    complete_operation(result, clear_operation(&paths, false))
}

pub fn cmd_skip() -> Result<()> {
    let tmux = TmuxClient::for_server_context()?;
    tmux.verify_server()?;
    let paths = StatePaths::for_socket(tmux.socket_path())?;
    let target = {
        let mut locked = LockedState::open(&paths)?;
        normalize_stale_state(&mut locked.state, &paths, tmux.server_pid());
        ensure!(locked.state.active_challenge, "no active challenge to skip");
        ensure!(
            !locked.state.posting,
            "challenge is already posting; skip is no longer possible"
        );
        locked.state.skip_requested = true;
        locked.save()?;
        locked.state.target_session_id.clone()
    };
    if let Some(id) = target {
        tmux.display_message_best_effort(&id, "[tmux-real] skipped current challenge");
    }
    Ok(())
}

pub fn cmd_stop() -> Result<()> {
    let tmux = TmuxClient::for_server_context()?;
    tmux.verify_server()?;
    let paths = StatePaths::for_socket(tmux.socket_path())?;
    let target = {
        let mut locked = LockedState::open(&paths)?;
        normalize_stale_state(&mut locked.state, &paths, tmux.server_pid());
        if !locked.state.scheduler_running && !locked.state.active_challenge {
            return locked.save();
        }
        locked.state.scheduler_running = false;
        locked.state.stop_requested = true;
        locked.state.next_challenge_at = None;
        locked.save()?;
        (locked.state.target_session_id.clone(), locked.state.posting)
    };
    if let (Some(id), posting) = target {
        let message = if posting {
            "[tmux-real] stopping after the current post"
        } else {
            "[tmux-real] scheduler stopped"
        };
        tmux.display_message_best_effort(&id, message);
    }
    Ok(())
}

pub fn cmd_post_now() -> Result<()> {
    let (tmux, config, session) = prepare_capture()?;
    let paths = StatePaths::for_socket(tmux.socket_path())?;
    let url = capture_and_post(&tmux, &paths, &config, &session.id)?;
    tmux.display_message_best_effort(&session.id, &format!("[tmux-real] posted {url}"));
    Ok(())
}

fn prepare_capture() -> Result<(TmuxClient, RuntimeConfig, Session)> {
    let tmux = TmuxClient::for_current_client()?;
    let session = tmux.current_session()?;
    config::ensure_defaults(&tmux)?;
    let config = RuntimeConfig::load(&tmux)?;
    ensure_session_allowed(&config, &session.id, &session.name)?;
    ensure_gh_ready(&config)?;
    Ok((tmux, config, session))
}

pub fn cmd_daemon(socket_path: String, server_pid: u32, session_id: String) -> Result<()> {
    let tmux = TmuxClient::from_socket_path(socket_path, server_pid);
    let paths = StatePaths::for_socket(tmux.socket_path())?;
    {
        let locked = LockedState::open(&paths)?;
        ensure!(
            locked.state.scheduler_pid == Some(std::process::id())
                && locked.state.target_session_id.as_deref() == Some(&session_id),
            "scheduler daemon was not registered"
        );
    }
    let result = run_daemon(&tmux, &paths, &session_id);
    if let Err(error) = &result {
        append_log(
            &paths,
            &format!("scheduler_failed error={}", summarize_error(error)),
        );
        tmux.display_message_best_effort(
            &session_id,
            &format!("[tmux-real] scheduler stopped: {}", summarize_error(error)),
        );
    }
    complete_operation(result, clear_operation(&paths, true))
}

fn run_daemon(tmux: &TmuxClient, paths: &StatePaths, session_id: &str) -> Result<()> {
    loop {
        let next = {
            let locked = LockedState::open(paths)?;
            if !scheduler_is_active(&locked.state) {
                return Ok(());
            }
            locked
                .state
                .next_challenge_at
                .context("scheduler has no next challenge")?
        };

        tmux.verify_server()?;
        let session = Session {
            id: session_id.to_owned(),
            name: tmux.session_name(session_id)?,
        };

        if now_fixed() < next {
            thread::sleep(Duration::from_secs(1));
            continue;
        }

        let config = RuntimeConfig::load(tmux)?;
        ensure_session_allowed(&config, &session.id, &session.name)?;
        let deadline = {
            let mut locked = LockedState::open(paths)?;
            if !scheduler_is_active(&locked.state) {
                return Ok(());
            }
            let deadline = begin_challenge(&mut locked.state, &session, config.grace_seconds);
            locked.save()?;
            deadline
        };

        if let Err(error) = run_challenge(tmux, paths, &session, deadline, config.grace_seconds) {
            append_log(
                paths,
                &format!("gist_post_failed error={}", summarize_error(&error)),
            );
            tmux.display_message_best_effort(
                session_id,
                &format!("[tmux-real] error {}", summarize_error(&error)),
            );
        }

        let mut locked = LockedState::open(paths)?;
        if !scheduler_is_active(&locked.state) {
            return Ok(());
        }
        clear_challenge(&mut locked.state);
        locked.state.next_challenge_at = Some(next_challenge_at(&config));
        locked.save()?;
    }
}

fn run_challenge(
    tmux: &TmuxClient,
    paths: &StatePaths,
    session: &Session,
    deadline: DateTime<FixedOffset>,
    grace_seconds: u64,
) -> Result<()> {
    tmux.display_message_best_effort(
        &session.id,
        &format!(
            "[tmux-real] target={} grace={grace_seconds}s deadline={} timeout=post secret gist skip='tmux-real skip' stop='tmux-real stop'",
            sanitize_inline(&session.name),
            deadline.to_rfc3339()
        ),
    );
    append_log(
        paths,
        &format!("challenge_started deadline={}", deadline.to_rfc3339()),
    );
    let mut sent_thresholds = HashSet::new();

    loop {
        let now = now_fixed();
        let should_post = {
            let mut locked = LockedState::open(paths)?;
            let state = &mut locked.state;
            ensure!(
                owns_state(state),
                "another tmux-real process replaced this challenge"
            );
            // Check stop/skip and claim the deadline under the same lock.
            if state.stop_requested || state.skip_requested {
                return Ok(());
            }
            if now >= deadline {
                state.posting = true;
                locked.save()?;
                true
            } else {
                false
            }
        };

        if should_post {
            tmux.verify_server()?;
            // Apply the latest exclusions and redactions, including changes during the countdown.
            let fresh_config = RuntimeConfig::load(tmux)?;
            tmux.display_message_best_effort(
                &session.id,
                "[tmux-real] timeout reached; preparing secret gist...",
            );
            let url = capture_and_post(tmux, paths, &fresh_config, &session.id)?;
            append_log(paths, "gist_posted");
            tmux.display_message_best_effort(&session.id, &format!("[tmux-real] posted {url}"));
            return Ok(());
        }

        let sleep = (deadline - now).to_std().unwrap_or_default();
        let remaining = sleep.as_secs() + u64::from(sleep.subsec_nanos() > 0);
        let mut crossed_threshold = false;
        for threshold in START_THRESHOLDS {
            if remaining <= threshold && sent_thresholds.insert(threshold) {
                crossed_threshold = true;
            }
        }
        if crossed_threshold {
            tmux.display_message_best_effort(
                &session.id,
                &format!("[tmux-real] remaining={remaining}s skip='tmux-real skip' stop='tmux-real stop'"),
            );
        }
        thread::sleep(sleep.min(Duration::from_secs(1)));
    }
}

fn begin_challenge(
    state: &mut StateFile,
    session: &Session,
    grace_seconds: u64,
) -> DateTime<FixedOffset> {
    let started_at = now_fixed();
    let deadline = started_at + ChronoDuration::seconds(grace_seconds as i64);
    set_target(state, session);
    state.active_challenge = true;
    state.challenge_started_at = Some(started_at);
    state.challenge_deadline_at = Some(deadline);
    deadline
}

fn set_target(state: &mut StateFile, session: &Session) {
    state.target_session_id = Some(session.id.clone());
    state.target_session = Some(session.name.clone());
}

fn owns_state(state: &StateFile) -> bool {
    state.scheduler_pid.or(state.challenge_pid) == Some(std::process::id())
}

fn scheduler_is_active(state: &StateFile) -> bool {
    state.scheduler_running && state.scheduler_pid == Some(std::process::id())
}

fn is_busy(state: &StateFile) -> bool {
    state.scheduler_pid.is_some() || state.active_challenge
}

fn clear_challenge(state: &mut StateFile) {
    state.challenge_pid = None;
    state.active_challenge = false;
    state.posting = false;
    state.skip_requested = false;
    state.stop_requested = false;
    state.challenge_started_at = None;
    state.challenge_deadline_at = None;
}

fn clear_state(state: &mut StateFile) {
    clear_challenge(state);
    state.server_pid = None;
    state.owner_lock = false;
    state.scheduler_running = false;
    state.scheduler_pid = None;
    state.target_session = None;
    state.target_session_id = None;
    state.next_challenge_at = None;
}

fn clear_operation(paths: &StatePaths, scheduler: bool) -> Result<()> {
    let mut locked = LockedState::open(paths)?;
    let pid = if scheduler {
        locked.state.scheduler_pid
    } else {
        locked.state.challenge_pid
    };
    if pid == Some(std::process::id()) {
        clear_state(&mut locked.state);
        locked.save()?;
    }
    Ok(())
}

fn complete_operation(result: Result<()>, cleanup: Result<()>) -> Result<()> {
    match (result, cleanup) {
        (Err(error), Err(cleanup)) => {
            Err(error.context(format!("also failed to clear challenge state: {cleanup:#}")))
        }
        (Err(error), _) => Err(error),
        (Ok(()), cleanup) => cleanup,
    }
}

fn capture_and_post(
    tmux: &TmuxClient,
    paths: &StatePaths,
    config: &RuntimeConfig,
    session_id: &str,
) -> Result<String> {
    tmux.verify_server()?;
    let name = tmux.session_name(session_id)?;
    ensure_session_allowed(config, session_id, &name)?;

    let now = Local::now();
    let session = redact_metadata(&name, config);
    let host = redact_metadata(&hostname(tmux)?, config);
    let filename = gist::build_filename(now);
    let description = gist::build_description(&session, &host, now);
    let capture = build_capture_body(tmux, config, session_id, &session, &host)?;

    let temp_dir = tempdir().context("failed to create temp dir for gist file")?;
    let file_path = temp_dir.path().join(&filename);
    let mut file =
        fs::File::create(&file_path).context("failed to create temporary capture file")?;
    file.write_all(capture.as_bytes())
        .context("failed to write temporary capture file")?;
    file.flush()
        .context("failed to flush temporary capture file")?;
    drop(file);

    tmux.verify_server()?;
    ensure!(
        tmux.session_name(session_id)? == name,
        "target session changed during capture"
    );
    let gist_url = gist::create_secret_gist(&config.gh_path, &file_path, &description)?;
    record_post(paths, &gist_url, filename)
        .with_context(|| format!("posted {gist_url} but failed to record it"))?;
    Ok(gist_url)
}

fn record_post(paths: &StatePaths, gist_url: &str, filename: String) -> Result<()> {
    let mut locked = LockedState::open(paths)?;
    locked.state.last_gist_url = Some(gist_url.to_owned());
    locked.state.last_posted_filename = Some(filename);
    locked.save()
}

fn build_capture_body(
    tmux: &TmuxClient,
    config: &RuntimeConfig,
    session_id: &str,
    session_name: &str,
    host: &str,
) -> Result<String> {
    let mut body = format!(
        "=== tmux-real capture ===\nsession: {session_name}\ncaptured_at: {}\nhost: {host}\n\n",
        Local::now().to_rfc3339()
    );

    let mut pane_count = 0;
    for window in tmux.list_windows(session_id)? {
        if config.exclude_windows.contains(&window.index) {
            continue;
        }
        let name = tmux.window_name(session_id, &window.id)?;
        let mut window_started = false;
        for pane in tmux.list_panes(session_id, &window.id)? {
            if config.exclude_panes.contains(&pane.id) {
                continue;
            }
            if !window_started {
                body.push_str(&format!(
                    "--- window {} name={} ---\n",
                    window.index,
                    redact_metadata(&name, config)
                ));
                window_started = true;
            }
            let title = tmux.pane_title(session_id, &window.id, &pane.id)?;
            let raw = tmux.capture_pane(session_id, &window.id, &pane.id)?;
            body.push_str(&format!(
                "--- pane {} active={} title={} ---\n",
                pane.id,
                pane.active,
                redact_metadata(&title, config)
            ));
            let redacted = redact_capture(normalize_capture(&raw), &config.redact_patterns);
            body.push_str(&redacted);
            if !redacted.ends_with('\n') {
                body.push('\n');
            }
            body.push('\n');
            pane_count += 1;
        }
    }

    ensure!(pane_count > 0, "no eligible panes to capture");
    Ok(body)
}

fn find_gh(config: &RuntimeConfig) -> Result<()> {
    which(&config.gh_path).with_context(|| format!("gh binary not found: {}", config.gh_path))?;
    Ok(())
}

fn ensure_gh_ready(config: &RuntimeConfig) -> Result<()> {
    find_gh(config)?;
    let output = Command::new(&config.gh_path)
        .args(["auth", "status"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .with_context(|| format!("failed to execute gh binary: {}", config.gh_path))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("gh auth status failed: {}", stderr.trim());
    }
    Ok(())
}

fn ensure_session_allowed(config: &RuntimeConfig, id: &str, name: &str) -> Result<()> {
    // A session can be named like the ID of another one, so either match excludes it.
    ensure!(
        !config.exclude_sessions.contains(name) && !config.exclude_sessions.contains(id),
        "session is excluded from capture: {name}"
    );
    Ok(())
}

fn spawn_daemon(tmux: &TmuxClient, session_id: &str, owner_lock: fs::File) -> Result<Child> {
    let current_exe = env::current_exe().context("failed to resolve current executable")?;
    let mut command = Command::new(current_exe);
    command
        .arg("__daemon")
        .arg(format!("--socket-path={}", tmux.socket_path()))
        .arg(format!("--server-pid={}", tmux.server_pid()))
        .arg(format!("--target-session={session_id}"))
        // The daemon keeps its standard input, and so the lock, until it exits.
        // Programs that it runs through Command::output do not inherit that input.
        .stdin(owner_lock)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    detach_from_terminal(&mut command);
    command.spawn().context("failed to spawn tmux-real daemon")
}

/// Starts the command in its own session so that signals for the calling pane do not reach it.
#[cfg(unix)]
fn detach_from_terminal(command: &mut Command) {
    use std::os::unix::process::CommandExt;

    // SAFETY: setsid is async-signal-safe and the closure does not allocate.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

fn next_challenge_at(config: &RuntimeConfig) -> DateTime<FixedOffset> {
    let mut rng = rand::rng();
    // Configuration validates the combined range before it can reach this calculation.
    let jitter_seconds = (config.jitter_minutes as i64) * 60;
    let base_seconds = (config.interval_minutes as i64) * 60;
    let offset = rng.random_range(-jitter_seconds..=jitter_seconds);
    now_fixed() + ChronoDuration::seconds((base_seconds + offset).max(1))
}

fn format_optional_time(value: Option<&DateTime<FixedOffset>>) -> String {
    value
        .map(DateTime::<FixedOffset>::to_rfc3339)
        .unwrap_or_else(|| "none".to_owned())
}

fn now_fixed() -> DateTime<FixedOffset> {
    Local::now().fixed_offset()
}

fn hostname(tmux: &TmuxClient) -> Result<String> {
    if let Ok(hostname) = env::var("HOSTNAME") {
        if !hostname.trim().is_empty() {
            return Ok(hostname);
        }
    }

    tmux.host()
}

fn normalize_capture(raw: &str) -> String {
    raw.lines()
        .map(|line| {
            // The escape stripper drops tabs, which would merge the words around them.
            let fields: Vec<_> = line
                .split('\t')
                .map(strip_ansi_escapes::strip_str)
                .collect();
            // Joined rows keep trailing cells that carry no text.
            fields.join("\t").trim_end_matches(' ').to_owned() + "\n"
        })
        .collect()
}

fn redact_capture(mut capture: String, patterns: &[regex::Regex]) -> String {
    for pattern in patterns {
        capture = pattern.replace_all(&capture, "[REDACTED]").into_owned();
    }
    capture
}

fn redact_metadata(value: &str, config: &RuntimeConfig) -> String {
    let stripped = strip_ansi_escapes::strip(value.as_bytes());
    let stripped = String::from_utf8_lossy(&stripped);
    sanitize_inline(&redact_capture(
        stripped.into_owned(),
        &config.redact_patterns,
    ))
}

fn sanitize_inline(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn summarize_error(err: &anyhow::Error) -> String {
    sanitize_inline(&format!("{err:#}"))
}

fn append_log(paths: &StatePaths, message: &str) {
    if let Err(error) = state::log_event(paths, &format!("{} {message}", now_fixed().to_rfc3339()))
    {
        eprintln!("{error:#}");
    }
}

fn normalize_stale_state(state: &mut StateFile, paths: &StatePaths, server_pid: u32) {
    let pid = state.scheduler_pid.or(state.challenge_pid);
    // The recorded PID can belong to an unrelated process once its owner or tmux server is gone.
    // State from older versions without these fields is judged by the PID alone.
    if state.server_pid.is_some_and(|pid| pid != server_pid)
        || pid.is_some_and(|pid| !pid_is_alive(pid))
        || (state.owner_lock && state::owner_has_exited(paths))
        || (pid.is_none() && (state.scheduler_running || state.active_challenge))
    {
        clear_state(state);
    }
}

#[cfg(unix)]
fn pid_is_alive(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(unix))]
fn pid_is_alive(_pid: u32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use anyhow::anyhow;
    use regex::Regex;

    use super::{
        normalize_capture, normalize_stale_state, redact_capture, sanitize_inline, summarize_error,
    };
    use crate::state::{lock_owner, StateFile, StatePaths};

    #[test]
    fn stale_state_is_bound_to_the_tmux_server() {
        let running = |server_pid| StateFile {
            server_pid,
            scheduler_running: true,
            scheduler_pid: Some(std::process::id()),
            last_gist_url: Some("url".to_owned()),
            ..StateFile::default()
        };
        let (_dir, paths) = temporary_paths();
        for (recorded, survives) in [(Some(7), true), (None, true), (Some(8), false)] {
            let mut state = running(recorded);
            normalize_stale_state(&mut state, &paths, 7);
            assert_eq!(state.scheduler_running, survives, "{recorded:?}");
            assert_eq!(state.scheduler_pid.is_some(), survives, "{recorded:?}");
            assert!(state.last_gist_url.is_some());
        }
    }

    #[test]
    fn stale_state_is_bound_to_the_owner_lock() {
        let (_dir, paths) = temporary_paths();
        let survives = |owner_lock| {
            // This live test process stands in for a program that reused the PID.
            let mut state = StateFile {
                server_pid: Some(7),
                active_challenge: true,
                challenge_pid: Some(std::process::id()),
                owner_lock,
                ..StateFile::default()
            };
            normalize_stale_state(&mut state, &paths, 7);
            state.active_challenge
        };
        assert!(survives(true), "a missing lock file proves nothing");
        let former = lock_owner(&paths).unwrap();
        assert!(survives(true));
        // A new owner does not wait for a former one that is still exiting.
        let owner = lock_owner(&paths).unwrap();
        drop(former);
        assert!(survives(true));
        drop(owner);
        assert!(!survives(true));
        assert!(survives(false), "older versions did not hold the lock");
    }

    fn temporary_paths() -> (tempfile::TempDir, StatePaths) {
        let dir = tempfile::tempdir().unwrap();
        let path = |name| dir.path().join(name);
        let paths = StatePaths {
            state_path: path("json"),
            lock_path: path("lock"),
            owner_path: path("owner"),
            log_path: path("log"),
        };
        (dir, paths)
    }

    #[test]
    fn normalize_capture_keeps_tabs_and_drops_trailing_blanks() {
        assert_eq!(normalize_capture("a\tb  \n\nc "), "a\tb\n\nc\n");
    }

    #[test]
    fn normalize_capture_strips_ansi_and_crlf() {
        let normalized = normalize_capture("\u{1b}[31mred\u{1b}[0m\r\nnext\r");
        assert_eq!(normalized, "red\nnext\n");
    }

    #[test]
    fn redact_capture_replaces_all_matches() {
        let patterns = vec![Regex::new("secret[0-9]+").expect("regex should compile")];
        let redacted = redact_capture("token=secret123".to_owned(), &patterns);
        assert_eq!(redacted, "token=[REDACTED]");
    }

    #[test]
    fn sanitize_inline_flattens_control_whitespace() {
        assert_eq!(sanitize_inline("a\tb\nc"), "a b c");
    }

    #[test]
    fn summarize_error_keeps_single_line() {
        let err = anyhow!("line1\nline2");
        assert_eq!(summarize_error(&err), "line1 line2");
    }
}
