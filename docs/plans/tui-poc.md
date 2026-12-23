# agentctl TUI — POC plan

> **Status:** implemented as T1–T10, one commit per task. Where the build differs from or adds
> to the plan, see "Implementation notes" at the end.

`agentctl tui` opens a full-screen terminal UI that can do everything the CLI does: view, switch, save,
rename, remove, run (`exec`), sign in (`login`), Paseo sync/status/off and self-update.

The plan has 10 tasks. Each one is a self-contained feature, about one PR in size, that you can try
out in a sandbox. Reviewing them is optional: every task leaves `main` green (fmt, clippy, all
tests), so work can continue to the next task without waiting for review.

---

## 1. CLI surface → TUI coverage

| CLI | TUI interaction | Task |
|---|---|---|
| `agentctl list`, `agentctl status`, `<tool> list`, `<tool> status` | Dashboard: rows grouped by tool/provider. `●` active, `?` unverified, `○ not saved`, `not logged in`. A details pane shows the selected row. | T2 |
| `<tool> list --provider P` (pi) | Tool tabs plus a pi provider filter | T2 |
| `<tool> switch <acct> [-p]` | `Enter` on an account row | T3 |
| `<tool> save <name> [-p] [--force]` | `a` on a `○ not saved` row opens a name prompt; an overwrite confirm sets `--force` | T4 |
| `<tool> rename <acct> <new>` | `e` opens an inline rename prompt | T5 |
| `<tool> remove <acct> [--yes]` | `d` opens a confirm modal | T5 |
| `<tool> exec <acct> [-p] [-- args]` | `x` opens an optional args prompt; the TUI suspends, the tool runs, then the TUI resumes | T6 |
| `<tool> login <name> [-p] [--headless] [--switch] [--force] [-- args]` | `n` opens a form; the TUI suspends while the native sign-in runs | T7 |
| `paseo sync` / `status` / `off` | `p` opens the Paseo panel | T8 |
| `update [--check] [--force]` | `u` opens the update panel | T9 |
| `--json` | Not needed: it is machine output for scripts | — |
| `__probe` (hidden) | Not needed: it is a test harness | — |

---

## 2. Design decisions (defaults; any can be changed)

1. **Stack.** `ratatui` + `crossterm`, both cross-platform and Windows-safe. The TUI goes behind a
   cargo feature `tui` that is on by default, so someone who cares about binary size can build without it.
2. **Entry point.** A new `agentctl tui` subcommand. A bare `agentctl` still prints help (open
   question Q1).
3. **No second implementation.** The TUI calls the same core functions as the CLI (`ops::*`,
   `login::login`, `exec::exec`, `paseo::*`, `update::*`). It never touches credentials directly.
4. **Output seam.** The core currently prints with `println!`/`eprintln!`, and the prompt reads
   stdin through `ops::confirm`. Either one would corrupt a raw-mode screen. Plan: add a small
   sink trait in `src/ui.rs`:
   ```rust
   pub trait Sink {
       fn info(&mut self, msg: String);   // today's println!
       fn warn(&mut self, msg: String);   // today's eprintln!
       fn confirm(&mut self, question: &str) -> anyhow::Result<bool>;
   }
   pub struct Cli;        // prints exactly as today + stdin confirm
   pub struct Collect {}  // TUI: buffers messages, confirm answers are pre-decided
   ```
   Core functions take `&mut dyn Sink`. The CLI passes `ui::Cli`, so its output stays byte-identical,
   and `tests/cli.rs` passing unchanged proves that. The seam goes in gradually: each task converts
   only the functions it uses.
5. **Confirmations happen in the TUI first.** The TUI asks in a modal, then calls the core with the
   answer already set: `remove(yes=true)`, `save(force=true)`, and a pre-answered `confirm` for the
   unverified-token writeback in `inspect_live`.
6. **Store lock.** `Store::open()` takes a file lock. Other processes wait 10 s for it, and it
   counts as stale after 60 s. The TUI therefore never keeps a `Store` open across the event loop.
   It opens one per snapshot or action and drops it right after, so CLI commands run alongside the
   TUI keep working.
