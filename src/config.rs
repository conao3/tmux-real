use std::collections::HashSet;

use anyhow::{bail, ensure, Context, Result};
use regex::{Regex, RegexBuilder};

use crate::tmux::TmuxClient;

pub const OPTION_INTERVAL_MINUTES: &str = "@tmux-real-interval-minutes";
pub const OPTION_JITTER_MINUTES: &str = "@tmux-real-jitter-minutes";
pub const OPTION_GRACE_SECONDS: &str = "@tmux-real-grace-seconds";
pub const OPTION_GH_PATH: &str = "@tmux-real-gh-path";
pub const OPTION_REDACT_PATTERNS: &str = "@tmux-real-redact-patterns";
pub const OPTION_EXCLUDE_SESSIONS: &str = "@tmux-real-exclude-sessions";
pub const OPTION_EXCLUDE_WINDOWS: &str = "@tmux-real-exclude-windows";
pub const OPTION_EXCLUDE_PANES: &str = "@tmux-real-exclude-panes";

const DEFAULT_INTERVAL_MINUTES: &str = "60";
const DEFAULT_JITTER_MINUTES: &str = "15";
const DEFAULT_GRACE_SECONDS: &str = "120";
const DEFAULT_GH_PATH: &str = "gh";
const MAX_DELAY_SECONDS: u64 = 100 * 366 * 24 * 60 * 60;

#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    pub interval_minutes: u64,
    pub jitter_minutes: u64,
    pub grace_seconds: u64,
    pub gh_path: String,
    pub redact_patterns: Vec<Regex>,
    pub exclude_sessions: HashSet<String>,
    pub exclude_windows: HashSet<String>,
    pub exclude_panes: HashSet<String>,
}

pub fn ensure_defaults(tmux: &TmuxClient) -> Result<()> {
    tmux.set_global_option_if_empty(OPTION_INTERVAL_MINUTES, DEFAULT_INTERVAL_MINUTES)?;
    tmux.set_global_option_if_empty(OPTION_JITTER_MINUTES, DEFAULT_JITTER_MINUTES)?;
    tmux.set_global_option_if_empty(OPTION_GRACE_SECONDS, DEFAULT_GRACE_SECONDS)?;
    tmux.set_global_option_if_empty(OPTION_GH_PATH, DEFAULT_GH_PATH)?;
    tmux.set_global_option_if_empty(OPTION_REDACT_PATTERNS, "")?;
    tmux.set_global_option_if_empty(OPTION_EXCLUDE_SESSIONS, "")?;
    tmux.set_global_option_if_empty(OPTION_EXCLUDE_WINDOWS, "")?;
    tmux.set_global_option_if_empty(OPTION_EXCLUDE_PANES, "")?;
    Ok(())
}

impl RuntimeConfig {
    pub fn load(tmux: &TmuxClient) -> Result<Self> {
        let [interval, jitter, grace, gh_path, redact, sessions, windows, panes] = tmux
            .global_options_or_default([
                (OPTION_INTERVAL_MINUTES, DEFAULT_INTERVAL_MINUTES),
                (OPTION_JITTER_MINUTES, DEFAULT_JITTER_MINUTES),
                (OPTION_GRACE_SECONDS, DEFAULT_GRACE_SECONDS),
                (OPTION_GH_PATH, DEFAULT_GH_PATH),
                (OPTION_REDACT_PATTERNS, ""),
                (OPTION_EXCLUDE_SESSIONS, ""),
                (OPTION_EXCLUDE_WINDOWS, ""),
                (OPTION_EXCLUDE_PANES, ""),
            ])?;
        let interval_minutes = parse_u64(interval, OPTION_INTERVAL_MINUTES)?;
        let jitter_minutes = parse_u64(jitter, OPTION_JITTER_MINUTES)?;
        let grace_seconds = parse_u64(grace, OPTION_GRACE_SECONDS)?;
        validate_timing(interval_minutes, jitter_minutes, grace_seconds)?;
        let redact_patterns = compile_patterns(&redact)?;
        let exclude_sessions = parse_csv_set(&sessions);
        let exclude_windows = parse_window_indexes(&windows)?;
        let exclude_panes = parse_pane_ids(&panes)?;

        Ok(Self {
            interval_minutes,
            jitter_minutes,
            grace_seconds,
            gh_path,
            redact_patterns,
            exclude_sessions,
            exclude_windows,
            exclude_panes,
        })
    }
}

