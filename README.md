# agentctl

Keep several logins for **Claude Code**, **Codex CLI** and **pi** on one machine. You can
switch the active login with one command, or run a single session under another login and
leave your default untouched.

```console
$ agentctl list
claude           ● work       me@company.com  Max 20x  #1  Company
                   personal   me@gmail.com    Pro      #2
codex            ● main       me@gmail.com    Plus     #3
pi/anthropic     ● claude-b   me@gmail.com    Pro      #4
pi/openai-codex  ○ not saved  me@company.com  Pro      → agentctl pi save <name> -p openai-codex

$ agentctl claude switch personal
Switched claude to 'personal' (id 2, me@gmail.com, Pro)

$ agentctl codex exec side-project -- --model gpt-5   # one session, default login unchanged
```

agentctl is a single static Rust binary, starts in milliseconds and makes no network calls
in normal use.

## Install

Linux / macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/inhesrom/agentctl/main/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/inhesrom/agentctl/main/install.ps1 | iex
```

Both installers do the same things:
- Pick the right build for your OS and CPU (Linux x86_64/aarch64, macOS Intel/Apple Silicon, Windows x64).
- Verify it against the release's `SHA256SUMS`.
- Install it to `~/.local/bin` (Unix) or `%LOCALAPPDATA%\agentctl\bin` (Windows; this directory is added to your user `PATH`).

Two environment variables control the installer:
- `AGENTCTL_VERSION=v0.1.0` pins a release.
- `AGENTCTL_INSTALL_DIR=...` changes the install location.

To update later, run:

```sh
agentctl update          # download, verify and replace the binary
agentctl update --check  # only report whether a newer release exists
```

To build from source instead: `cargo install --git https://github.com/inhesrom/agentctl`

## Quick start

Sign in to each account with `agentctl <tool> login <name>`. This runs the tool's own sign-in
(`claude auth login`, `codex login`, `pi auth login`) in a temporary home and saves the result,
so the account you're currently logged in to stays logged in:

```sh
agentctl claude login work
agentctl claude login personal
agentctl codex login side --headless          # device code, no browser on this machine
agentctl pi login claude-b --provider anthropic

agentctl list                      # ● marks the active login
agentctl claude switch work        # or by id: agentctl claude switch 1
agentctl status                    # active login of every tool
```

Already logged in? `agentctl <tool> save <name>` saves the current login as-is.

## Terminal UI

`agentctl tui` opens a full-screen view of every tool, provider, saved account and live login.
It can do everything the commands below do: each key runs the same code as its command, and the
message area shows that command line along with its output.

```text
 agentctl v0.1.4  ·  store ~/.config/agentctl  ·  online  ·  Paseo sync on
 1 All   2 claude   3 codex   4 pi
┌ Accounts ──────────────────────────────────────────────────┐┌ Details ───────────────────────────┐
│claude           ●  work       me@company.com  Max 20x  #1  ││work  #1                            │
│                    personal   me@gmail.com    Pro      #2  ││                                    │
│codex            ●  main       me@gmail.com    Plus     #3  ││tool      claude                    │
│pi/anthropic     ●  claude-b   me@gmail.com    Pro      #4  ││state     active login              │
│pi/openai-codex  ○  not saved  me@company.com  Pro          ││email     me@company.com            │
│                                                            ││plan      Max 20x                   │
│                                                            ││org       Company                   │
│                                                            ││profile                             │
│                                                            ││~/.config/agentctl/profiles/1       │
│                                                            ││                                    │
│                                                            ││                                    │
└────────────────────────────────────────────────────────────┘└────────────────────────────────────┘
┌ Messages ────────────────────────────────────────────────────────────────────────────────────────┐
│› agentctl claude switch work                                                                     │
│Switched claude to 'work' (id 1, me@company.com, Max 20x)                                         │
│Restart running claude sessions to pick up the new login.                                         │
│                                                                                                  │
└──────────────────────────────────────────────────────────────────────────────────────────────────┘
 ⏎ switch  x run  e rename  d remove  n new login  p Paseo  u update  ? help  q quit
```