7. **Interactive children** (`login`, `exec`). A `suspend(|| …)` helper leaves the alternate screen,
   turns off raw mode, runs the child on the real terminal, then restores the screen and refreshes.
   Ctrl-C reaches the child, as it does in the CLI.
8. **Blocking work** (Anthropic identity lookup, update download, `paseo daemon reload` ≤15 s). In
   the POC the TUI draws a `Working…` status and then runs the call on the same thread. There is no
   async runtime.
9. **Testability.** The TUI has three layers:
   - `app.rs`: a pure state machine, `App::handle(Event) -> Vec<Effect>`.
   - `backend.rs`: a `Backend` trait with a real implementation that calls the core and a fake for tests.
   - `view.rs`: rendering, asserted with ratatui's `TestBackend`.

   Unit tests need no terminal, so they run on all three CI OSes. The real behaviour stays covered
   by `tests/cli.rs`.
10. **Safe manual review.** `scripts/tui-sandbox.sh` points every home at a temp dir, the same way
    `tests/cli.rs` does. It wraps the built binary as fake `claude`/`codex`/`pi` executables using the
    existing `AGENTCTL_FAKE_HARNESS` login stand-in and `__probe` for exec. Real logins are never
    touched, and you can demo login and exec end to end.

### Keymap (proposed)

`↑↓`/`jk` move · `Tab`/`1-4` tool tab (All/claude/codex/pi) · `f` pi provider filter · `Enter` switch ·
`a` save unsaved login · `n` new login · `x` run session · `e` rename · `d` remove · `p` Paseo ·
`u` update · `r` refresh · `?` help · `q`/`Esc` quit/close

### Layout sketch

```
┌ agentctl v0.1.4 ── store ~/.config/agentctl ── offline: no ── Paseo: on ──────┐
│ [All]  claude  codex  pi                                                      │
├───────────────────────────────────────────────┬───────────────────────────────┤
│ claude          ● work       me@company.com   │ work  #1                      │
│                   personal   me@gmail.com     │ tool     claude               │
│ codex           ● main       me@gmail.com     │ state    active               │
│ pi/anthropic    ● claude-b   me@gmail.com     │ email    me@company.com       │
│ pi/openai-codex ○ not saved  me@company.com   │ plan     Max 20x              │
│                                               │ org      Company              │
│                                               │ profile  …/profiles/1         │
├───────────────────────────────────────────────┴───────────────────────────────┤
│ ✓ Switched claude to 'work' (id 1). Restart running claude sessions.          │
│ ⏎ switch  a save  n login  x run  e rename  d remove  p paseo  u update  ? q  │
└───────────────────────────────────────────────────────────────────────────────┘
```

---

## 3. Task list

Every task has the same baseline **Done when**:
- `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test` passes.
- `tests/cli.rs` is unchanged and green, which means CLI output did not regress.
- `Cargo.lock` is updated (CI uses `--locked`).

Each task then lists its own extra checks and the demo you can run in the sandbox.

### T1 — TUI shell + safe sandbox  ·  size S
**Feature:** `agentctl tui` opens an empty, well-behaved app frame. `q` quits and the terminal is
restored.
- Add `ratatui`, `crossterm` and the `tui` feature. Add `Cmd::Tui` in `main.rs`.
- Add the `src/tui/` module with `mod.rs` (terminal setup and teardown, Drop guard, panic hook that
  restores the terminal), `app.rs` (state, key handling, quit), and `view.rs` (header with
  version/store path/offline flag, footer with key hints, `?` help overlay).
- If stdin or stdout is not a terminal, fail with `agentctl tui needs an interactive terminal`.
- Add `scripts/tui-sandbox.sh`. It builds, creates a temp store and homes, writes fake
  `claude`/`codex`/`pi` wrapper scripts (login asks "sign in as:" and uses `AGENTCTL_FAKE_HARNESS`;
  any other args run `__probe`), seeds a live login for each tool and an empty Paseo
  `config.json`, then runs `agentctl tui` with the sandbox env (fake `paseo daemon reload` included).

