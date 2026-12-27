<p align="center"><img src="docs/assets/banner.png" alt="tmux-real: Posts your tmux panes to a private gist when you miss a challenge" width="880"></p>
<p align="center"><strong>Posts your tmux panes to a private gist when you miss a challenge</strong></p>
<p align="center"><a href="LICENSE"><img src="https://img.shields.io/github/license/conao3/tmux-real" alt="License"></a> <a href="https://github.com/conao3/tmux-real/stargazers"><img src="https://img.shields.io/github/stars/conao3/tmux-real?style=flat" alt="GitHub stars"></a></p>
<p align="center"><a href="#quick-start">Quick Start</a> | <a href="#commands">Commands</a> | <a href="#configuration">Configuration</a> | <a href="#origins">Origins</a> | <a href="docs/configuration.md">Docs</a></p>

# tmux-real

`tmux-real` brings a BeReal-style countdown challenge to your terminal: it periodically warns your active tmux session, and if you do not skip before the grace period ends, it captures the current viewport of every non-excluded pane and posts it to a secret GitHub Gist.

Secret GitHub gists are unlisted and readable by anyone with the URL. Configure exclusions and redaction patterns before starting the scheduler, and keep sensitive material out of the target session.

## Quick Start

Requires tmux 3.4+, an authenticated [GitHub CLI](https://cli.github.com/) (`gh`), and Rust 1.88+ for Cargo installs.

```sh
cargo install tmux-real
tmux-real init
tmux-real start
```

Or run directly with Nix:

```sh
nix run github:conao3/tmux-real -- init
nix run github:conao3/tmux-real -- start
```

Inside a tmux pane, run a single challenge immediately and inspect state:

```sh
tmux-real once
tmux-real status
# Skip before the countdown expires to cancel the upload:
tmux-real skip
```

Optional TPM plugin setup (loads option defaults; no key bindings are added):

```tmux
set -g @plugin 'conao3/tmux-real'
run '~/.tmux/plugins/tpm/tpm'
```

## Commands

| Command | Description |
|---|---|
| `tmux-real init` | Initialize default global options for the current tmux server |
| `tmux-real check` | Validate options and confirm the `gh` executable exists (no network or state writes) |
| `tmux-real start` | Start the background scheduler for the calling pane's session |
| `tmux-real once` | Trigger a single countdown challenge immediately |
| `tmux-real skip` | Cancel the active challenge without stopping the scheduler |
| `tmux-real stop` | Stop the scheduler |
| `tmux-real post-now` | Capture and post the current session immediately |
| `tmux-real status` | Show scheduler and session state |

Run `tmux-real --help` for full usage details.

## Configuration

Set tmux global user options in `~/.tmux.conf`:

```tmux
set -g @tmux-real-interval-minutes 30
set -g @tmux-real-grace-seconds 90
set -g @tmux-real-redact-patterns 'ghp_[A-Za-z0-9]+||AIza[0-9A-Za-z_-]+'
set -g @tmux-real-exclude-sessions 'secrets'
```

Supported options: `@tmux-real-interval-minutes`, `@tmux-real-jitter-minutes`, `@tmux-real-grace-seconds`, `@tmux-real-gh-path`, `@tmux-real-redact-patterns`, `@tmux-real-exclude-sessions`, `@tmux-real-exclude-windows`, and `@tmux-real-exclude-panes`.

See [docs/configuration.md](docs/configuration.md) for exclusion syntax, regex redaction semantics, timing bounds, XDG state/log paths, and the release workflow.

## Origins

`tmux-real` is inspired by these posts:

> 「通知が来たら2分以内に今開いてるファイル内容を送信しないといけない VimReal たぶん流行る。(流行らない)」
>
> [mattn](https://x.com/mattn_jp/status/2050010226158600678)

> 「git real作ったんですけどこれ本当に流行るんですか。。。？」
>
> [watany](https://x.com/_watany/status/2050064694770339920), [gitreal](https://github.com/watany-dev/gitreal)

## Development

```sh
nix develop
cargo test
cargo fmt --check
cargo clippy --all-targets -- -D warnings
```

Integration tests use isolated tmux sockets and a fake `gh` binary; they do not contact GitHub or touch your active tmux server.

## License

Apache-2.0. See [LICENSE](LICENSE).