fn validate_timing(interval: u64, jitter: u64, grace: u64) -> Result<()> {
    ensure!(
        interval
            .checked_add(jitter)
            .is_some_and(|minutes| minutes <= MAX_DELAY_SECONDS / 60),
        "{OPTION_INTERVAL_MINUTES} plus {OPTION_JITTER_MINUTES} must be at most {} minutes",
        MAX_DELAY_SECONDS / 60
    );
    ensure!(
        grace <= MAX_DELAY_SECONDS,
        "{OPTION_GRACE_SECONDS} must be at most {MAX_DELAY_SECONDS} seconds"
    );
    Ok(())
}

fn parse_u64(raw: String, option: &str) -> Result<u64> {
    raw.trim()
        .parse::<u64>()
        .with_context(|| format!("failed to parse {option} as u64: {raw}"))
}

fn compile_patterns(raw: &str) -> Result<Vec<Regex>> {
    raw.split("||")
        .filter(|part| !part.trim().is_empty())
        .map(|pattern| {
            // Without multi-line mode, ^ and $ would silently miss every row inside a capture.
            RegexBuilder::new(pattern)
                .multi_line(true)
                .build()
                .with_context(|| format!("invalid redact regex: {pattern}"))
        })
        .collect()
}

fn parse_csv_set(raw: &str) -> HashSet<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

// A malformed entry can never match, which would silently upload what it was meant to exclude.
fn parse_window_indexes(raw: &str) -> Result<HashSet<String>> {
    parse_csv_set(raw)
        .into_iter()
        .map(|entry| match parse_number(&entry) {
            Some(index) => Ok(index.to_string()),
            None => bail!("{OPTION_EXCLUDE_WINDOWS} must list window indexes such as 0: {entry}"),
        })
        .collect()
}

fn parse_pane_ids(raw: &str) -> Result<HashSet<String>> {
    parse_csv_set(raw)
        .into_iter()
        .map(
            |entry| match entry.strip_prefix('%').and_then(parse_number) {
                Some(id) => Ok(format!("%{id}")),
                None => bail!("{OPTION_EXCLUDE_PANES} must list pane IDs such as %2: {entry}"),
            },
        )
        .collect()
}

fn parse_number(raw: &str) -> Option<u32> {
    raw.bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| raw.parse().ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::{
        compile_patterns, parse_csv_set, parse_pane_ids, parse_window_indexes, validate_timing,
    };

    #[test]
    fn exclusions_accept_only_matchable_entries() {
        let windows = parse_window_indexes("0, 02,").unwrap();
        assert_eq!(windows, ["0", "2"].map(String::from).into());
        let panes = parse_pane_ids("%1, %08").unwrap();
        assert_eq!(panes, ["%1", "%8"].map(String::from).into());
        for raw in ["secrets", "%1", "@1", "+1", "-1", "0 1"] {
            assert!(parse_window_indexes(raw).is_err(), "{raw}");
        }
        for raw in ["1", "%", "%x", "%+1", "%1 %2"] {
            assert!(parse_pane_ids(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn rejects_timing_overflows() {
        assert!(validate_timing(u64::MAX, 1, 0).is_err());
        assert!(validate_timing(1, 0, u64::MAX).is_err());
        assert!(validate_timing(0, 0, 0).is_ok());
    }

    #[test]
    fn parse_csv_set_ignores_empty_segments() {
        let parsed = parse_csv_set("a, b,,c");
        assert!(parsed.contains("a"));
        assert!(parsed.contains("b"));
        assert!(parsed.contains("c"));
        assert_eq!(parsed.len(), 3);
    }

    #[test]
    fn compile_patterns_supports_multiple_regexes() {
        let patterns = compile_patterns("foo||bar[0-9]+").expect("patterns should compile");
        assert_eq!(patterns.len(), 2);
        assert!(patterns[0].is_match("foo"));
        assert!(patterns[1].is_match("bar12"));
    }
}