**Demo:** `scripts/tui-sandbox.sh` opens the frame. `?` shows help, `q` exits, and the shell is clean
afterwards: cursor visible, no raw mode.
**Extra checks:** unit tests cover key → quit/help toggling and render the header/footer into a
`TestBackend`. In the TUI, a panic restores the terminal.

### T2 — Account dashboard (list + status, read-only)  ·  size M
**Feature:** the main screen shows every tool, provider, saved account and live login, with the
same meaning as `agentctl list`/`status`, plus a details pane.
- Refactor `render.rs`. Pull the data gathering out of `list()`/`status()` into
  `snapshot(store, homes, tools, provider) -> Snapshot` (tool → slot → rows with
  account/unsaved/not-logged-in and `State`). The text and JSON renderers then consume `Snapshot`,
  so their output is identical.
- `Backend::snapshot()` opens the store, builds the snapshot, saves the observed-identity cache, and
  drops the store.
- Table rows show label, mark, name, email, plan and `#id`/org. The details pane shows id, tool,
  provider, state, email, plan (friendly and raw), org, profile dir, and for an unsaved row the
  native credential location (`Homes::describe`). It also shows the `?` legend when needed.
- Tool tabs, a pi provider filter, `r` refresh, and selection kept stable across refreshes (by id).

**Demo:** the sandbox shows the seeded logins as `○ not saved`. Running
`agentctl codex save x` in another shell and pressing `r` in the TUI makes the `● x` row appear.
**Extra checks:** a snapshot unit test on fixture data; render tests for each mark and the
not-logged-in row; and with the fake backend, the filters narrow the rows.

### T3 — Switch active login (adds the output seam)  ·  size M
**Feature:** `Enter` on an account row makes it the active login. The message area shows the result
and the restart hint.
- Add `src/ui.rs` with `Sink`, `Cli` and `Collect`. Convert `ops::inspect_live`, `ops::switch` and
  `paseo::auto` to take `&mut dyn Sink`. Every CLI call site passes `ui::Cli`.
- When the row's slot is `?` (unverified), the TUI first asks *"Is it still 'X' (token refresh)?"*.
  It then switches with a pre-answered `Collect`.
- The warning about switching away from an unsaved login, with its backup path, appears as a
  yellow message. Errors appear in red, and the TUI never exits on an operation error.
- Add a message area: the last operation's info, warn and error lines, which can be scrolled.

**Demo:** in the sandbox, save two codex accounts, switch between them with `Enter`, and watch `●`
move. Switching away from an unsaved login shows the backup warning.
**Extra checks:** `Collect` captures exactly the lines the CLI prints for the same scenario (unit
test). App tests cover Enter → switch effect, the unverified row → confirm modal, and an error →
red message.

### T4 — Save current login  ·  size S
**Feature:** on a `○ not saved` row, `a` asks for a name and saves the live login (`save`).
- Convert `ops::save` to the sink. The prompt validates live with `store::valid_name`.
- If the name is already used by another account, a confirm (*"Overwrite 'x' (id, email)?"*) leads
  to `force=true`.
- The pi provider comes from the selected row. If several pi providers exist, the row tells them
  apart, so no ambiguity error is possible.
- The "already saved as 'y' — credential refreshed" outcome is shown with a hint to rename.

**Demo:** in the sandbox, save the seeded claude login as `work` and the row turns into `● work`.
Saving again under a taken name asks for confirmation.
**Extra checks:** app tests for an invalid name (inline error, no effect), a taken name → confirm →
force, and the pi provider passed through.

### T5 — Rename & remove  ·  size S
**Feature:** `e` renames the selected account and `d` removes it after confirmation.
- Convert `ops::rename` and `ops::remove` to the sink. `remove` is called with `yes=true` after the
  modal *"Remove saved X account 'n' (id, email)? The live login is not changed."* The macOS
  Keychain cleanup stays as it is.
- The rename prompt is pre-filled with the current name, validates live, and shows the name-taken
  error inline.
- Paseo auto-sync messages ("Paseo providers: 1 updated…") appear in the message area.

