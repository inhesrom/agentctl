#!/usr/bin/env bash
# Try `agentctl tui` against throwaway homes. Real logins are never touched.
#
#   scripts/tui-sandbox.sh [--setup-only] [DIR]
#
# Builds agentctl, creates (or reuses) a sandbox in DIR (default: a new temp dir) and opens the
# TUI with every home pointed into it:
#   - fake `claude`, `codex` and `pi` executables: their sign-in asks "sign in as:" and writes a
#     fake login (agentctl's AGENTCTL_FAKE_HARNESS stand-in); a session prints which home and
#     credential it got
#   - one live login per tool (alice@example.com), not saved yet
#   - a Paseo config.json and a fake `paseo` CLI that logs `paseo daemon reload` calls
#   - AGENTCTL_OFFLINE=1, HOME inside the sandbox
#
# To run CLI commands against the same sandbox in another shell:  source DIR/env.sh
set -euo pipefail

setup_only=0
if [ "${1:-}" = "--setup-only" ]; then
  setup_only=1
  shift
fi

# rustup and cargo keep their state under the real home directory. Find it from the user database,
# not $HOME, which points into a sandbox once its env.sh has been sourced.
real_home="$(eval echo "~$(id -un)")"
export RUSTUP_HOME="${RUSTUP_HOME:-$real_home/.rustup}"
export CARGO_HOME="${CARGO_HOME:-$real_home/.cargo}"

root="$(cd "$(dirname "$0")/.." && pwd)"
(cd "$root" && cargo build --quiet)
bin="$root/target/debug/agentctl"

dir="${1:-}"
if [ -z "$dir" ]; then
  dir="$(mktemp -d "${TMPDIR:-/tmp}/agentctl-sandbox.XXXXXX")"
fi
mkdir -p "$dir"
dir="$(cd "$dir" && pwd)"

if [ ! -f "$dir/env.sh" ]; then
  mkdir -p "$dir/home" "$dir/claude" "$dir/codex" "$dir/pi" "$dir/paseo" "$dir/bin"

  for tool in claude codex pi; do
    case "$tool" in
      claude) home_var=CLAUDE_CONFIG_DIR ;;
      codex) home_var=CODEX_HOME ;;
      pi) home_var=PI_CODING_AGENT_DIR ;;
    esac
    cat >"$dir/bin/$tool" <<EOF
#!/bin/sh
# Fake \`$tool\` for the agentctl TUI sandbox.
case "\$1" in
  auth|login)
    echo "Fake $tool sign-in (nothing leaves this machine)."
    printf 'Sign in as (any name, e.g. bob; empty cancels): '
    read -r who || who=""
    if [ -z "\$who" ]; then echo "sign-in cancelled"; exit 1; fi
    AGENTCTL_FAKE_HARNESS=$tool AGENTCTL_FAKE_WHO="\$who" exec "$bin" "\$@"
    ;;
  *)
    echo "Fake $tool session"
    echo "  args: \$*"
    echo "  home: \$$home_var"
    if [ "$tool" = pi ]; then
      grep -o '"email": *"[^"]*"' "\$$home_var/auth.json" 2>/dev/null | sed 's/^/  /' || true
    else
      "$bin" __probe $tool | sed 's/^/  /'
    fi
    ;;
esac
EOF
    chmod +x "$dir/bin/$tool"
  done

  cat >"$dir/bin/paseo" <<EOF
#!/bin/sh
# Fake \`paseo\` CLI: logs calls such as \`paseo daemon reload\`.
echo "\$(date '+%H:%M:%S') paseo \$*" >>"$dir/paseo/calls.log"
EOF
  chmod +x "$dir/bin/paseo"
  echo '{}' >"$dir/paseo/config.json"

  cat >"$dir/env.sh" <<EOF
# agentctl TUI sandbox: source this to point agentctl at $dir
export AGENTCTL_HOME="$dir/store"
export CLAUDE_CONFIG_DIR="$dir/claude"
export CODEX_HOME="$dir/codex"
export PI_CODING_AGENT_DIR="$dir/pi"
export AGENTCTL_CLAUDE_STORE=file
export AGENTCTL_OFFLINE=1
export HOME="$dir/home"
export USERPROFILE="$dir/home"
export AGENTCTL_CLAUDE_BIN="$dir/bin/claude"
export AGENTCTL_CODEX_BIN="$dir/bin/codex"
export AGENTCTL_PI_BIN="$dir/bin/pi"
export PASEO_HOME="$dir/paseo"
export AGENTCTL_PASEO_BIN="$dir/bin/paseo"
# keep rustup/cargo working although HOME moved
export RUSTUP_HOME="$RUSTUP_HOME"
export CARGO_HOME="$CARGO_HOME"
unset XDG_CONFIG_HOME
# agentctl and the fake claude/codex/pi/paseo come first on PATH
export PATH="$dir/bin:\$PATH"
EOF
  ln -sf "$bin" "$dir/bin/agentctl"

  # One live, not-yet-saved login per tool.
  (
    # shellcheck source=/dev/null
    . "$dir/env.sh"
    AGENTCTL_FAKE_HARNESS=claude AGENTCTL_FAKE_WHO=alice "$bin" auth login
    AGENTCTL_FAKE_HARNESS=codex AGENTCTL_FAKE_WHO=alice "$bin" login
    AGENTCTL_FAKE_HARNESS=pi AGENTCTL_FAKE_WHO=alice "$bin" auth login anthropic
  )
fi

echo "agentctl sandbox: $dir"
echo "CLI in another shell: source $dir/env.sh && agentctl list"
if [ "$setup_only" = 1 ]; then
  exit 0
fi
# shellcheck source=/dev/null
. "$dir/env.sh"
exec "$bin" tui
