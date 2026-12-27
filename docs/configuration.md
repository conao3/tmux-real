# Configuration and Operations

## tmux Global User Options

Configure `tmux-real` with tmux global user options (`set -g ...`):

| Option | Purpose |
|---|---|
| `@tmux-real-interval-minutes` | Base interval between challenges in minutes |
| `@tmux-real-jitter-minutes` | Random jitter added to the interval in minutes |
| `@tmux-real-grace-seconds` | Countdown window to skip before posting in seconds |
| `@tmux-real-gh-path` | Path to the `gh` executable |
| `@tmux-real-redact-patterns` | Rust regex patterns separated by `||` |
| `@tmux-real-exclude-sessions` | Comma-separated session names or IDs (`$1`) |
| `@tmux-real-exclude-windows` | Comma-separated window indexes (`0`) |
| `@tmux-real-exclude-panes` | Comma-separated pane IDs (`%2`) |

Example in `~/.tmux.conf`:

```tmux
set -g @tmux-real-interval-minutes 30
set -g @tmux-real-grace-seconds 90
set -g @tmux-real-redact-patterns 'ghp_[A-Za-z0-9]+||AIza[0-9A-Za-z_-]+'
```

## Exclusions, Redaction, and Timing

- **Exclusions**: List entries are comma-separated (`$1` for session IDs, `0` for window indexes, `%2` for pane IDs). Window or pane entries in any other form are rejected. Surrounding whitespace is ignored, so exclude a session whose name contains a comma or leading/trailing spaces by its ID (`tmux list-sessions -F '#{session_id} #{session_name}'`; quote IDs in single quotes in `tmux.conf`).
- **Redaction**: Patterns are Rust regular expressions separated by `||` (no surrounding spaces, as whitespace is significant) and apply to both pane text and uploaded metadata (session, host, window, and pane names). `^` and `$` match row boundaries; use `\A` and `\z` for the full text. Lines wrapped by tmux at the pane edge are joined before redaction while application-drawn line breaks remain.
- **Safety**: The tmux socket path is never uploaded, and no gist is created if every pane is excluded. The scheduler re-reads exclusions and redaction rules when the countdown expires. Invalid values stop the scheduler and report the reason in the session.
- **Timing**: Timing values must be nonnegative integers. Interval plus jitter and the grace period are each capped at 36,600 days to prevent overflow. A jittered interval shorter than one second rounds up to one second.
- **Session lifecycle**: Session-specific commands must run inside a tmux pane. The scheduler follows the same session through renames, continues if the starting pane closes, and stops if the session or tmux server is replaced. Skipping or stopping before posting begins prevents the current upload; stopping after posting begins only prevents future challenges.

## State and Logs

State and logs for each tmux server live in `$XDG_STATE_HOME/tmux-real` (or `~/.local/state/tmux-real` when `XDG_STATE_HOME` is unset or not absolute). Logs record events and errors, never pane contents.

## Release

Register `conao3/tmux-real` and `release.yml` as a trusted publisher on crates.io without an environment, then run from the repository root:

```sh
gh workflow run release.yml --ref master -f version_bump=patch
```

Choose `patch`, `minor`, or `major`. The workflow verifies the package, pushes the version commit and tag together, publishes to crates.io via OIDC, and creates a GitHub Release.