**Demo:** in the sandbox, rename `work` → `job` and the row updates. Removing `job` asks first and
the row disappears; the live login stays (`○ not saved`).
**Extra checks:** app tests for the rename prefill/validation, remove-cancel doing nothing, and
remove-confirm emitting the effect.

### T6 — Run a session under an account (`exec`)  ·  size M
**Feature:** `x` asks for optional extra args, runs `claude`/`codex`/`pi` under that account in the
real terminal, then returns to the TUI with the exit code and any token writeback.
- Add the `tui::suspend` helper (described in §2.7), used here and in T7.
- Convert `exec::exec` to the sink for its notes and warnings. It already returns the exit code.
- Args are split shell-style (`shell-words` crate, small) and passed as `args`.
- Messages report "already the active login — ran normally", the exit status, and "account removed
  during session".
- The unverified pre-confirm is the same as in T3.

**Demo:** in the sandbox, `x` on a non-active codex account prints the `__probe` output (profile
home path). Press Enter, the TUI comes back, and the message says `codex exited with status 0`.
**Extra checks:** app tests for args parsing (quotes, empty) and the suspend effect being emitted.
On Linux and macOS, check by hand that the terminal state is intact after the child exits.

### T7 — Sign in to a new account (`login`)  ·  size M
**Feature:** `n` opens a form and runs the tool's native sign-in in the real terminal. The new
account then shows up on the dashboard.
- Form fields:
  - tool, pre-filled from the selection
  - name, with live validation
  - pi provider, chosen from providers seen in `auth.json` or saved accounts, or typed in freely; required for pi
  - `headless` (device code), `switch afterwards` and `replace existing (force)` toggles
  - extra args, e.g. `--sso`