| Key | Does | Same as |
|---|---|---|
| `⏎` | Make the selected account the active login | `agentctl <tool> switch <account>` |
| `x` | Run the tool once as the selected account (asks for extra arguments) | `agentctl <tool> exec <account> [-- args]` |
| `e` | Rename the selected account | `agentctl <tool> rename <account> <new-name>` |
| `d` | Remove the selected account (asks first) | `agentctl <tool> remove <account> --yes` |
| `a` | Save the selected live login under a name | `agentctl <tool> save <name> [-p <provider>] [--force]` |
| `n` | Sign in to a new account (tool, name, provider, headless, switch, replace, extra args) | `agentctl <tool> login <name> …` |
| `p` | Paseo panel: `s` sync, `o` off | `agentctl paseo status \| sync \| off` |
| `u` | Update panel: `i` install (or reinstall) | `agentctl update [--check] [--force]` |
| `r` | Reload accounts and logins | `agentctl list` / `agentctl status` |
| `Tab`, `1`–`4` | Show all tools or one | `agentctl <tool> list` |
| `f` | Cycle the pi provider filter | `agentctl pi list -p <provider>` |
| `↑↓` `jk` `g` `G` | Move | |
| `[` `]` | Scroll the message area | |
| `?` | All keys | |
| `q` / `Esc` | Quit | |

- **Questions are asked before anything runs.** Removing an account, replacing a saved name, or
  touching a `?` (unverified) login opens a `y`/`n` prompt in the TUI. The operation then runs
  with your answer, so nothing waits on a hidden terminal prompt.
- **`x` and `n` hand over the terminal.** `claude`/`codex`/`pi` and their sign-in flows run in
  your terminal as usual. When they exit, agentctl prints the result and comes back on Enter.
- **The TUI never holds the store.** Each action opens it briefly, so `agentctl` commands in
  other terminals keep working; press `r` to see their changes.
- `NO_COLOR` turns colours off. Below 90 columns the details pane is hidden, and below 50×12
  agentctl asks for a bigger window.
- The TUI is behind the `tui` cargo feature, which is on by default. Build with
  `--no-default-features` for a smaller binary without it.

## Commands

`<tool>` is `claude`, `codex` or `pi`. `<account>` is the account's id or its name.

| Command | What it does |
|---|---|
| `agentctl <tool> login <name> [--switch] [--headless] [-- args…]` | Sign in to another account with the tool's own login and save it. The current login is untouched unless you pass `--switch`. Signing in again to a saved account refreshes it. Arguments after `--` go to the native login, e.g. `-- --sso` for Claude. |
| `agentctl <tool> save <name> [--force]` | Save the current login under a name. Saving the same account again updates the saved copy instead of creating a duplicate. |
| `agentctl <tool> list` (`ls`) | List saved accounts with email and plan. `●` marks the active one; `○ not saved` shows a live login you haven't saved yet. |
| `agentctl <tool> switch <account>` (`use`) | Make a saved account the active login. |
| `agentctl <tool> status` | Show the active login. |
| `agentctl <tool> exec <account> [-- args…]` | Run the tool once under a saved account, without changing the active login. |
| `agentctl <tool> rename <account> <new-name>` (`mv`) | Rename a saved account. |
| `agentctl <tool> remove <account> [--yes]` (`rm`) | Delete a saved account. The live login is not touched. |
| `agentctl status` / `agentctl list` | Every tool at once. |
| `--json` on `list` / `status` | Machine-readable output for scripts and status bars. |
| `agentctl paseo sync\|status\|off` | Show saved accounts as providers in Paseo (see below). |
| `agentctl update [--check]` | Update agentctl itself. |
| `agentctl tui` | Do all of the above in a full-screen terminal UI (see above). |

### pi

pi keeps every provider's credentials in one file, `~/.pi/agent/auth.json`. In agentctl, a
pi account is one provider entry in that file (for example `anthropic` or `openai-codex`).
Switching replaces only that entry; your other providers are not touched.

```sh
agentctl pi login claude-a --provider anthropic     # account A
agentctl pi login claude-b --provider anthropic     # account B
agentctl pi login gpt-work --provider openai-codex
agentctl pi list --provider anthropic
agentctl pi switch claude-a                         # only the anthropic entry changes
```

