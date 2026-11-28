<p align="center"><img src="docs/assets/banner.png" alt="tmux-real: Posts your tmux panes to a private gist when you miss a challenge" width="880"></p>
<p align="center"><strong>Posts your tmux panes to a private gist when you miss a challenge</strong></p>
<p align="center"><a href="LICENSE"><img src="https://img.shields.io/github/license/conao3/tmux-real" alt="License"></a> <a href="https://github.com/conao3/tmux-real/stargazers"><img src="https://img.shields.io/github/stars/conao3/tmux-real?style=flat" alt="GitHub stars"></a></p>
<p align="center"><a href="#install">Install</a> | <a href="#commands">Commands</a> | <a href="#configuration">Configuration</a> | <a href="#origins">Origins</a></p>
<h1>tmux-real</h1>

`tmux-real` is a tmux parody tool that periodically challenges a session: skip it in time, or the current viewport of every pane in the target session gets posted to a secret GitHub Gist.

The CLI is written in Rust. The tmux side is a thin TPM-compatible entrypoint plus tmux global user options.

An actual `tmux-real` post: <https://gist.github.com/conao3/cc3668de9a4435862aaa8242775da0ab> (posts are created as private gists; if you want one to be public, change its visibility yourself)

## Development

Enter the development shell:

```sh
nix develop
```

Build:

```sh
cargo build
```

Run tests:

```sh
cargo test
```

## Install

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

Start the scheduler for the current session:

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

## Origins

`tmux-real` is directly inspired by these posts:

> 「通知が来たら2分以内に今開いてるファイル内容を送信しないといけない VimReal たぶん流行る。(流行らない)」
>
> — [mattn](https://x.com/mattn_jp/status/2050010226158600678)

> 「git real作ったんですけどこれ本当に流行るんですか。。。？」
>
> — [watany](https://x.com/_watany/status/2050064694770339920), [gitreal](https://github.com/watany-dev/gitreal)