- Before launching, the form warns when the name exists ("same account refreshes it; tick replace
  to overwrite with a different one"), so the user does not go through a browser sign-in only to
  hit a `--force` error.
- Convert `login::login` to the sink and run it inside `suspend`. Refreshed/replaced/saved/
  switched outcomes and failures ("nothing was saved") appear in the message area.

**Demo:** in the sandbox, `n` → codex → `home` → the fake sign-in asks "sign in as:" → type `bob`
→ the TUI shows `codex home bob@example.com`. Repeating with `switch afterwards` makes it `●`.
**Extra checks:** app tests that pi requires a provider, that the flags map onto `LoginOpts`, and
that the name-exists warning appears.

### T8 — Paseo panel  ·  size S
**Feature:** `p` opens a panel showing whether Paseo was detected, its config path, whether
auto-sync is on or off, and each agentctl provider with its label (or "missing"). In the panel `s`
syncs and `o` turns it off (with confirmation).
- Refactor `paseo::status` into `paseo::info(store) -> PaseoInfo`. The CLI renders it with the same
  text as today. Convert `paseo::sync`/`off` callers to the sink, and show the
  `describe(report)` and reload result.
- When Paseo is not detected, the panel says so and disables sync, reproducing the CLI's error text.

**Demo:** the sandbox's `PASEO_HOME` has a seeded `config.json`. `p` → `s` lists
`agentctl-codex-1  Codex · home`, and `o` removes them all.
**Extra checks:** a `PaseoInfo` unit test, and app tests for the off-confirm and the not-detected
state.

### T9 — Self-update  ·  size S
**Feature:** `u` checks GitHub for a newer release and shows the current and latest versions. It
offers *Install* (or *Reinstall* when up to date, i.e. `--force`). After installing it says
"restart agentctl tui to use vX".
- Split `update::update` into `check() -> UpdateInfo {current, latest_tag, newer}` and
  `install(info, force, &mut dyn Sink)`. The CLI's `update [--check] [--force]` keeps exactly the
  same text.
- The panel shows a `Working…` status while it runs. A network error is shown, not fatal.

**Demo:** with `AGENTCTL_UPDATE_API` pointing at a local mock or the real API, `u` shows
"up to date (latest v0.1.4)". *Reinstall* is offered but not needed for the demo.
**Extra checks:** app tests for the up-to-date / newer / error states using a fake backend.

### T10 — Parity pass, help & docs  ·  size S
**Feature:** a POC that is ready to hand out.
- A parity test: one table-driven test asserting that each non-hidden clap subcommand (gathered
  with `Cli::command()` introspection) maps to a TUI action in the keymap. A future CLI command
  without a TUI equivalent fails CI.
- The help overlay lists each key next to its CLI equivalent. The footer hints depend on context
  (e.g. `a save` only on unsaved rows).
- Small-terminal fallback: below a minimum size, hide the details pane.
- Honour `NO_COLOR` with a monochrome style.
- README: a "TUI" section with a screenshot block and the keymap. Document `scripts/tui-sandbox.sh`
  under Development.

**Demo:** go through the §1 coverage table in the sandbox from start to finish.
**Extra checks:** the parity test, and render tests at 60×15 and 120×40.

### Dependency graph

```
T1 → T2 → T3 ─┬─ T4
              ├─ T5
              ├─ T6 → T7
              ├─ T8
              └─ T9
        all → T10
```
Once T3 has added the seam, T4, T5, T6, T8 and T9 are independent of each other and can be built in
any order or in parallel.

---

## 4. Open questions (defaults are used unless you say otherwise)

- **Q1.** Should a bare `agentctl` with an interactive terminal open the TUI? Default: **no**; keep
  printing help (non-breaking). It is a single change in T10 if you want it.
- **Q2.** Should the TUI be behind a cargo feature? Default: **yes, `tui` on by default**. ratatui
  + crossterm add some binary size, which matters to the "single static binary, starts in
  milliseconds" pitch.
- **Q3.** Should there be async/background operations (spinner, no frozen UI during network or
  Paseo reload)? Default: **no for the POC**; it runs on the same thread with a `Working…` status.
- **Q4.** Should the dashboard auto-refresh (e.g. every 5 s)? Default: **no**; it refreshes on
  start, after each action and on `r`. A timer would take the store lock repeatedly.

## 5. Out of scope for the POC

Mouse support, themes, JSON output, editing raw credentials, multi-select or batch actions, and
CI-driven end-to-end tests through a pseudo-terminal. Correctness of the real behaviour stays
covered by `tests/cli.rs`.

## 6. Implementation notes

These are the places where the build differs from the plan above, or adds to it.

- **Sink conversion (T3).** T3 also converted `profile::{prepare, reconcile_existing}`,
  `exec::link_shared` and `paseo::{auto, sync}`, because they are on the switch/sync path and
  print warnings. `inspect_live`'s `writeback: bool` became `Option<&mut dyn Sink>`, since only
  a writeback can ask a question. A question the TUI did not anticipate gets the CLI's
  non-interactive answer ("no") and is reported in the message area.
- **CLI output unchanged.** Every refactor was checked by comparing the old and new binaries'
  output (stdout and stderr, with and without colour):
  - `list`/`status` (text and JSON) on empty, mixed and logged-out stores;
  - save, switch, rename, remove (including the interactive `[y/N]`), exec, login, and
    `paseo status/sync/off`, including its error cases;
  - `update` against a local mock release server.

  `tests/cli.rs` is unchanged.
- **exec/login (T6/T7).** After the child exits, agentctl prints the operation's messages and
  waits for Enter, so the tool's last output stays readable. `Op::suspends()` marks the ops that
  need the terminal. Resuming creates a new ratatui `Terminal` rather than calling
  `Terminal::clear`, which blocks waiting for the terminal to report the cursor position.
- **Paseo (T8).** `paseo sync`/`off` moved from `main.rs` into `paseo::{sync_cmd, off_cmd}`
  so the CLI and TUI share them. The header shows the Paseo state.
- **Update (T9).** `update::{check, install}`. After an install the TUI asks you to restart,
  because the running process is still the old binary.
- **Parity test (T10).** It also covers every option of every command. Each one must either map
  to a TUI control or be explicitly excused (`--json`).
- **Small terminals (T10).** Below 90 columns the details pane is hidden. Below 20 rows the
  message area shrinks to one line. Below 50×12 agentctl asks for a bigger window.
- **Extra keys.** `[`/`]` scroll the message area; `g`/`G` jump to the top/bottom; `p` and
  `u` also close their own panels.