`login` always needs `--provider`. `save` only needs it when pi is logged in to more than one
provider.

### exec: one session on another account

`agentctl claude exec personal` starts `claude` with `CLAUDE_CONFIG_DIR` pointing at a
per-account profile home. Codex uses `CODEX_HOME` and pi uses `PI_CODING_AGENT_DIR` the same
way.

- **Profile location:** `~/.config/agentctl/profiles/<id>/`.
- **What's in the profile:**
  - Your default settings, `CLAUDE.md`/`AGENTS.md`, skills, agents, plugins and session history are linked in. On Windows without symlink rights, directories become junctions and files become copies.
  - The account's own credential is stored there.
- **Your default login is not touched.** You can run sessions for different accounts at the same time.
- **After the session exits:** any token the tool refreshed during the session is saved back to the account. Profile homes can also be used without agentctl (Paseo does this); the next agentctl command notices which copy changed and carries the newer token over, so neither copy goes stale.
- **Shared pi providers:** if a pi session refreshed one of your other providers, that token is carried back into your default `auth.json`, but only if the default entry hasn't changed in the meantime.
- **Already-active account:** if the account is already the active login, `exec` just runs the tool normally.

Pass flags to the tool after `--`, e.g. `agentctl claude exec work -- --resume`.

### Paseo

