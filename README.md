<p align="center"><img src="docs/assets/banner.png" alt="tmux-real: Posts your tmux panes to a private gist when you miss a challenge" width="880"></p>
<p align="center"><strong>Posts your tmux panes to a private gist when you miss a challenge</strong></p>
<p align="center"><a href="LICENSE"><img src="https://img.shields.io/github/license/conao3/tmux-real" alt="License"></a> <a href="https://github.com/conao3/tmux-real/stargazers"><img src="https://img.shields.io/github/stars/conao3/tmux-real?style=flat" alt="GitHub stars"></a></p>
<p align="center"><a href="#install">Install</a> | <a href="#commands">Commands</a> | <a href="#configuration">Configuration</a> | <a href="#origins">Origins</a></p>
<h1>tmux-real</h1>

`tmux-real` is a tmux parody tool that periodically challenges a session: skip it in time, or the current viewport of every pane in the target session gets posted to a secret GitHub Gist.

The CLI is written in Rust. The tmux side is a thin TPM-compatible entrypoint plus tmux global user options.

Secret GitHub gists are unlisted, not access-controlled. Anyone with the URL can read the capture. Set exclusions and redaction before starting the scheduler, and keep sensitive material out of the target session.

## Development

Enter the development shell:

```sh
nix develop
```

Build:

```sh
cargo build
```

Run tests and lint:

```sh
cargo test
cargo fmt --check
cargo clippy --all-targets -- -D warnings
```

The integration tests use isolated tmux sockets and a local fake GitHub CLI. They do not contact GitHub or use your active tmux server.

## Install

`tmux-real` needs tmux 3.4 or newer to show its warnings, an authenticated [GitHub CLI](https://cli.github.com/), and Rust 1.88 or newer when installed with Cargo.

Install from crates.io:

```sh
cargo install tmux-real
```

Run it directly from GitHub with Nix:

```sh
nix run github:conao3/tmux-real
nix run github:conao3/tmux-real -- init
nix run github:conao3/tmux-real -- start
```

For local development, install from the current checkout instead:

```sh
cargo install --path .
```

If you want TPM to load the option defaults, add this repository as a tmux plugin:

```tmux
set -g @plugin 'conao3/tmux-real'
run '~/.tmux/plugins/tpm/tpm'
```

No default key bindings are installed. Run the CLI directly from a tmux pane or add your own bindings.

## Commands

Initialize defaults for the current tmux server:

```sh
tmux-real init
```

Validate the current server's options and check that the configured GitHub CLI executable exists:

```sh
tmux-real check
```

This does not run the GitHub CLI, check authentication, capture panes, or write state.

Start the scheduler for the session that created the calling pane:

```sh
tmux-real start
```

Run a single challenge immediately:

```sh
tmux-real once
```

Skip the active challenge without stopping the scheduler:

```sh
tmux-real skip
```

Stop the scheduler:

```sh
tmux-real stop
```

Post the current session immediately:

```sh
tmux-real post-now
```

Inspect state:

```sh
tmux-real status
```

`tmux-real --help` describes every command, and `tmux-real --version` prints the installed version.

Session-specific commands must run inside a tmux pane. The scheduler follows the same session through renames, but stops if the session or tmux server is replaced. It keeps running when the pane that started it closes. Skip or stop before posting begins to prevent the current upload; stopping after posting begins only prevents future challenges.

## Configuration

Configuration is stored in tmux global user options:

- `@tmux-real-interval-minutes`
- `@tmux-real-jitter-minutes`
- `@tmux-real-grace-seconds`
- `@tmux-real-gh-path`
- `@tmux-real-redact-patterns`
- `@tmux-real-exclude-sessions`
- `@tmux-real-exclude-windows`
- `@tmux-real-exclude-panes`

Example:

```tmux
set -g @tmux-real-interval-minutes 30
set -g @tmux-real-grace-seconds 90
set -g @tmux-real-redact-patterns 'ghp_[A-Za-z0-9]+||AIza[0-9A-Za-z_-]+'
```

List exclusions are comma-separated: session names or IDs such as `$1`, window indexes such as `0`, and pane IDs such as `%2`, respectively. Window or pane entries in any other form are rejected. Spaces around an entry are ignored, so exclude a session whose name contains a comma or starts or ends with a space by its ID. `tmux list-sessions -F '#{session_id} #{session_name}'` prints the IDs, which change when the tmux server restarts; quote them in single quotes in `tmux.conf`. Redaction is configured with Rust regular expressions separated by `||` and applies to pane text and uploaded metadata (session, host, window and pane names). `^` and `$` match at the start and end of every row; use `\A` and `\z` for the whole text. Whitespace in a pattern is significant, so write `||` without surrounding spaces. Rows that tmux wraps at the pane edge are joined before redaction; line breaks drawn by an application remain. The tmux socket path is not uploaded, and no gist is created if every pane is excluded. The scheduler reads the current exclusions and redaction rules again when the countdown expires. An invalid value at the start of a challenge stops the scheduler, which reports the reason in the session.

Timing values must be nonnegative integers. Interval plus jitter and the grace period are each limited to 36,600 days to prevent overflow. A jittered interval shorter than one second is rounded up to one second.

## State

State and logs for each tmux server are stored in `$XDG_STATE_HOME/tmux-real`, or `~/.local/state/tmux-real` when `XDG_STATE_HOME` is unset or not absolute. Logs record events and errors, not pane contents.

## Origins

`tmux-real` is directly inspired by these posts:

> 「通知が来たら2分以内に今開いてるファイル内容を送信しないといけない VimReal たぶん流行る。(流行らない)」
>
> [mattn](https://x.com/mattn_jp/status/2050010226158600678)

> 「git real作ったんですけどこれ本当に流行るんですか。。。？」
>
> [watany](https://x.com/_watany/status/2050064694770339920), [gitreal](https://github.com/watany-dev/gitreal)

## Release

Register `conao3/tmux-real` and `release.yml` as a trusted publisher on crates.io without an environment.
From the repository root, run:

```sh
gh workflow run release.yml --ref master -f version_bump=patch
```

Choose `patch`, `minor`, or `major`. The workflow verifies the package, pushes the
version commit and tag together, publishes to crates.io via OIDC, and creates a GitHub Release.
