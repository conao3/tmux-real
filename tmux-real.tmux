#!/usr/bin/env bash

set -euo pipefail

tmux_command() {
  if [[ ${TMUX-} == *,*,* ]]; then
    local socket_and_pid="${TMUX%,*}"
    tmux -S "${socket_and_pid%,*}" "$@"
  else
    tmux "$@"
  fi
}

set_default() {
  local name="$1"
  local value="$2"

  local current
  current=$(tmux_command show-option -gqv "$name")
  if [ -z "$current" ]; then
    tmux_command set-option -gq "$name" "$value"
  fi
}

set_default "@tmux-real-interval-minutes" "60"
set_default "@tmux-real-jitter-minutes" "15"
set_default "@tmux-real-grace-seconds" "120"
set_default "@tmux-real-gh-path" "gh"
set_default "@tmux-real-redact-patterns" ""
set_default "@tmux-real-exclude-sessions" ""
set_default "@tmux-real-exclude-windows" ""
set_default "@tmux-real-exclude-panes" ""