If [Paseo](https://paseo.sh) is installed (`~/.paseo/config.json`, or `$PASEO_HOME`), each
saved account shows up as its own provider in Paseo's agent launcher, e.g. `Claude · work` or
`pi · airez (anthropic)`. Pick the account when you start an agent; your default login is not
involved.

```sh
agentctl paseo sync     # add/refresh one Paseo provider per saved account
agentctl paseo status   # what agentctl added
agentctl paseo off      # remove them all and stop syncing
```

After the first `sync`, `login`, `save`, `rename` and `remove` keep Paseo up to date on their
own, and agentctl runs `paseo daemon reload` so the change appears immediately. Each provider is
an `agents.providers.agentctl-<tool>-<id>` entry that extends the built-in provider and points
`CLAUDE_CONFIG_DIR` / `CODEX_HOME` / `PI_CODING_AGENT_DIR` at the account's profile home.
agentctl never touches other entries, keeps fields you add to its entries (models, order…), and
backs up `config.json` before its first edit. Set `AGENTCTL_PASEO=0` to never touch Paseo.

Avoid running the same account in your default login and in a Paseo agent at the same time:
both copies refresh the same single-use refresh token, so one of them can be logged out until
the next agentctl command reconciles them.

## How it works

| Tool | Live credential | Identity / metadata |
|---|---|---|
| Claude Code | `claudeAiOauth` in `~/.claude/.credentials.json` (Linux/Windows) or the macOS Keychain item `Claude Code-credentials`. Other keys, such as MCP OAuth tokens, are preserved. | `oauthAccount` in `~/.claude.json`. It is swapped together with the token; every other key in that file is preserved. |
| Codex | `~/.codex/auth.json` (`$CODEX_HOME`) | `id_token` claims (email, ChatGPT plan, account id) |
| pi | one provider entry in `~/.pi/agent/auth.json` (`$PI_CODING_AGENT_DIR`) | JWT claims for OpenAI. pi's Anthropic tokens are opaque, so agentctl looks them up once via Anthropic's OAuth profile endpoint and caches the result. |

`CLAUDE_CONFIG_DIR`, `CODEX_HOME` and `PI_CODING_AGENT_DIR` are honored everywhere.

**Token refreshes are never lost.** Claude, Codex and pi refresh and rotate their OAuth tokens
on their own, so a saved copy can go stale. Before every `save`, `switch` and `exec`,
agentctl checks the live login. If it belongs to a saved account, the current token is
written back to that account first.

**Unsaved logins are kept.** If you `switch` away from a login that isn't saved, a copy of it
goes to `backups/` before it is replaced.

## Storage and security

Everything lives in `~/.config/agentctl/` (`$XDG_CONFIG_HOME` is honored), or
`%APPDATA%\agentctl` on Windows. Set `AGENTCTL_HOME` to move it.

```
state.json          account names, emails, plans; no secrets
secrets/<id>.json   saved credentials
backups/<tool>/     native files as they were before agentctl first overwrote them
profiles/<id>/      exec homes
tmp/                short-lived homes for `login`, removed when sign-in ends
```

- **Plaintext on disk.** Saved credentials are plaintext OAuth tokens, protected only by file
  permissions: files are `0600` and directories `0700`. This is the same protection Claude
  Code, Codex and pi give their own credential files on Linux. Treat `~/.config/agentctl`
  like `~/.ssh`. Don't sync it to cloud storage or commit it.
- **Safe writes.** All writes are atomic (temp file + rename) and preserve unknown fields.
  Symlinked dotfiles are followed, not replaced.
- **No secrets in output or argv.** agentctl never prints tokens. On macOS the Keychain
  secret is passed to `security` over stdin, not argv.
- **Network use:**
  - `agentctl update` talks to GitHub.
  - Identifying an opaque Anthropic token calls `api.anthropic.com/api/oauth/profile` with
    that token.
  - Set `AGENTCTL_OFFLINE=1` to disable the latter.
  - agentctl never refreshes or revokes tokens.
- **Restart after a switch.** Running sessions keep the login they started with. Codex's
  app-server daemon caches credentials too, so restart it after a switch.
- **Codex keyring store.** If Codex is configured with `cli_auth_credentials_store = "keyring"`,
  agentctl can't see its login. Use the default file store.

## Environment variables

| Variable | Purpose |
|---|---|
| `AGENTCTL_HOME` | Store location |
| `AGENTCTL_OFFLINE=1` | No network lookups for account identity |
| `PASEO_HOME` | Paseo's home (default `~/.paseo`) |
| `AGENTCTL_PASEO=0` | Never update Paseo automatically |
| `AGENTCTL_PASEO_BIN` | `paseo` CLI used for `paseo daemon reload` (default: PATH or the desktop app's bundled copy) |
| `AGENTCTL_CLAUDE_STORE=file` | On macOS, use `.credentials.json` instead of the Keychain |
| `AGENTCTL_CLAUDE_BIN`, `AGENTCTL_CODEX_BIN`, `AGENTCTL_PI_BIN` | Executable that `exec` runs |
| `NO_COLOR` / `CLICOLOR_FORCE` | Disable / force colored output (colors are off automatically when piped) |
| `GITHUB_TOKEN` | Optional, for `agentctl update` rate limits |

## Development

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

The tests use fake tokens and fixture homes (through the env overrides above) and never touch
real logins. On macOS, `AGENTCTL_TEST_KEYCHAIN=1` also runs the real Keychain round-trip
tests; CI does this with a throwaway keychain.

To try the TUI without touching your real logins, run:

```sh
scripts/tui-sandbox.sh [DIR]          # build, set up a sandbox (default: a new temp dir), open the TUI
scripts/tui-sandbox.sh --setup-only DIR
source DIR/env.sh && agentctl list    # CLI against the same sandbox, e.g. from another terminal
```

The sandbox points every home (`HOME`, the store, Claude/Codex/pi, Paseo) into `DIR`, sets
`AGENTCTL_OFFLINE=1`, and seeds one unsaved login per tool. It also installs fake `claude`,
`codex`, `pi` and `paseo` executables:
- Their sign-in asks "sign in as:" and writes a fake login for that name.
- A session prints which home and credential it got.
- `paseo daemon reload` is logged to `DIR/paseo/calls.log`.

TUI code lives in `src/tui/`:
- `app.rs` is the state machine.
- `view.rs` renders it.
- `backend.rs` is the only path to the core, which is the same as the CLI's.

All three are unit-tested without a terminal. A parity test in `src/main.rs` fails when a CLI
command or option has no TUI equivalent.

To release, bump `version` in `Cargo.toml`, then tag `vX.Y.Z` and push the tag. The
`Release` workflow then:
- builds all five targets,
- uploads the archives and `SHA256SUMS`,
- triggers the `Installers` workflow, which runs both installers and `agentctl update`
  against the new release.

## License

MIT
