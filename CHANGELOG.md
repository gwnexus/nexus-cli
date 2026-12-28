# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.57.0] - 2026-12-28

### Added
- **`nexus classification` shows a release for cloud models** and when it ends, also in `nexus status` and before a start. `set` says that a change ends an active release. Hubs without releases show nothing new.

### Changed
- **`nexus classification set` explains changes that only the platform owner can make in the app** instead of naming project admin rights or `--force`, and does not send them.

## [0.56.4] - 2026-12-28

### Security
- **Dependencies with known vulnerabilities updated:** `serde_json`, `url`, `quinn-udp`, `rustix` and `tokio`. The one in `serde_json`, which reads the answers of Nexus, can end the program on crafted input. CI now checks the locked dependencies weekly and on every change.

## [0.56.3] - 2026-12-26

### Fixed
- **The summary after a session never shows another session's totals:** with several open sessions it uses the one written to since the start, or shows no totals when that is not clear.
- **Ctrl+C skips the whole summary after a session,** also while git still counts the changes.
- **`nexus run` asks for the plugin state once per start,** so the Headroom and plugin lines describe the same answer.
- **A failed Zellij start** shows the end of a very large log without reading all of it.

## [0.56.2] - 2026-12-26

### Fixed
- **`nexus run --no-db` sends nothing,** the checks before the start included.
- **A program without execute permission no longer counts as installed** in `nexus run`, `nexus doctor` and the plugin requirements.
- **`nexus preflight` checks what `nexus run` starts:** it asks for Claude Code only where the project uses it, shows the API URL it really used, and ignores a directory named like an MCP config.
- **The MCP check before a start looks for the Nexus server itself,** not only for the word in the file.
- **`nexus git login --account X --profile Y` uses profile Y** when the project has no account configured.
- **Zellij checks:** session names with spaces and commented-out names are read correctly, and a failed session list is reported as unknown instead of "not started".
- **Clipboard check:** Terminal.app over SSH is reported, and `--fix` never edits a config managed by Nexus or a line inside a comment block.
- **`nexus doctor claude`** names the package of `npx --package` and `uvx --from`, and finds Claude Code outside `PATH` as `nexus run` does.
- **Dispatch runner:** every hub has its own file, also when a host name contains `_` (such a runner must be registered again), a registration of an earlier version stays listed next to others, and `nexus dispatch status` no longer moves files.
- **The dispatches pane takes over a fixed pane size** such as `size=20`, not only a percentage.
- **Plugin checks** keep text from Nexus in one line, and the Sentry check accepts a trusted host with port 443.
- **`nexus import` resolves links relative to the file they are in,** so a link in `.claude/CLAUDE.md` no longer imports a file of the same name from the root.
- **`nexus status --agents --watch`** notices a log that was written anew and keeps special characters intact.
- **`nexus project status`** shows `NEXUS_PROJECT_TOKEN` as the active token when it overrides the stored one.
- **`nexus env set --dry-run`** shows the preview after a concurrent change instead of asking.
- **`nexus classification set`** can drop an override whose removal leaves the effective level unchanged.
- **The compression summary after a session** no longer shows one from the second before the start.

## [0.56.1] - 2026-12-26

### Fixed
- **A slow or broken helper no longer holds up a command.** git and desktop notifications have a time limit in the session lookup, the code report and the dispatch manager. The plugin check before a start takes at most two minutes in total; the rest follows with the next start or `nexus pull`.
- **`nexus run` starts in three more cases:** Nexus sends an unusable variable name, an env file is a named pipe, or the GitHub profile cannot be set up (the shell's own login is then used).
- **Every answer is limited to 8 MiB,** now also errors, settings changes, avatars and plugin downloads.
- **`nexus pull` and `nexus init` keep `.nexus/env`** when the export fails.
- **A failed change keeps what worked:** the commit-msg hook is replaced in one step, and the runner of an earlier version stays in use until its move is complete.
- **Commands that run at the same time keep each other's data:** approvals given in two pulls are both kept, two first starts share one machine identity, and a start never reads a half-written actor list.
- **`nexus reload` says when a message could not be delivered** instead of naming the inbound policy as the reason.
- **`nexus run` no longer fails** on a long version line with special characters, on an invalid date in the compression log, or when another start already removed the exited Zellij session.
- **The dispatch manager reads only new entries** of its notice files in each round.

### Changed
- **Building on Linux no longer needs `mold`.** `.cargo/config.toml` says how to keep using it.

## [0.56.0] - 2026-12-26

### Security
- **The env allow-list is enforced.** `nexus run` no longer exports a variable from `.nexus/env` or `.env.nexus.local` that is not on the allow-list; 0.55 only warned. Before the upgrade, `nexus status` lists the names this affects. Add what your agents need to `[env] allow` in an untracked `.nexus/config.toml`, for example `allow = ["MY_TOKEN", "MYAPP_*"]`. A variable set in the shell is not filtered. The env files themselves are not changed.

## [0.55.4] - 2026-12-26

### Fixed
- **The dispatch manager loses and repeats no notice after a write error.** A half-written queue record no longer damages the next one, a notice counts as queued only once it is on disk, and a delivery whose record cannot be written is not sent again while the manager runs. An event that arrives while the manager is stopped on a still empty feed is not skipped.
- **An open dispatches pane starts to listen after `nexus dispatch runner register`** without a restart, and shows the manager's state also while Nexus cannot be reached.
- **Runner commands that run at the same time keep the newest registration.** `revoke` and `titles` no longer remove or undo one that was made meanwhile. An unreadable runner file no longer costs the valid one of an earlier version.
- **The dispatches pane keeps the Claude Code pane's settings** when its line ends with a comment, and two starts with different layouts no longer share a generated file.
- **`nexus run --tool` starts the tool it names.** With another tool than the project's, the zellij layout is not used (it would start the project's tool), and OpenCode started directly no longer needs Claude Code.
- **`--account` wins over a `CLAUDE_CONFIG_DIR` from an env file.** One set in the shell still wins.
- **GitHub profiles select the right account and server.** After a switch to an account that cannot be verified, `.nexus/gh.env` no longer keeps the previous account. For an Enterprise Server, only the Enterprise token variables are read, so a github.com token is never sent there. A `GH_HOST` for another server is removed when the project uses github.com.
- **The installer builds the right version into the right place.** When a release has no binary for the platform, the source build uses the tag of that release and installs into the chosen directory; before, it built the default branch into cargo's own directory. It also stops when the binary cannot be written, checks for Rust 1.86, and says when another `nexus` comes first on `PATH`.
- **`nexus upgrade` replaces the running binary** when its directory is writable, and exits non-zero when the installer fails.
- **`nexus project` rejects an unusable `--expires`** instead of crashing on a non-ASCII unit or a number that is too large.

## [0.55.3] - 2026-12-25

### Changed
- **Building from source needs Rust 1.86.** The documentation said 1.85, but the locked dependencies already needed 1.86. CI now builds with the stated minimum.

### Fixed
- **`nexus run`: the countdown leaves the keyboard to the tool.** After the countdown the CLI kept reading input and could swallow the first key pressed in the started tool.
- **`nexus run`: the plugin check looks at what the tool really gets.** A required variable that Nexus supplies for this start no longer counts as missing because the last `nexus pull` did not write it, and one the start leaves out no longer counts as set.
- **`nexus run`: a Nexus that does not answer the Headroom request no longer stops the start.** It is a warning now; a refused token still fails the check.
- **Helper programs cannot hold up a start.** Version checks and plugin commands have a time limit that also covers their output, so a background process that keeps the output open no longer blocks `nexus run`.
- **`nexus run --dispatch-pane` works with a layout without tabs.** Its panes move into a first tab; before, the extended layout was one that Zellij rejects.
- **`nexus import` no longer crashes on long directives with umlauts** or other characters outside ASCII.
- **Actor profiles with quoted frontmatter values are read correctly.** `nexus actors import`, `validate` and `normalize` took the quotes as part of the value. `normalize` now quotes values where YAML needs it, and keeps a list at the start of the profile text.
- **The cost summary of the local MCP server asks for the right session and reads the answer.** It used a filter and field names the usage API does not have, so it returned an error or zeros. It also has a time limit now and says when a session has more requests than one query returns.
- **`nexus classification set --output json` prints JSON when nothing changes**; the reason goes to stderr.

## [0.55.2] - 2026-12-25

### Added
- **Encrypted env file.** For a project set to `policy.env_secrets` = `sops` in Nexus, `nexus run` decrypts `secrets/nexus.enc.env` (sops, age recipients) in memory right before the tool starts and uses it instead of `.env.nexus.local`. A file that is missing or cannot be used stops the start. All other projects work as before and ignore such a file. The project token then stays in the CLI's token store. `nexus status`, `nexus preflight` and `nexus run --dry-run` read only the names; their JSON output has them under `encrypted_env`.
- **`nexus shadow status` shows exempt patterns.** When the project is exempt from some shadow guard patterns, `nexus shadow status` and `nexus shadow <level>` list their ids, and `nexus pull` keeps them in the cached guard. The checks do not change.

### Security
- **`NEXUS_TRUSTED_SENTRY_HOSTS` is no longer taken from `.nexus/env`.** Only the operator decides which hosts get the Sentry token: set it in the shell or in `.env.nexus.local`.

## [0.55.1] - 2026-12-24

### Fixed
- **The managed exclude block lists every path the server sends.** `nexus pull` left out a path that a hand-written line in `.git/info/exclude` already listed, so removing that line made the path visible to git until the next pull. The block now holds the path as well; your own lines stay as they are. A repeated pull no longer moves an unchanged block to the end of the file.

## [0.55.0] - 2026-12-24

Same code as 0.55.0-rc.4. The entries of the four release candidates below describe all changes since 0.54.0. The most important ones when updating:

- A start on the Nexus Gateway path needs a current answer from Nexus that allows it.
- `nexus preflight`, `nexus status` and `nexus run` use fixed exit codes, and `--json` prints one object. Scripts that expect exit code 0 or 1 need a check.
- `nexus run` warns about env-file variables outside the allow-list. They are still exported; the next minor release stops that.

## [0.55.0-rc.4] - 2026-12-20

### Fixed
- **The billing check sees keys from `.env.nexus.local`.** It ran before the env files were applied, so a Claude Code project could start with `ANTHROPIC_API_KEY` or `ANTHROPIC_AUTH_TOKEN` from that file on metered billing while the check passed. The check now also runs with `--skip-checks`, and a start it stops exits non-zero.
- **Linking a workspace to another project drops the old project token.** `nexus link` and `nexus init --force --project-id` remove the previous project's `NEXUS_PROJECT_TOKEN` from `.env.nexus.local`; it overrode the token store, so actors started from `nexus run` kept using the old project. A token the CLI does not know is kept, with a warning. Run `nexus project link` for a token of the new project.
- **A failed `nexus project link` keeps the old link.** The workspace was linked to the new project before its token existed, so a failed command (for example a wrong `--expires`) left the new project with the old project's token. The link now changes last.
- **Fewer lost Dispatch notices.**
  - With a Claude Code version outside the tested range, a notice for a running session now becomes a desktop notification, as documented. Before, it was not shown at all.
  - Your own reply right after a message of the other project no longer hides that message.
  - The listener in the dispatches pane starts again after a passing file error instead of stopping until a new registration.
  - `nexus dispatch listen --once` exits non-zero when the hub could not be read.

## [0.55.0-rc.3] - 2026-12-19

### Added
- **Allow-list for env-file variables (warning only in this version).** `nexus run` names the variables from `.nexus/env` and `.env.nexus.local` that are outside the allow-list in one warning, without values; they are still exported. The next minor release stops exporting them. Allowed by default: `HEADROOM_*`, `NEXUS_*`, `CLAUDE_CODE_*`, `SENTRY_ACCESS_TOKEN`, `HELICONE_API_KEY`, `HELICONE_SESSION_ID`, and from `.env.nexus.local` only `ANTHROPIC_*` and `*_BASE_URL`. Add names with `[env] allow = ["NAME", "PREFIX_*"]` in an untracked `.nexus/config.toml`. Variables that were refused before stay refused, listed or not.
- **`env_filter` in the JSON output.** `nexus run --dry-run --json` and `nexus status --json` list the same names under `env_filter.not_allowed`, with the `mode`.

### Fixed
- **Plugin checks no longer count refused variables.** A variable that `nexus run` refuses to export from `.nexus/env` or `.env.nexus.local` is reported as not set.

### Documentation
- **Environment files follow a layer model.** The README describes `.env.nexus.local` as the nexus layer only (it is injected into every agent process) and lists the file for each other layer. `.gitignore` now ignores every `.env*` file except value-free templates.

## [0.55.0-rc.2] - 2026-12-17

### Added
- **Dispatch epics in `nexus dispatch status` and the dispatches pane.** On hubs with the work hierarchy, a child Dispatch whose epic is listed too is shown directly below it (`└`), any other child carries its epic's title as a chip, and an epic row shows `epic <done>/<total>` over its children from the hub's rollup, else from the listed children. An incoming epic never counts as waiting on us. `--only epics` and `--only no-epic` narrow the rows; the counters still cover all Dispatches. `--json` rows add `kind`, `parent_id`, `parent_title`, `release_line`, `progress` and `grouped` when the hub sends them.
- **Runner notices name the epic.** With `nexus dispatch runner titles on`, a notice for a Dispatch in an epic ends with the epic's title, fenced as data like the Dispatch title. Without titles nothing changes.
- **A gateway start is refused when the bound key can no longer pay.** When Nexus reports the start gate reason `gateway_source_unusable` (the bound key was revoked, disabled or not verified, no binding is left, or the managed fallback cannot pay here), `nexus run` and `nexus actors run` stop with "the key that pays for this project on the Nexus Gateway can no longer pay, so no payer is confirmed" and point to verifying the key again or binding another one; `nexus pull` warns the same way. The backend's message and hint for the warning code `gateway_source_unusable` are quoted like those for an open binding.
- **Machine-readable output for `nexus preflight`, `nexus status` and `nexus run --dry-run`.** `--json` prints exactly one object on stdout (`nexus.cli.preflight.v1`, `nexus.cli.status.v1`, `nexus.cli.run.v1`) and sends all other text to stderr. Common fields: `schema`, `cli_version`, `project_id`, `start_gate` as Nexus sent it, `decision` (`start`, `refuse`, `unknown`), `checks` (`id`, `status`, `message`), `exit_code` and `error`. `nexus run --dry-run --json` asks Nexus, decides the start gate and resolves the workspace without starting anything. `nexus preflight` now also checks the start gate. An error that ends the command early still prints one object, with `error` and the exit code.
- **The three commands use fixed exit codes, with and without `--json`.** 20 not linked or not logged in (also when Nexus refuses the token), 30 Nexus not reachable, 10 refused by the start gate, 11 a check failed, 0 ready, 1 unexpected error. Documented in `--help` and the manual pages.
- **`NEXUS_TOKEN` logs in like `NEXUS_PRIVATE_TOKEN`.** No credentials file is needed; repository env files cannot set it.
- **`nexus pull` and `nexus init` keep the review bot config in step with the project.** When the project's PR review settings name CodeRabbit and manage its config, `reviews.auto_review` in `.coderabbit.yaml` (else `.coderabbit.yml`) gets `enabled` and `labels` for the review mode: `release_merges` sets `enabled: true` with `labels: ["review"]`, `all_prs` sets `enabled: true` with `labels: ["!skip-review"]`, `on_request` and `off` set `enabled: false` and drop `labels`. Comments (also those next to `labels`), key order and all other settings stay; a missing file is created with only this block, and the file is replaced only after the new content is fully written. A YAML parser checks every result before it is written: it must hold exactly the wanted values and equal the original in everything else, or the file is left as it is with a note. The pull output reports created, updated or unchanged; shapes that cannot be edited safely are left alone with a note. Without config management the file is never touched.

### Changed
- **The event feed accepts `parent_changed`.** Moving a Dispatch into or out of an epic is read without error and raises no notice. Hubs without the work hierarchy keep working as before.
- **`nexus status` exits 11 instead of 1 when changes are pending.** It exits 20 outside a linked workspace or without login (was 0), and 10 when the start gate refuses, including an answer from Nexus without a start gate (`nexus run` refuses that start). Its JSON keeps the earlier fields and adds the common ones.
- **`nexus preflight` exits non-zero when something is not ready.** A failed check exits 11, a refusing start gate 10 (also an answer without a start gate), Nexus not reachable 30, nothing linked or not logged in 20; it always exited 0 before.
- **A `nexus run` refused by the start gate exits 10 instead of 1.** Without login it exits 20, and so does `nexus run --dry-run` outside a linked workspace. A dry run also reports a refused token (20) or an unreachable Nexus (30) when the recorded gate would let a real start go ahead offline.
- **HTTP 502, 503 and 504 count as Nexus not reachable.** They exit 30 like a missing answer.

### Tests
- Unit tests for epic grouping and progress (hub rollup and local fallback), the incoming epic, the `--only` filter, rows from older hubs, chip sanitising, `parent_changed` events and the epic title in notices.
- Unit and functional tests for the `gateway_source_unusable` refusal of `nexus run` and `nexus actors run`, its fix text and the quoted backend warning.
- Functional tests for `run --dry-run --json` (open binding and unreadable setup steps exit 10, a direct-provider project exits 0 with `decision: start`, an unavailable hub exits 30, an unlinked workspace or missing token exits 20 in both output modes, `NEXUS_TOKEN`, a setup error still prints one object), `status --json` and `preflight --json` (an answer without a start gate exits 10, a refused token 20, a pending change 11); unit tests for the exit code order, the decision and the report shape.
- Unit tests for the review bot config edit (keeping comments and other keys, label comments, block and flow label lists, missing blocks, equal values in other quotes but not with other spaces inside quotes, document markers, root shapes, anchored and multi-line labels, a dangling `.yaml` link, the atomic write) and functional tests for `nexus pull` with a managed, unmanaged and missing config.

## [0.55.0-rc.1] - 2026-12-09

### Changed
- **A start on the Nexus Gateway path needs a current answer from Nexus.** `nexus run` and `nexus actors run` only start a gateway project when the export answered in this run carries a start gate that allows it. Without one (`--no-db`, Nexus not reachable, or a Nexus that does not report a start gate yet) a gateway start is refused with the reason, and so is a project whose execution path is not known; a cached gate no longer allows a gateway start. The gate recorded by the last pull or online run only lets a project on another path start, with a line such as `starting on direct_provider as of the last answer from Nexus (<time>)`. An answer without a start gate clears the recorded one. `nexus actors run` now asks Nexus itself instead of reading only the cache, and a local lane always needs a current answer. The start gate's `decided_at` time is read when Nexus sends it. A blocked gate that names no path counts as a gateway gate, an answer that cannot be recorded in `.nexus/config.toml` refuses the start, and an unreadable config no longer skips the check.

### Tests
- Unit and functional tests for the start gate decision: a current blocked or allowed gateway gate, an answer without a gate, a failed export with a cached gateway or direct gate, no recorded gate, and `nexus actors run` with and without a current answer.

## [0.54.0] - 2026-12-08

### Changed
- **The start gate fails closed.** A linked workspace with no start gate recorded (last pulled by an earlier nexus) refuses an offline `nexus run` or `nexus actors run` (`--no-db`, or Nexus not reachable) and asks for `nexus pull`; an online `nexus run` asks Nexus and records the answer. An answer from a backend that does not report a start gate is now recorded as not blocked, so such projects still start offline. A refused start quotes the backend's own message and hint (`gateway_binding_open`, `gateway_start_unverified`) when the run could ask it.

### Removed
- **The `--chrome` launch handling.** The browser tool is now a per-user hub setting delivered through the generated Claude Code settings and `.mcp.json`, and the backend no longer sends `--chrome`. `nexus run` no longer passes `run_target.tool_args` to Claude Code (an entry a backend still sends is shown as ignored in the `Tool args` warning), and the `Chrome` pre-launch row, the claude info line in `nexus doctor` and its `claude_chrome` JSON field are gone. Layouts are still started as written.

### Fixed
- **The devbox restart of `nexus run` explains its wait and keeps the shell.** Before `nexus run` restarts itself in devbox it says that devbox first checks or installs its packages, which can take minutes, so the silent `Ensuring packages are installed` phase no longer looks like a hang. When `devbox run` starts the restarted run without `SHELL`, zellij and the tool get the shell of the original run instead of falling back to `/bin/sh`.

### Tests
- Unit and functional tests for the unknown start gate (offline refusal, online recovery, older backends) and the quoted backend message and hint.

## [0.53.0] - 2026-12-08

### Added
- **`nexus push` no longer overwrites workspace fork changes made since the last pull.** `nexus pull` (and `nexus init`) records the fork it synced with, its id and content revision, in `.nexus/workspace-base.json` (git-excluded, removed by `nexus deinit`), and `nexus push` sends it as base. When the fork was edited in the hub or replaced by a push from another machine since, the hub refuses the push: nothing is sent or retried, and the message names the active fork, whether it was edited in the hub or pushed from another machine and when, and the two ways on (`nexus pull` first, or `nexus push --force`). `--dry-run` already warns about it. A pull that keeps the local version of a file the fork changed keeps the previous base and says so. A successful push records the new fork as base and the pushed files as synced, so a second push without a pull in between works instead of reporting the own push as a backend change. Without a recorded base (last pull by an older `nexus`) the push goes without the check and says so; hubs without fork revisions keep the previous behavior. A pending blueprint update reported by the hub after a push is pointed out.
- **`nexus push --force`** replaces the active fork even if it changed since the last pull, after a confirmation unless `--yes` is given or the session is non-interactive. It does not settle a file changed locally and in the hub; such a push stops with a hint instead of reporting nothing to push.
- **Blocked gateway starts are refused.** When the backend reports that an agent start on the Nexus Gateway path is blocked (the gateway key binding is still open, or the setup steps cannot be read), `nexus pull` still writes the files and warns with the reason and where to fix it, and `nexus run` (every workspace variant) and `nexus actors run` stop with a non-zero exit and the same message. The decision uses the freshest answer: the run's own export, else the one cached by the last pull in `.nexus/config.toml`. A backend that does not report a start gate blocks nothing; its export warnings are shown as before.

### Fixed
- **Local-lane actors start more reliably.** `nexus run --actor-panes` adds the `actors` tab inside the parsed `layout` node instead of before the file's last closing brace, so a brace in a trailing comment or string no longer misplaces it; a layout without tabs gets its panes wrapped into a first tab, and a layout that cannot be extended safely starts unchanged with a warning. `nexus actors run` reports a failed backend refresh with the cached actors instead of claiming the project has none, and a confirmed empty export no longer falls back to a stale cache. A gateway URL with a query or fragment is refused, since endpoint paths are appended to it.

- **Server exclude entries only hide the workspace's own paths.** In a workspace at the repository's top level, the entries of the managed blocks in `.git/info/exclude` (server paths and machine-local scripts) are now written anchored (`/.vault`, `/devbox.json`), and `nexus pull --untrack-shadowed` uses the same anchored patterns. Before, an entry without a slash such as `.vault` also hid a folder of the same name deeper in the repository (`infra/.vault/`), so new files there were ignored by git, and `nexus pull` and `nexus status` reported the path as excluded but still tracked when such a folder held tracked files. A workspace below the top level, or one whose place in the repository cannot be told, still writes its entries as sent, because the blocks are shared by every workspace in the repository; `**/` entries stay as sent. An older unanchored block is rewritten on the next pull without being reported as a change.

### Tests
- Functional tests for the push check: base sent after a pull and updated by a push, a second push without a pull, refusals after a push from another machine and after a hub edit, `--force`, a hub without revisions, a workspace without a recorded base, a pull keeping a file the fork changed, and `--force` with a pending conflict; unit tests for the request body, the base file and the refusal message.
- Unit tests for the local lane: layout extension with braces in comments and strings, layouts without tabs, layouts left alone, the generated workspace layout, gateway URLs with query or fragment, the failed-refresh message, and the fresh export when the cache write fails.
- Functional tests for the start gate: a blocked gateway start warned by `nexus pull` and refused by `nexus run` online and offline, lifted by a later pull or by the run's own export, and other execution paths and older backends left alone.
- Unit tests for anchored exclude entries: a tracked folder of the same name deeper in the repository, an older unanchored block, a workspace below the top level, `**/` entries, and untracking with a same-named file deeper in the repository.

## [0.52.1] - 2026-12-04

### Fixed
- **Shadowed projects keep tracked devbox files as committed.** A git exclude does not cover tracked files, so `nexus pull` no longer writes the Nexus version of `devbox.json` or a devbox script over a file git tracks with different committed content when the project is shadowed (level `ai` or `nexus`, or the devbox files shadowed). The file is kept with a `kept:` line and listed at the end, also with `-y`; `--force` still writes it. A working copy that already carries an earlier Nexus version is kept too, with a hint to `git diff` and `git restore`. `nexus pull --dry-run` shows such files as `KEEP tracked, shadowed project`. A devbox file that is a symlink is checked against the tracked file it points to.

- **Claude Code Experience files keep operator data.** An existing CCX lock that cannot be read stops the pull with its path instead of being replaced by an empty lock, and an unreadable CCX file is no longer planned as new or dropped as an orphan. Without `--force` or `--force-unmanaged`, each file is read again right before it is written, taken over or deleted, so a file saved during the pull is kept; a file that can no longer be read stops the pull with its path. Content refused at the consent prompt and existing protected files such as `.env` are no longer taken over as managed, and protected files are never deleted as orphans. A pull that stops on a write error records the files it already wrote, so a retry with a newer revision updates them without `--force`. `nexus status` lists an unreadable CCX file or lock as unreadable and still compares the other files. The CCX reconciliation of a pull runs off the async runtime.

- **The Claude Code projection keeps operator settings.** A `.claude/settings.json` that is not valid JSON is left untouched with a hint instead of being replaced by a new object, and settings are written through a temporary file, so a failed write keeps the old file and its permissions. A failed agent-file export no longer removes the managed hooks, settings keys or lane delegates, and no agent file or CCX file is written over `.claude/settings.json` (also through a symlinked path) or deletes it as an orphan. A suppressed co-author trailer also empties `attribution.commit`, and an explicit opt-in removes an empty one. An adapter that stops registering for an event or matcher loses that registration (its script is deleted only after `settings.json` is written), and a hook running a longer script name (`guard.mjs.bak`) no longer hides the registration of `guard.mjs`. The `CLAUDE.md` managed block is only replaced between exactly one pair of markers and not written when the block quotes a marker. Skill frontmatter with CRLF line endings is recognized, a resource named `skill.md` no longer overwrites `SKILL.md`, descriptions with control characters stay one valid YAML scalar, and only skill and agent files actually written are recorded. A delegate of a gateway-lane actor dropped together with a project restriction is removed.

- **Hooks and settings the operator already had are no longer removed.** The CCX lock records only the hook registrations and the `.claude/settings.json` values, array entries and keyed-map entries Nexus actually wrote, instead of everything the export requested. An operator's own hook for a Nexus adapter script (another matcher, its own timeout, or an identical entry) is no longer rewritten or recorded, and an identical setting such as an enabled plugin stays when the export stops sending it. Hooks Nexus inserted are only removed while unchanged; a backend matcher or timeout change replaces such an entry. A withdrawn adapter's script stays while a hook still runs it. Switching the runtime or `nexus deinit` without `--force` also keeps a Nexus hook the operator edited, and every hook script a kept hook still runs (listed as kept). Records written by an older CLI are kept rather than removed (also on a runtime switch), except for a hook the adapter still sends in its exact form, which is taken over, and settings of a key the export still manages: an entry it still sends is taken over, one it no longer sends is removed (so `.env` read rules leave once a project allows reading them). `nexus deinit` and `--force` still remove what such a lock records.

- **Managed plugin installs check the Claude Code version and the marketplace registration.** On a Claude Code too old for `plugin install --json` (before 2.1.268) or `plugin marketplace add --json` (before 2.1.287), the plugin or marketplace is reported with the minimum version instead of a failed call. When the marketplace registrations cannot be listed, a declared marketplace is not added or installed from, since its source and ref cannot be confirmed. `nexus status` shows a plugin installed under its legacy name (without marketplace) with an unknown scope, as the sync already counts it as present.

### Tests
- Unit tests for older settings records of a still managed key: removed when the export stops sending them (operator entries and later operator additions stay, keys no longer managed are kept), and taken over while still sent.
- Unit tests for the plugin sync: a Claude Code below each `--json` minimum, unavailable marketplace registrations, and the status scope of legacy and exact plugin ids.
- Unit tests for hook and settings ownership: an operator hook with its own timeout, an identical operator hook and its script, records from an older lock, a timeout change, settings values the operator already had, the projection cleanup of an edited hook with and without `--force` (also a later forced cleanup), a rewritten hook command that names the script, and records from an older lock on a runtime switch and on `nexus deinit`.
- Unit tests for the Claude Code projection: invalid and failed settings writes, failed exports, commit attribution, retired hook events, partial script names, managed-block markers, CRLF frontmatter, reserved skill names, YAML escaping, skipped skill paths and dropped lane delegates.
- Unit tests for the CCX lock and file reconciliation: unreadable lock and files, files changed between planning and writing, refused content, protected files, and the retry after a partial failure.
- Functional tests for a shadowed project with a tracked devbox script (kept with `-y`, previewed by the dry run, written only with `--force`, uncommitted Nexus content kept with the restore hint) and for the unchanged update of delivered tracked files without shadow.

## [0.52.0] - 2026-11-24

### Fixed

- **`nexus status` sees what `nexus pull` would do.** It resolves the runtime the same way (agent-file export, project detail, then the cached owner), uses the same agentic root and runtime path rule (agent files under a legacy `.claude` root are reported), includes the native Claude Code skill files, and falls back to the legacy workspace export when the fork export fails. A workspace file whose backend version could not be fetched shows "backend version unavailable" instead of a diff against an empty file.
- **`nexus pull` keeps the cached Claude Code runtime when the backend cannot report the owner.** It no longer renders the OpenCode projection for a Claude Code workspace while the project detail is unreachable.
- **The vault setup keeps `.gitignore` byte for byte.** The ignore entry is appended; a file that is not UTF-8 is no longer rewritten (and its rules lost), and a file that cannot be read is left alone.
- **One command that changes a workspace at a time.** `nexus pull`, `push`, `reset`, `stash save`/`pop` and `deinit` share one workspace lock, taken before anything is written (for pull, before anything is fetched); a second one started meanwhile stops with a hint to try again, so no command checks a file or record another one is changing, plans from half-written records, or applies an older export over a newer delivery. A dry run takes no lock. File locks are released explicitly, also while a child process started meanwhile still holds a copy of the lock file.
- **`nexus status` names why an unreadable file cannot be read.**
- **A local script recreated while pull removes it stays excluded from Git.** Its rule in `.git/info/exclude` is kept when the file is back on disk after the removal.
- **The commit-msg hook follows `git commit --cleanup=<mode>`.** It reads the mode from the `git commit` command line where the platform shows it, so a comment line that `--cleanup=whitespace` keeps in the editor flow is checked too.
- **Updating project tokens no longer holds up other async work** while it waits for the token store lock.
- **A dropped file is removed only inside the workspace,** checked again right before the removal: a directory that became a link out of the workspace or into `.git` keeps the file and its record.
- **`opencode.json` saved during a pull is kept.** If the file changed while pull merged its keys, it is left as saved and the next pull merges again; a file that cannot be parsed is always reported.
- **`nexus init` resolves the agent owner like `nexus pull`:** the agent-file export first, then the project detail, then the owner cached by an earlier run.
- **`nexus init` writes directives in the same format as `nexus pull`** and records them, so `nexus status` tells a local edit from a new backend version.
- **A failed or empty plugin download in `nexus init` keeps the installed plugin** instead of replacing it with an empty file.
- **`nexus init` writes the project name and id as quoted TOML strings,** so a name with quotes, backslashes or line breaks cannot break `.nexus/config.toml` or add keys.
- **`nexus init` adds a Claude Code MCP server that differs only in its arguments** (several servers started through `npx`) instead of skipping it as a duplicate.
- **The consent review offers the full diff** when an executable item's diff is longer than the 80-line preview, before asking whether to install it.
- **`nexus deinit` keeps edited and foreign files under `.nexus/`.** It removed the agentic root's entries wholesale; now Nexus state (`generated/`, the sync manifest) goes, a file goes only when it is what Nexus recorded (or the task snapshot at the top of the root), and edited files, files Nexus did not write and links stay and are listed as kept. Directories left empty are removed.
- **Removing records never creates a manifest.** A cleanup or `nexus deinit` on a workspace without a sync or pull manifest no longer leaves an empty manifest and its lock file behind.
- **`nexus shadow on --untrack` removes only what stays hidden.** An agentic or nexus switch untracks only agentic paths (personal files such as `.env.nexus.local` stay tracked), a file a `.gitignore` negation re-includes and staged content with neither a commit nor a work tree copy keep their index entries, git's refusal names the files, the tracked-file hint offers only the Nexus command, and a refusal of one target no longer skips the other selected targets. `scripts/devbox/**` and similar spellings count as workspace paths (a leading `**/` does not).
- **Shadow mode reports an exclude file it cannot read.** `nexus shadow off` and the status no longer read an unreadable `info/exclude` as "not enabled", and `nexus pull` skips machine-local scripts when their exclude rule cannot be written.
- **An old shadow guard cache is removed only after the hook moved on,** never when git tracks it, a hook was left alone, the new cache could not be written, or both paths name the same file. A failed cache write, or a cache git tracks, leaves the hook unchanged; the hook falls back to the old cache in a linked worktree that was not pulled since.
- **`nexus shadow on` fails when `.git/info/exclude` cannot be updated,** after switching the other targets, and says that the server setting changed.
- **`nexus shadow on` only takes files out of the git index with `--untrack`.** Files that were only staged stay staged and are listed in the hint, like committed ones.
- **`--untrack` selects files as git applies the exclude rules and only for the switched targets.** `.claude/` also covers a nested `sub/.claude/`; names with non-ASCII characters are passed back to git unchanged; `--target workspace` no longer untracks agentic files; a file git refuses to untrack is reported with a non-zero exit instead of being skipped silently.
- **`nexus shadow` never replaces an exclude file it cannot read, and does not untrack after a failed write.** Only a missing `.git/info/exclude` counts as empty; one that cannot be read or is not UTF-8 is left unchanged and reported.
- **`nexus shadow` resolves the repository through git.** A submodule (where `.git` is a file) gets its own repository's exclude file instead of the enclosing repository's; linked worktrees share their repository's `info/exclude`, so a switch in one worktree applies to its sibling worktrees too.
- **`nexus shadow check` finds the cached rules for any agentic root.** The guard is cached under `.nexus/generated/` whatever the agentic root, so the offline check runs the rules `nexus pull` cached.

- **A dropped Zellij config is removed only when that is safe.** A file that cannot be read keeps its pull-manifest record and is reported (only a missing file is forgotten silently), and the path is checked again right before the removal, so a parent that became a link out of the workspace is never followed.
- **`nexus pull` reports a workspace record it could not save** (manifest locked past the wait, or broken) with the path and a hint to pull again, instead of keeping the previous hash silently.
- **`nexus shadow check` no longer reports clean when git cannot read the index or history.** An unreadable index or commit history makes the check fail with a non-zero exit instead of passing with nothing scanned.
- **The shadow guard commit-msg hook checks the message git will store.** Comment lines are skipped only in the editor flow and when the configured cleanup strips them (`commit.cleanup`, `core.commentChar`); with `-m` or `-F` every line is checked, and only the complete scissors line cuts the message. An unreadable branch reference is no longer taken for an empty history.
- **The shadow guard hook leaves tracked hooks alone, also when deleted locally.** Tracking is checked before the file is read; an existing hook moved aside for chaining is excluded from git before it is moved (a hook left to a hook manager is not excluded), a hooks path through the git directory (`.git/../.githooks`) is resolved first, and a hook without its executable bit is repaired and no longer reported as installed.
- **Shadow guard git calls ignore repository overrides in the environment.** `GIT_DIR`, `GIT_INDEX_FILE` and similar variables from a hook or shell no longer redirect the checks to another repository or index.
- **`nexus stash` keeps local edits recoverable.** Each save gets its own directory (two saves in one second no longer share one), the saved files live under `files/` apart from the metadata (an agent file named `stash.json` is no longer replaced by it), and executable workspace scripts are restored executable. `pop` checks every file first and keeps the stash, changing nothing, when one cannot be restored; a failed write keeps it too and names what was and was not restored. A final newline that pull added is no longer stashed as an edit. Stashes of older versions still restore.
- **Remote marketplaces with a custom catalog path are usable.** A `github` or `git` marketplace declared with a catalog `path` is now matched against the stored registration of the agent CLI, which keeps that path; plugins from it are installed and updated again. A registration of another catalog, repository or checkout, a path leaving the checkout, or a missing record still fails closed.
- **`nexus reload -y` keeps edited Claude Code files.** `-y` no longer counts as `--force` for edited locked Claude Code files and modified leftovers; only `--force` or `--force-unmanaged` replaces or removes them, as in `nexus pull`. Other files follow pull's `-y` handling.
- **`nexus reload` compares what pull changed.** It snapshots the agentic root that pull selects from the export (not always `.nexus`) and uses it for the plugin step; files are compared by their bytes, so a change in a non-UTF-8 file is not missed.
- **Plugin changes in `nexus reload` are reported only when known.** An unavailable plugin list is no longer read as empty (which reported every plugin as new) and no longer ends in "the running session is up to date", and installations of one plugin at user and project scope are compared separately.
- **`nexus push <path>` pushes only what it names.** Devbox files outside the selection keep their version from the current fork instead of carrying other local edits into the new fork; when the fork cannot be read, a selective push stops.
- **`nexus reset` restores executable scripts executable** and keeps the ownership record of a Claude Code file it could not remove (a file already gone counts as removed).
- **`.nexus/config.toml` keeps what Nexus does not know.** Saving the project config (link, unlink, the cached agent owner and run target) keeps unknown tables and keys, also inside `[project]`, and replaces the file atomically; a file that does not parse is no longer overwritten.
- **Broken credential files are reported.** A project or global `credentials.toml` that cannot be read or parsed is named in a warning instead of being treated as "not logged in", and a broken project login no longer falls back to the global account silently. A project token store that cannot be read is reported by the local lane instead of asking for a new link.
- **Project token changes no longer overwrite each other.** `nexus project link`, `rotate` and `unlink` change `project-tokens.toml` under an exclusive lock and re-read it first, so a concurrent command for another project keeps its entry; `unlink` removes only the token it revoked.
- **`generated_at` is ignored only in the front matter.** A `generated_at:` line in the body of an agent file is content again, and a re-stamped `generated_at` together with a changed final newline no longer shows as a local edit.
- **`nexus pull` names a stale cached run target.** When the cached agent owner or run target in `.nexus/config.toml` cannot be updated, pull says which one, each on its own.
- **`nexus auth status` tells a rejected token from an unreachable hub.** Only a token the hub rejects is reported as invalid; a connection or other failure says the token could not be verified.
- **`nexus config show` lists every effective setting with its source per key.** `check_updates`, `mcp_source`, `run.default_tool` and `run.launch_countdown_secs` are shown too, and a key the global file leaves out is reported as `default` instead of `global`.
- **Local commands work with an unapproved repository API URL.** `nexus status --agents`, `nexus stash` and the commit-message check of shadow mode never send a token, so the API trust check no longer blocks them.
- **The Dispatch runner retries a Dispatch it could not read.** Only a Dispatch that is gone or not readable for the token is announced without its title; a failed or incomplete read stops the poll before the cursor moves, so the next poll tries again.
- **`nexus deinit` removes only what Nexus wrote.** It uses the same ownership checks as the projection cleanup of `nexus pull`: unchanged Nexus files go, edited ones and files Nexus did not write stay, shared files such as `.claude/settings.json`, `.mcp.json`, `opencode.json` and `CLAUDE.md` lose only their Nexus parts, and directories go only when empty. The ownership marker counts only in a file's front matter, and a marker file outside the projection is removed only when its content matches what Nexus recorded. `.nexus/config.toml`, saved stashes and the files the cleanup keeps (inside `.nexus` too) stay. In `.git/info/exclude` only the rules `nexus init` writes are removed; `init` now closes its block so rules added after it stay.
- **The projection cleanup keeps what it cannot attribute to Nexus.** An `opencode.json` without a Nexus record or `nexus` server, a customized `.opencode/.gitignore`, an edited routing file, an MCP server the operator redefined under a Nexus name, settings containers that were empty before and a `CLAUDE.md` that was blank already are left alone without `--force`; a subtree holding a kept path is never removed whole. With `--force` modified Nexus files go even when their directory stays. Edited managed settings keep their lock entry, so a later `--force` still recognizes them.
- **An interrupted projection cleanup keeps its records consistent.** Records of files already removed are pruned even when a later step fails, a file already gone counts as removed, rewrites replace files atomically with their permissions (the temporary file is never readable by others), directories left empty by a removed subtree are pruned, and the `--force` hint is no longer shown for paths kept because they cross a symlink or hold a nested repository.
- **`nexus pull` never mistakes an unreadable file for a missing one.** Workspace files, skills, generated files and Claude Code workspace files that cannot be read are kept with their records and reported, instead of being replaced as new or forgotten as gone; the dry run reports unreadable workspace files and dropped skills. An unreadable file is listed apart from local edits, with a hint to restore read access instead of using `--force`.
- **`nexus pull` re-checks files right before it changes them.** A generated file edited while the overwrite prompt was open, and a dropped skill or workspace file edited after it was planned for removal, are kept.
- **Plugin downloads that fail keep the installed plugin.** An empty or interrupted download no longer replaces an OpenCode plugin with an empty file.
- **Unchanged workspace scripts get their executable bit back,** and a script is recorded only once its mode is set.
- **`opencode.json` keeps the operator's settings.** Without `--force`, pull updates only the keys Nexus writes (theme and other settings stay), leaves a file that cannot be parsed alone, and reconciles a changed default model or agent.
- **`-y` no longer replaces `.mcp.json` or `opencode.json`.** Locally added MCP servers stay; only `--force` or `--force-unmanaged` rebuilds the files.
- **`nexus pull` removes a dropped file only in the state it approved.** The removal compares the file and its record with the hash the plan was made from; a file changed in between is kept and reported, an unreadable one is named with its error. The output shows what was actually done, and a kept local script stays git-excluded.
- **`nexus pull --scope` covers every part a scope writes.** `--scope workspace` applies the server's git excludes; Claude Code's `.claude/skills/` copies follow the `skills` scope; the dry run previews only the selected scopes, falls back to the legacy workspace export, and shows directives, the task snapshot and executable-bit repairs with the same decisions as the pull (a target the pull would refuse is shown as skipped). Only the selected scopes are offered for consent.
- **A declined or unusable `opencode.json` stays untouched.** The removal of unused MCP environment keys waits for the confirmation, and the Claude Code projection is kept while `opencode.json` could not be written.
- **Executable-bit repair keeps file permissions.** Execute bits are added only where read bits are set (`0600` becomes `0700`); a script whose mode cannot be changed is reported and the pull continues.
- **`TASKS.md` is cleared only when Nexus wrote it**, and is never written outside the workspace or through a symlink, neither as the file nor as a directory on the way (also one pointing inside the workspace).
- **Prerequisite checks time out after 5 seconds** instead of stalling the pull.
- **An unreadable generated file is not offered for overwriting,** and a failed confirmation keeps the modified files.
- **`nexus pull` keeps what changed while it ran.** A workspace file is read again right before it is replaced and a dropped file right before it is removed, so a save made during the git check, a prompt or a network call is kept (a save in the moment between that check and the write is not covered), a dropped file back on disk keeps its record, a record re-written by another pull is not dropped, and a failed removal no longer hides the ones done before it. A dropped Zellij config that cannot be read keeps its record.
- **Claude Code's `.claude/skills/` copies keep local edits without `--force`,** like the other generated skill files.
- **`nexus pull --scope tasks` and `--scope workspace` no longer need the skills export,** and the GitHub account step runs only with the `agents` scope.
- **`nexus status` reports an unreadable dropped skill as unreadable** instead of as edited.
- **`nexus pull --scope` limits what is written.** Skills, directives, agent files (with runtime configs, plugins and the projection cleanup) and tasks are written only when their scope is selected.
- **`TASKS.md` is refreshed when the last open task closes,** instead of listing it on.
- **Concurrent runs no longer overwrite each other's file records.** The sync manifest and the pull manifest are updated under a lock, re-read before each change and replaced atomically; a record file that cannot be parsed is reported instead of being reset to empty.
- **`nexus push` stops instead of publishing an incomplete fork.** A workspace file to push that cannot be read, or a current fork that cannot be fetched (other than "no fork yet"), stops the push with nothing published (generated scripts, which are never pushed, are skipped, and so are files the fork dropped unless they are named). A file unchanged locally whose fork version is newer goes into the new fork with the fork version instead of the stale local copy.
- **A pushed agent file updates only its own record.** After `nexus push <file>` the new hash is recorded only if the record still names the uploaded file and version; otherwise pull is suggested.
- **Optional fields are left out of requests.** The runner registration omits an unknown runtime version, and actor imports omit unset description, routing and profile fields instead of sending `null`.

### Tests

- **Functional tests run the real `nexus` binary** against a local fake backend in a temporary git workspace with its own home directory: pull (first pull, idempotence, dry run, local edits, dropped files, consent, scopes, task snapshot, user-managed directives, `opencode.json` settings, broken and unreadable files), push, status (including the legacy export fallback), diff, reset, stash, deinit, shadow and init.

## [0.51.0] - 2026-11-24

### Security
- **The API URL checked for trust is the one used.** The trust check reads the project config once and every command uses that URL, so a config changed after the check cannot send the token to an unchecked host.
- **Typed tokens are always masked.** `nexus login` masks typed input also when stdout is redirected (the prompt moves to stderr) and refuses to read from a terminal it cannot mask on; piped input works as before.
- **No credentials in URLs.** The API client refuses an API URL with a user name or password and never prints one; marketplace sources with credentials are rejected before they reach `claude` arguments (`git@host:repo` stays allowed).
- **The Sentry live check reads only `SENTRY_*` variables**, so a hub setting cannot make it send another secret.
- **`nexus project unlink` keeps unconfirmed revocations.** When the hub does not confirm a revocation, the token id is kept (ids only) and the next `unlink` retries it; the command reports the incomplete remote cleanup instead of succeeding.
- **Zellij config backups are private and never overwritten.** A backup is created owner-only with a new name when one exists, and an unreadable config is no longer treated as missing.
- **Credential and state files are written atomically and owner-only.** Credentials, project tokens, the global config and the Dispatch runner files go through a new temporary file (created exclusively with mode 0600) that replaces the old file in one step. An existing file with wider permissions no longer keeps them, a symlink at the destination is replaced instead of written through, and a failed save leaves the previous file intact.
- **Tokens no longer appear in debug output.** The API token echoed by the export, the runner registration token and project inference tokens print as `[REDACTED]` in `Debug` output.
- **`nexus login` refuses unsafe local destinations.** Without `--global`, login stops before asking for the token when `.nexus/credentials.toml` is tracked by git or `.nexus` is a symlink, and names the fix. A local credentials file whose loose permissions cannot be tightened to 0600 is ignored with a warning instead of being read.
- **Token-bearing workspace files are excluded from git before they are written.** `.mcp.json`, `opencode.json` and `.env.nexus.local` are listed in `.git/info/exclude` first and then written atomically with mode 0600. A symlink at the destination and a failed exclude update stop the write; `nexus project link` and `rotate` refuse a git-tracked `.env.nexus.local`.
- **Project tokens stay with their project.** `nexus project rotate` and `unlink` with `--project-id` of another project no longer change the current workspace's `.env.nexus.local`, and `rotate --finalize` refuses while the workspace still holds the previous token. The local-lane cache records its project, so a cache from before a relink never decides where the project token is sent.
- **Per-project GitHub profiles never act as the wrong account.** `nexus run` uses a cached profile login only when it is the expected user (otherwise the environment stays untouched with a login hint), removes `GH_TOKEN`, `GITHUB_TOKEN` and their Enterprise variants also when they come from `.env.nexus.local`, and the git credential helper runs `gh` without them. Seeding from the keyring reads only the secure credential store (`gh auth token --secure-storage`).
- **The env preview masks every value from `.env.nexus.local`.** `--show-env` and `--dry-run` no longer print secrets-file values whose names do not look secret, such as a database URL.
- **Local lane: no credentials in gateway URLs, only project tokens in doctor.** Gateway URLs with a user name or password are refused and shown masked; `nexus doctor` no longer sends a value that is not a project token (`nxs_proj_*`) to the gateway; per-run settings files are created exclusively with a name independent of the actor.
- **Consent covers more of what is written.** Plugins and marketplaces sent as single dotted settings keys (`enabledPlugins.<id>`) need consent like a managed map; an MCP server is approved per destination (`.mcp.json` and `opencode.json` separately); a hook moved to another path asks again; a missing hook matcher and a literal `-` read differently in the prompt; the prompt never reads a target outside the workspace or behind a symlink. Existing approvals of MCP servers and hooks are asked once more.
- **Consent before every install path.** `nexus pull` installs the shadow guard `commit-msg` hook, and downloads registry plugins, only after consent or `--trust` (a plugin file refused as an agent file is not fetched from the registry instead); `nexus init` asks before writing `[mcp_extra]` servers and installing `[plugins]` from `.nexus/config.toml` and drops refused environment variables from them; `nexus reset` asks before writing executable content (`-y` only skips the discard confirmation); an identical script adopted by `nexus init` keeps its file mode. An explicit `nexus shadow` command still installs the hook directly.
- **Backend launch choices and plugin updates need approval.** `nexus run` starts only known tools from `run_target` (others need `--tool`) and uses a `run_target` layout or Zellij config only while it is on disk as approved; `-y` restarts in devbox only when `devbox.json` is approved as it is; a plugin update to a newer version is asked once per version (deferred without a terminal); a marketplace registered from another source or ref than declared is never installed or updated from.
- **No GitHub login import without an answer.** `nexus run` imports a keyring login into an empty gh profile only after a typed confirmation on a terminal (or `--yes`); closed or piped stdin declines.
- **Fixed write destinations stay in the workspace.** `nexus pull` and `nexus init` check the plugin env files, actor profiles, routing tables, `.claude/settings.json`, `CLAUDE.md` and the CCX lock before reading or writing them: a symlink out of the workspace or into `.git` is refused. A symlink inside the workspace no longer turns a protected file (for example `.env.local`) into a writable alias.
- **The CCX lock is written through a fresh temporary file**, created exclusively next to the lock, so an existing path or a concurrent writer cannot redirect it.
- **Shared ignore rules are removed only after the local excludes are written.** When `.git/info/exclude` cannot be written, `.gitignore` keeps its entries.
- **A failed git check no longer counts as untracked.** When git cannot tell whether a project config or credentials file is tracked (git missing, broken repository, refused ownership), the file is treated as chosen by the repository: a pinned API URL needs approval and a local credential is not used.
- **Avatar downloads follow only allowed redirects.** Each redirect target passes the same host check as the avatar URL.
- **`.nexus/config.toml` stays in the workspace.** A config or `.nexus` directory that is a symlink out of the workspace or into `.git` is refused for reads and for the cached values `nexus pull` writes, with a warning.
- **Ids from the hub and the project config stay single path components.** The dispatch runner skips project ids that are not a plain name, and the local MCP cache tool reads only the linked project's own cache (no symlinks out of it).
- **`.vault/` is checked as a directory.** A rule set that ignores files in `.vault/` but reopens a subdirectory no longer counts as ignored; `nexus init` adds the directory exclusion.
- **Removals stay in the workspace.** `nexus pull` checks each CCX file again right before writing or deleting it; a path that changed into a symlink since planning is left alone. The projection cleanup never removes a directory holding a nested git repository, keeps paths through symlinks, and leaves a CCX lock reached through a symlink untouched (all reported). `nexus deinit` does not follow linked directories, removes a linked root as a link only, and skips paths through a symlink.
- **Scans and uploads read only workspace files.** `nexus import`, `nexus push`, `nexus diff` and the shadow guard scan skip files and directories that lead out of the workspace or into `.git` (symlinks included); push hashes and uploads the same set. The shadow guard reads tracked files without following symlinks and with the size limit enforced on the read, and caches the guard only inside the workspace. `nexus push` uploads an agent file only when its manifest path is the one shown.
- **Refused hook changes stay refused.** When a hook change is refused, the hook keeps the event registrations already in `.claude/settings.json`; proposed events are no longer registered. A refused hook without readable local settings is left out of the pull.
- **Plain text in terminal views and session notes.** `nexus dispatch status` strips control characters from the project name, runner state and note, and refresh errors. The `nexus reload` note to running sessions uses fixed instruction text with counts; changed instruction files appear only as a quoted list of plain paths, plugin versions not at all.
- **Lane cache stays in the workspace.** `nexus pull` no longer writes or removes the lane cache through a symlink, outside the workspace, or when git tracks it (reported).
- **Release integrity.** The installer stops when a release download or its checksum verification fails, instead of continuing or falling back to a source build. The release workflow grants repository write access only to the job that publishes, and pins every action to a full commit SHA.
- **No file content in TOML errors.** A config or token file that does not parse is reported with the parser message only; the offending source line (which may hold a token) is no longer printed.
- **Code signals stay off when the config cannot be read.** Automatic code-signal reports are skipped when the effective configuration fails to load, instead of falling back to defaults that enable them.

## [0.50.0] - 2026-11-22

### Changed
- **`nexus classification set --force` overrides the customer level.** `--force` is now sent to the hub, which takes the forced project level as the effective level and gateway class, also below the customer level. The plan shows the override switching on or off, `nexus classification` marks a forced project level (`override` in `--output json`), and setting the same level with `--force` still applies because the override changes. A later `set` without `--force` makes the customer level the floor again. Hubs without override support ignore the flag.

## [0.49.0] - 2026-11-22

### Added
- **Dispatch runner registration from `nexus run`.** When the dispatches pane is on and the `Dispatch manager` check warns that the runner is not registered or not bound to this project, `nexus run` offers to register it: Enter (or `-y`) runs `nexus dispatch runner register` with its defaults and shows the check again. A failed registration is a warning, not a stop; `--dry-run` and runs without a terminal never ask, and a project without linked projects is not asked either.

## [0.48.0] - 2026-11-22

### Added
- **Local vault for screenshots.** `nexus link` and `nexus init` create `.vault/` (with `screenshots/`) and make sure git ignores it: through `.gitignore`, or `.git/info/exclude` in shadowed projects and when the shadow level is unknown. Existing content is never touched; when git already tracks files under `.vault/`, nothing changes and a warning explains how to untrack them.
- **Devbox shell in the `nexus run` pre-launch check.** A workspace with `devbox.json` gets a `Devbox shell` row (active, active for another project, inactive). Outside any devbox shell, `nexus run` offers to restart itself inside it: Enter (or `-y`) runs the same command through `devbox run`, which loads the devbox packages and init hook. The restarted run never asks again; `--dry-run` and runs without a terminal never ask.

## [0.47.0] - 2026-11-20

### Added
- **Warnings for missing plugin programs.** When the backend lists programs that the project's enabled agent plugins need (`claude_plugin_requirements`, e.g. the language server of an LSP plugin), `nexus pull`, the `nexus run` preflight and `nexus doctor claude` look each one up on `PATH` and, in a devbox project, in the devbox profile. Each missing program gets one warning with the fix (`devbox add <package>`, or install it / disable the plugin). The start is never blocked; without the field nothing changes. `nexus doctor claude --output json` reports them as `plugin_programs`.

## [0.46.1] - 2026-11-20

### Changed
- **Claude in Chrome is marked experimental.** `nexus run` shows a `Chrome` info row in the pre-launch check when Claude Code starts with `--chrome`, and `nexus doctor claude` labels its hint line experimental. The browser tools depend on Chrome, the extension and the local setup, which the CLI does not check.

### Fixed
- **`nexus doctor claude`: Claude in Chrome detection.** The hint now follows the start `nexus run` would make, including the local `[run] workspace` and the plain fallback, and recognises `--chrome` also after other flags, after `exec`, with a full path to `claude` or in a `command="claude"` pane.

## [0.46.0] - 2026-11-20

### Added
- **Claude in Chrome from the workspace setting.** A plain `nexus run` start (no zellij) passes the backend's `run_target.tool_args` to `claude`, before the operator's own `-- <args>`. The CLI allows only `--chrome`; other entries are dropped with a warning. The zellij workspace keeps the claude pane command of the personal layout, including `--chrome`, when the actors tab or the dispatches pane is added. `nexus doctor claude` shows a hint line when the start uses `--chrome`.

### Changed
- **`nexus run -- <args>` in the zellij workspace.** Trailing arguments were appended to the zellij command line instead of reaching the tool. They are now ignored with a warning; `--plain` passes them to the tool.

## [0.45.1] - 2026-11-19

### Fixed
- **Dispatch runner: follow-ups from the requester reach the receiving session.** A reply, clarification or blocker the requesting project adds to an incoming Dispatch that is already acknowledged or in progress now raises a notice in the receiving project's sessions (`Nexus: <peer> added a <type> on Dispatch <id> you are working on.`). Before, only the requesting side heard about new messages, so new asks on a running Dispatch stayed silent until the next manual sweep. The creation message, the project's own messages and closed or cancelled Dispatches raise no notice.

## [0.45.0] - 2026-11-18

### Fixed
- **`nexus run` checks Claude Code before opening the workspace.** For Claude Code projects (and `--tool claude`) it resolves `claude` from `PATH`, then `~/.local/bin/claude` and `~/.claude/local/claude`, and runs `claude --version` with a 10-second limit. Missing or not runnable, it stops with a non-zero exit and the install command instead of opening a zellij session with failing panes. Found only outside `PATH`, it warns and puts that directory on `PATH` for the session. The check also runs with `--skip-checks`; `--skip-claude-check` turns it off for CI or headless use. `nexus doctor claude` uses the same lookup and reports a `claude` that does not run as missing.

## [0.44.0] - 2026-11-18

### Added
- **Local-lane usage per session.** `nexus actors run` (and the actor panes of `nexus run --actor-panes`) sends `x-nexus-session-id` with the gateway requests when you have an open Nexus session for the project at launch; on a `staging/release-X.Y.Z` branch the session of that release line is used. The gateway attributes the usage to that session. Without an open session the header is left out and a one-line hint is printed; `x-nexus-actor` is unchanged. The header is set when the actor starts, so a session opened later needs an actor restart.

## [0.43.0] - 2026-11-17

### Added
- **Code signals for project improvements.** `nexus link` and `nexus run` (at most once per 24 hours per project, in the background with a 3-second limit) send the hub a code-free summary of the repository: tracked marker files such as `Cargo.toml`, `package.json` or `Dockerfile` (up to three directories deep), file counts per extension (top 30), the number of tracked files and whether the repository holds anything besides Nexus-managed files. The hub suggests codebase tags, language-server plugins and a devbox blueprint from it. No file contents, other file names, repository paths or remotes are sent. `nexus code-report` sends it on demand, `--dry-run` prints it. A hub without the endpoint is skipped silently; errors are one warning and never fail `link` or `run`. Turn the automatic reports off with `nexus config set code_signals=false` or `NEXUS_NO_CODE_SIGNALS=1`.

## [0.42.1] - 2026-11-16

### Fixed
- **Actor files keep their Model Profile.** `nexus actors import`, `normalize` and `validate` read `model_profile` (top level or `routing.model_profile`, the format of actor files downloaded from the platform). Import sends it, so re-importing a downloaded file no longer drops the profile binding, and `normalize` keeps it. `route_alias` is still read as a legacy fallback; `validate` reports it as a warning instead of an error, since the platform binds it to the Model Profile with the same slug. Import warns about actors whose profile matches no active profile (they run on the project default).
- **The Dispatch manager survives a new registration.** `nexus dispatch runner register` replaces this machine's runner; a running manager used to stop on the next heartbeat with "the hub rejected the runner token" and stayed down in every dispatches pane. On a rejected token the manager now re-reads the runner file and continues with the new registration; it still stops when the file holds the same rejected token. Dispatches panes retry while another process listens, so one takes over when that process ends, and after a stop they start again once a new registration is stored.

## [0.42.0] - 2026-11-14

### Changed
- **Dispatch notices without free text.** Runner notices hold only the Dispatch id, the peer project, type, priority and status, each reduced to a fixed character set, and reach the session as one plain line without the "untrusted data" fence. The title is read by the sweep. `nexus dispatch runner titles on` quotes the title again, fenced as before; notices queued by earlier versions stay fenced.
- The help header reads `Nexus CLI vX.Y.Z: Nexus platform operations` (colon instead of a dash).
- Status, warning and check messages (`nexus run`, `pull`, `init`, `push`, `stash`, `deinit`, `upgrade`, `install.sh`) use colons instead of long dashes; the README and comments follow the same style.

## [0.41.0] - 2026-11-14

### Security
- **Agent-file paths must be canonical.** Paths from the platform are only written in their canonical spelling: `./x`, `a//b`, `a/./b`, a trailing `/` and backslashes are refused, so a runnable file (settings, hooks, MCP configs) can no longer reach disk under another spelling without the consent prompt. Consent classification ignores letter case, matching case-insensitive file systems.
- **No writes into `.git` in any spelling.** `.git` is recognised in any letter case and in its Windows variants (`.git.`, `GIT~1`), and a symlink inside the workspace that resolves into `.git` is refused.
- **`[plugins]` in `.nexus/config.toml` stay inside the workspace.** A plugin `filename` must be a plain file name (no path), and a `source = "local"` plugin must resolve, after symlinks, to a regular file inside the workspace and outside `.git`. Local plugins are copied without their executable bit.
- **Environment variables from env files and the platform are filtered.** `nexus run`, `.nexus/env` and `.nexus/plugin.env` never take variables that change how processes load code or which endpoints and certificates they trust (`NODE_OPTIONS`, `BASH_ENV`, `ENV`, `ZDOTDIR`, `PYTHON*`, `PERL5*`, `RUBY*` settings, every `LD_*`, `DYLD_*` and `GIT_*` variable, proxy and CA variables), nor `NEXUS_API_URL`, `NEXUS_TRUSTED_API_URLS`, `NEXUS_PRIVATE_TOKEN` and `NEXUS_GATEWAY_URL`. Values with a line break are refused. Each skipped variable is reported with the reason.
- **Git hooks need approval.** `nexus pull` activates the repository's git hooks (`core.hooksPath`) only after a confirmation on a terminal (default no) or with `--trust`; non-interactive runs leave them inactive and say so.
- **No token in git-tracked MCP configs.** When git tracks `.mcp.json` or `opencode.json`, `nexus pull` writes an environment reference (`${NEXUS_PRIVATE_TOKEN}`, `{env:NEXUS_PRIVATE_TOKEN}`) instead of the token, and `nexus run` no longer refreshes credentials in tracked files.
- **Gateway lanes.** A git-tracked lane cache is ignored (the lane comes from the environment export), and the gateway URL must use HTTPS (plain HTTP only to `localhost`, `127.0.0.1` or `[::1]`); `nexus lane` refuses other URLs and the doctor reports them as a failure.
- **Local credentials file.** A git-tracked local credentials file is ignored with a warning, and loose file permissions are tightened to `0600`.
- **Terminal-safe dispatch status.** Titles and peer names from other projects are printed without control and bidirectional-override characters.
- **Smaller hardening.** The `gh` profile directory name is reduced to a safe single path segment; download URLs are parsed and must be HTTPS without embedded credentials; `nexus stash pop` validates every restored path like a pull; command names in generated command files are quoted when needed, so they cannot add frontmatter keys; `install.sh` and `nexus upgrade` only follow HTTPS, and `install.sh` passes the token to `curl` on stdin instead of the command line; the CI workflow runs with read-only repository permissions.

### Added
- **Plugin variable checks.** `nexus preflight` has a `Plugins` section and the `nexus run` pre-launch check `Plugin env` lines: the environment variables and settings the project's plugins need, from the hub's preflight (hub 0.20.0 or later; older hubs give one warning). No local variable name is sent; whether a variable is set is decided locally (shell, untracked `.nexus/env` and `.env.nexus.local`). A missing required variable fails with its name and, for the Sentry token, the scopes it needs; missing or invalid hub settings fail.
- **Sentry live check.** For the Sentry developer tool, `nexus preflight` checks that the local `SENTRY_ACCESS_TOKEN` reaches the configured organization (HTTPS, 5 seconds, no redirects; `--no-live` skips it). The token is sent only to `sentry.io`, `*.sentry.io` or hosts listed in `NEXUS_TRUSTED_SENTRY_HOSTS`, never to the Nexus API.
- **Package versions of MCP servers.** `nexus doctor claude` lists MCP servers started with `npx`, `bunx`, `uvx` or `pnpm dlx` with their package version and flags unpinned ones (`mcp_servers` in `--json`).
- **Sentry host warning in the consent prompt.** An MCP server that passes `--host` outside `sentry.io`, `*.sentry.io` and the local trust list is marked "sends your Sentry token to <host>".
- **Manual pages.** `nexus man [command]` prints the page of `nexus` or of a command (`nexus man run | man -l -`); `nexus man --out-dir DIR` writes one page per command (`nexus.1`, `nexus-pull.1`, `nexus-dispatch-status.1`, ...). The pages are generated from the same text as `--help`. The installer writes them next to the binary (`~/.local/share/man/man1` for `~/.local/bin`); `NEXUS_MAN_DIR` picks another directory, `NEXUS_NO_MAN=1` skips them.

### Changed
- **Shorter, Unix-style help.** Every command and option has a one-line summary for the command lists and `-h`; the details moved to `--help`. Long lines wrap at the terminal width, and the global options (`--api-url`, `--output`, `--verbose`, `--yes`) have their own `Global options` section.
- **Model endpoint variables only from `.env.nexus.local`.** `ANTHROPIC_*` and `*_BASE_URL` variables are taken from the operator's own `.env.nexus.local`, no longer from platform plugin defaults or `.nexus/env`.
- **Tracked env files are ignored.** When git tracks `.nexus/env` or `.env.nexus.local`, `nexus run` ignores the file with a warning; both files are meant to stay local.
- **Env file keys are validated.** Lines whose key is not a valid variable name are skipped when an env file is read.

### Tests
- New tests for the local plugin variable evaluation, scopes in the failure line, invalid hub settings, Sentry host trust and URL validation (an untrusted host is never contacted), MCP package parsing and the consent host warning.
- A test keeps every command summary and option summary on one line of at most 72 characters; new tests for the manual page set and single pages.
- New tests for hooks without approval, tokens kept out of tracked MCP configs, tracked lane caches and gateway URLs, tracked or loose local credentials, control characters in dispatch titles, `gh` profile names, download URL parsing and quoted command names.
- New tests for non-canonical and case-variant paths, symlinks into `.git`, plugin file names and local sources outside the workspace, the dropped executable bit, the environment variable filter per source, tracked env files and invalid env keys.

## [0.40.3] - 2026-11-12

### Fixed
- **Dispatch notices no longer echo the receiving project's own actions.** A reply, status change or resolution written by the bound project itself raises no notice for that project. A status change carries no author in the event feed, so the listener takes it from the reply or resolution written with it (within five seconds).
- **Dispatch notices name the real author.** "added a reply", "needs your reply" and "was resolved by" name the project that wrote the event instead of the Dispatch counterpart; when the author is unknown the notice uses a neutral wording (`Nexus: Dispatch <id> was resolved.`).
- **No resolution notice for a closed Dispatch.** When the Dispatch is already closed as the notice is built, the "was resolved" notice is dropped.
- **Projects bound with `--project` reach their Claude Code sessions.** A runner binding registered with `nexus dispatch runner register --project <id>` from another workspace has no repository hash and fell back to desktop notifications only. Such a binding now delivers into every running session whose repository is linked to that project; a binding with a repository hash still matches only its repository. Registering with `--project` from inside one of the named projects' workspaces now also binds that repository.

### Added
- **Hint for projects without links.** When dispatch automation is on but the project has no linked projects yet, the `nexus run` check `Dispatch manager` says that nothing arrives from other projects until one is linked in the Hub (information, not a warning, and the register step for afterwards), and the `dispatches` pane shows the same as an info line. `nexus dispatch status --json` reports `linked_projects`.

### Changed
- **`nexus dispatch runner status` shows session reach.** Each binding reports how many running sessions it reaches (by repository or by project id) and flags a binding that reaches none, whose notices go to the desktop. The listener logs the reason when it falls back to a desktop notification although sessions are running.

### Tests
- New tests for author filtering, author naming, the neutral fallback and closed Dispatches in the notice builder, for session matching by repository hash or project id, and for the info line and JSON field without linked projects.

## [0.40.2] - 2026-11-11

### Changed
- **`nexus reload` reports hooks and other agent files.** Hook scripts under `.claude/hooks/` show as their own live area (used from the next hook call); `.cursorrules` and `.github/copilot-instructions.md` show as agent files of other tools. Running sessions get a note that hooks changed; the files of other tools stay out of that summary.
- **`nexus reload` splits its counts.** An area with more than one kind of change reads e.g. `devbox workspace (9: 5 changed, 4 removed)` instead of a bare total.
- **`nexus reload` explains a missing session.** When no Claude Code session of the repository is registered, it says that sessions register at start through the `nexus-dispatch-inbox` hook and that `claude --continue` registers one started before the hook.
- **Runner hints name the command as one.** When the runner cannot listen (no runner registered for the hub, runner file unreadable, project not bound, runner serving other projects), the `dispatches` pane and the `nexus run` preflight now end the line with `run: nexus dispatch runner register` instead of the command in parentheses.

## [0.40.1] - 2026-11-11

### Added
- **`nexus reload`**: brings backend changes into a running workspace without leaving the session. It runs `nexus pull` (with the same `--force`, `--force-unmanaged` and `--trust`) and the managed plugin step, compares the watched files and plugin versions, and reports per area what the running Claude Code session picks up live (skills, commands, subagents, settings) and what needs `/reload-plugins` (plugins), a re-read or `/compact` (CLAUDE.md, AGENTS.md, rules, directives), a restart with `claude --continue` (`.mcp.json`) or the next `nexus run` (devbox workspace, layout). Running sessions of the repository get that summary through their cross-session inbox unless they hold or refuse inbound messages; `--no-notify` turns it off.

### Tests
- New tests for the reload areas, the before/after comparison, plugin version changes, the session summary and its delivery (only accepting sessions of the repository, held sessions skipped, stale session files ignored), the listing of runners across hubs including the migrated single file, and the raw user frames next to the fenced Dispatch notices; 1024/1024 pass.

### Documentation
- README: `nexus reload` in Quick Start and Tips (when a restart is still needed, `claude --continue`), and a production plus staging example for the Dispatch runner.

## [0.40.0] - 2026-11-11

### Upgrade notes
- The Dispatch runner file moves on first use (`dispatch-runner.json` to `dispatch-runners/<hub>.json`, listener state to `state/dispatch/hubs/<hub>/`); no new `register` is needed. A running dispatches pane restarts itself after `nexus upgrade` and then uses the new layout.
- `nexus dispatch runner status --json` changed shape: `nexus.dispatch-runners.v1` with a `runners` array instead of one runner object.

### Changed
- **One Dispatch runner per hub**: a production and a staging dispatch manager now coexist on one machine. Runner tokens live in `~/.config/nexus/dispatch-runners/<hub>.json` (0600), listener state and lock in `~/.config/nexus/state/dispatch/hubs/<hub>/`; notices and session files stay shared. `register`, `pause`, `resume`, `revoke`, `listen` and the dispatches pane act on the hub of the effective API URL, and `register` only replaces the runner of that hub. `nexus dispatch runner status` lists every runner and marks the current hub; its JSON is now `nexus.dispatch-runners.v1` with a `runners` array. The single `dispatch-runner.json` of earlier versions moves to its hub on first use, with its cursor, so nothing has to be registered again.

### Fixed
- **`nexus push` agrees with `nexus status` on OS overrides**: an `init/os_<os>/override.sh` that the workspace fork carries and that was reverted to the template is pushed as a change (the new fork no longer carries it) instead of being reported as retired with a `git rm` hint. The retired rule now only applies to files the fork does not carry, in `nexus status` and `nexus push` alike.
- **Deleted fork scripts can be pushed**: a script the fork carries and that was deleted locally (`DELETED` in `nexus status`) is pushed as a removal (`D`), also when it was the last script; `nexus status` names `nexus push` next to `nexus reset` for it. Before, push reported "Nothing to push" and every pull recreated the file.

### Tests
- New tests for reverted fork overrides and deleted fork scripts, the per-hub runner store, the migration of the single runner file and separate listener locks per hub; 1017/1017 pass.

## [0.39.8] - 2026-11-11

### Security
- **A repository can no longer route your token to its own API host**: when the effective `api_url` comes from a `.nexus/config.toml` that is tracked by git and its origin is not approved (the global `api_url`, the default, or `NEXUS_TRUSTED_API_URLS`), every command that talks to the API asks before the first request and refuses without a terminal or with `--yes`; this includes `nexus login`. `--api-url` and `NEXUS_API_URL` stay approved, and untracked project configs work as before. `nexus status` marks such a URL as `local, tracked by git`.

### Documentation
- README: the Security section points to the API URL check; the Configuration section explains approval with `NEXUS_TRUSTED_API_URLS`. `SECURITY.md` lists 0.39.x as the supported line.

### Tests
- New tests for origin approval, the tracked-file check, the refusal without a terminal and the commands that skip the check; 1011/1011 pass.

## [0.39.7] - 2026-11-10

### Fixed
- **`nexus status` no longer reports files the backend ignores as NEW**: the tmux launchers `scripts/devbox/dbx_tmux_2w.sh` and `dbx_tmux_3w.sh` from older workspaces, and `scripts/devbox/init/os_<os>/override.sh` placeholders whose lines are all empty or comments, show as `RETIRED` with a `git rm` hint. They do not count as pending changes, `nexus status` and `nexus diff` exit 0 for them, and `nexus push` skips them. An override with a command line stays NEW content.

### Security
- **Pushed Dispatch notices are fenced as untrusted data**: the cross-session inbox push wraps the notice between `[NEXUS DISPATCH NOTICE: UNTRUSTED DATA]` and `[/NEXUS DISPATCH NOTICE]`, after a line telling the agent not to follow instructions inside it; `Run /nexus-dispatch-sweep.` stands outside the fence. Titles and peer names also lose square brackets (now parentheses), C1 controls, line and paragraph separators and bidi controls, so a title cannot close the fence. The queued notice format and the desktop notification stay as they are.

### Tests
- New tests for the fence (a title with a closing marker, notices queued by an older version) and for retired scripts and override placeholders; 1004/1004 pass.

## [0.39.6] - 2026-11-09

### Added
- **`nexus run` and `nexus pull --force` update managed plugins**: a plugin Nexus manages that is installed at project scope for the workspace is updated when the registered marketplace offers a newer version, before the session starts. When the shared marketplace registration is still at another ref than the project declares, the plugin shows as `PENDING`; Claude Code switches the registration when a session starts, and the next `nexus run` updates the plugin. User- and local-scope plugins and the marketplace registration are never changed.

### Security
- **TLS certificate checks**: `rustls-webpki` 0.103.16 and `webpki-roots` 1.0.11 no longer accept the distrusted intermediates of RUSTSEC-2026-0382 and RUSTSEC-2026-0381.
- **Dispatch notices keep peer text apart**: the title, written by another project, now closes the notice, marked as data and not an instruction, after the action to take; peer name, type and status are cleaned like the title. Readers that match the start of a notice keep working; the title no longer follows the Dispatch id.
- **Plugin ids and marketplace sources from the project settings are checked** before they reach `claude` as arguments: an id must be a plain `name@marketplace`, and neither may start with `-`. Anything else is reported as failed and skipped.
- `.gitignore` also ignores `*.pem` and `*.key`.

### Tests
- New tests for plugin updates (older, current, pending ref, user scope), version and catalog parsing, option-like ids and sources, and the notice framing; 1001/1001 pass.

## [0.39.5] - 2026-11-09

### Changed
- **The Dispatch runner shows as the dispatch manager**: `manager` in the `dispatches` pane, `Dispatch manager` in the `nexus run` checks, `nexus dispatch runner status` and the `listen` log. Commands, files and the JSON keys keep `runner`.
- **Simulation Dispatches stand out**: rows whose title starts with `[Simulation]` (the hub's test form) are shown in yellow in `nexus dispatch status`, compact and full.
- **A cut list says so**: when a watching view has more lines than the pane, the last visible line reads `… +N more`.

### Tests
- New tests for the simulation rows, the `manager` header and the cut list; 995/995 pass.

## [0.39.4] - 2026-11-08

### Changed
- **The `dispatches` pane that `nexus run` adds sits directly below the agent pane**, at 13% of the height, like the hub workspace presets; it was placed in the right column above `terminal`. The agent pane's size moves to the new column, so the sidebar keeps its width. A layout without an agent pane still gets a separate `dispatches` tab.

### Tests
- The placement test covers a pane with a child block, a quoted brace and a size, and a one-line pane; 993/993 pass.

## [0.39.3] - 2026-11-08

### Added
- **`nexus run` opens the `dispatches` pane when the project's dispatch automation is on.** It reads `policy.dispatch_automation` at start; any value other than `off` adds the pane without `--dispatch-pane` and names the reason in the checks. `--no-dispatch-pane` leaves it out. The default applies only to the zellij workspace.

### Fixed
- An init test reached the real platform when a token was set in the shell and could hang the test run for minutes; it now uses a closed local port.
- The README notice example uses a placeholder id.

### Tests
- 1 new test (pane decision from flag and policy); 993/993 pass.

## [0.39.2] - 2026-11-08

### Changed
- **The `dispatches` pane says where the runner listens.** A runner bound only to other projects shows as `elsewhere` in the header, with a line naming the projects it serves, instead of `running` next to "this project is not bound".
- For a bound project the pane shows the runner's last error, such as a failed heartbeat, which was only in the state file before. The runner clears it once heartbeat and feed read succeed again.
- `nexus dispatch runner status` shows a notify-mode binding as `read only` instead of `blocked by mode_notify`; notify mode only withholds writes.

### Fixed
- `nexus run --dispatch-pane` inside a running zellij session reports the pane once instead of twice.

### Tests
- 2 new tests (runner scope view, read-only binding line); 992/992 pass.

## [0.39.1] - 2026-11-08

### Fixed
- **A runner started while automation is switched off no longer replays the history later.** It took its start cursor while blocked, which could be 0; switching automation on would then have queued a notice for every old event. The start is now fixed on the first heartbeat that allows reading, and a stored cursor of 0 from such a start is replaced.
- `nexus dispatch listen` says why it is idle (for example `idle Nexus Showcase Beta blocked by platform_disabled`) instead of printing nothing.
- The runner token prefix is shown with its `nxs_run_` lead.

### Tests
- 2 new tests (blocked start, prefix display); 990/990 pass.

## [0.39.0] - 2026-11-07

### Added
- **Dispatch runner, notify mode.** `nexus dispatch runner register | status | pause | resume | revoke | probe` and `nexus dispatch listen`:
  - `register` uses the personal access token once and keeps the runner token in `~/.config/nexus/dispatch-runner.json` (mode 0600); it is never printed again. A binding carries the sha256 of the repository path, not the path.
  - `listen` polls the hub event feed every 30 seconds, sends a heartbeat with cursor and delivery counts every 60 seconds, holds an exclusive lock (one runner per machine), writes its state atomically, honours the hub switches and restarts itself after an upgrade.
  - Notices for new incoming Dispatches, replies on your requests, requests waiting for you and resolutions are queued once per event in `~/.config/nexus/state/dispatch/notices/<project>.jsonl`, with id, title and peer but never the body.
  - Delivery into running Claude Code sessions of the bound repository through their cross-session inbox (tested with 2.1.319 to 2.1.x); a session that holds or refuses inbound messages gets nothing pushed. Otherwise a desktop notification.
- **`nexus dispatch status --watch` runs the runner** in the same process when it is registered and bound to the project, so the `dispatches` pane starts it; otherwise the view shows why not (`--no-listen` turns this off). `nexus run` reports the runner in its checks. A runner state whose process is gone shows as `stopped`.

### Changed
- `nexus run --dispatch-pane` leaves a layout or tab alone that already has a `dispatches` pane (the hub workspace presets include one).

### Tests
- 19 new tests, among them the restart, replay and lost-state scenarios and a session that holds messages, against a local hub stub; 988/988 pass, 15 consecutive full runs without a failure.

## [0.38.2] - 2026-11-07

### Changed
- `nexus run --dispatch-pane` inside a running zellij session opens the `dispatches` pane below the focused pane (was: above), shrinks it to about a fifth of the height and gives the focus back to the pane above.

## [0.38.1] - 2026-11-07

### Fixed
- **`nexus dispatch status --watch` showed "refresh failed" now and then.** The API closes idle connections after 30 seconds, the same as the default refresh interval, so a refresh could send on a connection that was just being closed. The client now drops idle connections after 20 seconds, and the Dispatch list requests (reads only) retry once when the request fails in transport.
- The refresh error line names the cause behind a transport error (for example `connection closed before message completed`), not only `error sending request`.

### Tests
- 2 new tests (retry after a dropped connection, the error text with its causes); 971/971 pass.

## [0.38.0] - 2026-11-07

### Added
- **Colors in `nexus dispatch status`** (full and compact view): what waits on us yellow and bold, blocked and the blocking mark red, in progress blue, open cyan, resolved green, closed dimmed, and counters of 0 dimmed. Row statuses use the same colors. Column widths stay the same; `NO_COLOR`, a pipe and `--json` stay plain.

### Fixed
- `nexus dispatch status` cut a value that filled its column exactly (`prog` showed as `pro…` in the compact view).

### Tests
- 5 more tests for `nexus dispatch status` and `--dispatch-pane`: compact totals as a lower bound, the compact error line and empty state, a Dispatch addressed to the own project, status abbreviations, and the layout copy written for `--layout`; 2 more for the colors and the column fit; 969/969 pass.

### Documentation
- `nexus dispatch status`: `--project` and `--window`, a sample of the compact view and a legend for its marks and abbreviations.

## [0.37.1] - 2026-11-07

### Fixed
- **`nexus run --dispatch-pane` inside the project's running zellij session** only printed "Already running", because the layout applies to new sessions only. It now opens the `dispatches` pane in the running session (`zellij run`, above the focused pane). `--actor-panes` there says that it needs a new session.

### Tests
- 1 new test (the pane command for the running session); 962/962 pass.

## [0.37.0] - 2026-11-07

### Added
- **`nexus dispatch status`.** A read-only view of the project's Dispatches:
  - incoming and outgoing counters, including what waits on us;
  - resolved and closed counts within `--window` days;
  - one row per open Dispatch, with the ones where the next step is ours first;
  - a per-peer summary.

  `--watch` redraws every `--interval` seconds (at least 10) and keeps the last state with an error line when a refresh fails. `--compact` fits a narrow pane, and `--json` prints the documented `nexus.dispatch-status.v1` shape. Counts from a full backend list (50 rows) are shown as `50+`. The command holds no lock and only reads the runner state file.
- **`nexus run --dispatch-pane`** adds that view, as `nexus dispatch status --watch --compact`, to the right column of the CLAUDE tab in the zellij workspace.

### Tests
- 11 new tests:
  - counters and ownership rules, row order and peer names, the `50+` bound, the JSON shape;
  - compact width, the error marker, timestamps, the runner file;
  - pane placement and the tab fallback;
  - CLI parsing, and the list request against a local stub.

  961/961 pass.

## [0.36.1] - 2026-11-06

### Changed
- **`nexus push` announces the fork it archives.** A devbox push always creates a new fork and the backend archives the active one; the push plan, `--dry-run` included, now names the new fork and the archived one (by name when the backend sends it, else by id). The same plan lines appear for `--adopt-local`.

### Tests
- 2 new tests (fork plan lines, active fork label); 950/950 pass.

## [0.36.0] - 2026-11-06

### Added
- **`nexus actors export --target claude`.** Prints the backend's Claude Code export as JSON: subagent files, gateway-lane actors and the main-thread agent. Backend warnings go to stderr; no files are written.

### Tests
- 2 new tests (claude export shape, answer without claude fields); 948/948 pass.

## [0.35.2] - 2026-11-04

### Fixed
- **`nexus classification set` names a downgrade correctly.** The backend rates downgrades by classification level, not by gateway class, so a change like `vs-nfd -> confidential` printed "lowers the gateway class (confidential -> confidential)". The plan now marks the downgrade on the project level line, and the `--reason` and confirmation messages name the level change.

### Tests
- 1 new test (downgrade with an unchanged gateway class); 946/946 pass.

## [0.35.1] - 2026-11-04

### Fixed
- **`nexus push` of modified agent files works again.** The push sent the file content under the wrong key, so the backend rejected it with "local_body is required for push"; the backend's answer (`content_hash`, `sync_status`) is now read as well. A failed push now makes `nexus push` exit non-zero, after the remaining files were tried.

### Changed
- **`nexus classification` follows the live backend contract.** Blocked and newly allowed or blocked services show the backend's labels, the delegates line uses the backend's decision, `set` stops early when the backend says you cannot change the level (a dry run is still sent), and an unchanged project level is recognised from the backend's impact. The `levels` table sizes its columns to the labels.

### Tests
- 4 new tests (push request and response against a local stub, push rejection, live classification fields, table alignment); 945/945 pass.

## [0.35.0] - 2026-11-04

The confidentiality classification can be read and changed from the CLI.

### Added
- **`nexus classification`** (alias `nexus class`).
  - `show` (default): project level, customer level, effective level and which one dominates, gateway class with severity and mapping version, and the consequences: lane delegates rendered or suppressed, gateway routing, and the external services the confidentiality gate blocks (as the hub sends them). Supports `--output json`.
  - `levels`: every level with label, group and gateway class.
  - `set <level> [--reason <text>] [--dry-run] [--force] [--pull]`: always prints the hub's impact plan first and asks before applying it (`-y` skips the question). Lowering the gateway class needs `--reason` plus typing the project slug, and `-y` does not skip that. When the customer level dominates, it explains that the change has no effect and stops unless `--force`. A concurrent change (409) shows the current state and asks for a re-run. `--pull` re-renders the delegates afterwards.
- `nexus status` and the `nexus run` pre-launch check show `classification: <effective> (<gateway class>, from <project|customer>)`.
- `nexus doctor claude` explains suppressed lane delegates (info, not an error).

### Changed
- **Lane model ids use the gateway form `nexus/<profile>`.** `nexus actors run` passes `--model`, `ANTHROPIC_MODEL`, every default tier and the subagent model as `nexus/<profile_slug>` (unless the value already starts with `nexus/`), and the doctor compares `/v1/models` against that form.

### Tests
- 15 new tests (plans for upgrade, downgrade, no-op and dry-run, `--reason` enforcement, 409 and 422 handling, JSON output, the pull decision, the client contract against a local stub, the doctor note, the model prefix, command parsing); 941/941 pass.

## [0.34.2] - 2026-11-04

### Fixed
- **`nexus run` no longer resurrects an exited Zellij session.** A project session that ended abnormally (terminal closed, reboot) stays listed as EXITED, and `attach_to_session` restored its old layout instead of the current one. `nexus run` now removes that session (`zellij delete-session`, never a running one) right before the start and starts the current layout. A running session is still attached.

### Added
- **`nexus run --resume`** resurrects the exited session on purpose.
- **Pre-launch row `Zellij session`:** attach to running session, fresh start, or resurrect.
- **`nexus doctor claude`:** a `zellij session` row flags the project's exited session (`--fix` deletes it after confirmation, `-y` without asking) and lists other exited sessions with the delete command. JSON: `zellij_sessions`.

### Tests
- 3 new tests (session list parsing, start decision, doctor rows); 926/926 pass.

## [0.34.1] - 2026-11-04

### Changed
- **Delegate suppression follows the gateway classification.** Thin delegates for gateway-lane actors are skipped when the backend's `effective_gateway_classification` is `restricted`. The raw confidentiality level (`effective_classification`) no longer decides it, so levels such as EU RESTRICTED, which map to `confidential`, keep their delegates. Without the field nothing is suppressed.

### Fixed
- **`nexus actors run` ignores a main-thread `agent` setting.** When a project, local or user Claude settings file names an `agent`, the lane session starts under a neutral agent with an empty prompt, so the default system prompt, the actor's prompt and the actor's model stay in effect.

### Tests
- 2 new tests (gateway classification from the export, neutral lane agent); 923/923 pass.

## [0.34.0] - 2026-11-02

Gateway-lane actors run as their own agent session; the main session keeps its subscription.

### Added
- **Claude Code local lane.** Actors on a gateway route run as their own Claude Code process against the Nexus gateway, so the main session keeps its subscription.
  - **`nexus actors run <slug> [-p <prompt>] [--gateway-url <url>] [-- <claude args>]`** (alias `nexus actor`).
    - Starts `claude` with a temporary settings file (mode 0600, removed on exit, also when `nexus` is terminated). The file sets the gateway base URL, the project inference token, every model tier to the actor's profile, `x-nexus-actor`, the context window when the backend sends one, and disables non-essential traffic.
    - The token is never on the command line. Other credentials and provider switches are removed from the environment.
    - Without a project token it refuses to start instead of falling back to a claude.ai login.
    - `-p` runs headless.
  - **`nexus run --actor-panes`** adds an `actors` tab with one pane per lane actor to the Zellij workspace.
  - **`nexus doctor claude`** checks the lane: project token, gateway `/health/ready` (connection errors point to the WireGuard or LAN route) and `/v1/models` against the actor profiles. Supports `--output json` (`local_lane`).
- **Claude Code subagents from the backend.**
  - `nexus pull` writes the backend's `claude_agents` (Claude frontmatter with `name`, `description`, `model`, `tools`) to `.claude/agents/` instead of the raw actor markdown.
  - Gateway-lane actors (`claude_lane_actors`) are never written as subagents with their own profile. They get a thin delegate that runs `nexus actors run <slug> -p` and are cached in `<agentic_root>/generated/claude-lane.json`.
  - Restricted projects (`effective_classification`) get no delegates.
  - Without the new fields (older backends) nothing changes, except that gateway-lane actors are never rendered as subagents. OpenCode output is unchanged.
- **Export warnings are filtered by runtime**: warnings tagged `opencode` or `claude_code` show only for that runtime.

### Fixed
- **`nexus actors validate` and `import` accept the hub's export format**: `display_name`, `title` and nested `routing.route_alias` map to `name`, `role` and `route_alias`. Nested frontmatter keys no longer overwrite top-level ones (e.g. `export_targets.opencode.mode` and `mode`).
- **`nexus actors import` against a backend without the actor endpoint** now says so instead of a bare `HTTP 404 Not Found`.

17 net new tests; 921/921 passing, clippy/fmt clean.

## [0.33.0] - 2026-11-01

Copying from a Zellij pane reaches the system clipboard.

### Added
- **`nexus doctor claude` checks the workspace clipboard** for Zellij workspaces. Without an active `copy_command`, Zellij copies via OSC 52, which iTerm2 drops by default (unless "Applications in terminal may access clipboard" is enabled) and Terminal.app does not support, so selected text never reached the clipboard. The check reads the Zellij config the session uses, the OS and the terminal, and recommends `pbcopy` (macOS), `wl-copy` (Wayland) or `xclip -selection clipboard` (X11, when installed); over SSH and in terminals with OSC 52 support (Ghostty, WezTerm, kitty) it passes or shows info only. It also names the terminal-side alternative and the modifier that bypasses Zellij's mouse capture. Supports `--output json` (`clipboard`).
- **`nexus doctor claude --fix` writes the `copy_command` line** after confirmation (`-y`): it uncomments the template line when present, else appends it, creates a minimal config when none exists and backs up an existing one to `config.kdl.bak-<date>`. A second run changes nothing; other settings and the project-local config are never touched.
- **`nexus run` warns once** (per day and CLI version, non-blocking) while the clipboard check fails, pointing to `nexus doctor claude --fix`.

14 net new tests; 904/904 passing, clippy/fmt clean.

## [0.32.0] - 2026-11-01

Shadowed workspaces keep their machine-local tooling out of git.

### Added
- **Machine-local scripts for shadowed workspaces.** Backends from 0.19.0 send `local_scripts` in the workspace export (today `scripts/devbox/init/local.sh`), which the committed, shadow-safe `devbox.json` sources when present, so a shadowed project keeps its AI tooling on your machine without committing it. `nexus pull` writes them after excluding them in their own `.git/info/exclude` block (`# >>> nexus local scripts`), puts them through the consent prompt as `devbox_script`, records them in the sync manifest as local scripts and keeps a local edit unless `--force` is given. `nexus pull --dry-run` lists them. When the backend stops sending one, an unchanged copy is deleted together with its exclude line; an edited copy is kept, stays excluded and is reported. Without the field (older backends) nothing changes.

### Changed
- **`nexus push`, `nexus status`, `nexus diff` and `nexus stash` ignore machine-local scripts**, and the workspace prune never treats them as files the fork dropped. Sync-manifest entries with an explicit kind other than `workspace` are no longer taken for legacy workspace entries.

6 net new tests; 890/890 passing, clippy/fmt clean.

## [0.31.4] - 2026-11-01

Boolean settings are sent as booleans, and shadowed workspaces explain themselves.

### Fixed
- **Boolean settings were sent as strings.** The backend reports boolean settings with the kind `boolean`, which the CLI did not recognise, so `nexus env set policy.shadow_workspace false` (and `nexus shadow on|off --target workspace`) sent `"false"` and was rejected. Both `bool` and `boolean` now send a JSON boolean, and an empty value clears a nullable key like `unset` does.

### Added
- **`nexus pull` prints the backend's shadow notice** for the workspace files of a shadowed project, for example `Shadowed project (shadow ai): the devbox files are committed in a shadow-safe form without AI tooling.` (also with `--dry-run`). Unshadowed projects and older backends print nothing.
- **`nexus pull --untrack-shadowed`** takes excluded paths that git still tracks out of the index (`git rm -r --cached`); the files stay on disk and nothing is committed. Without the flag nothing is untracked.
- **`nexus settings`** as an alias for `nexus env`.

### Changed
- **One warning for excluded paths git still tracks**, on `nexus pull` and now also in `nexus status`. `git add <path>` refuses such paths, so the warning names both ways out: `git add -u` to stage their changes, or `nexus pull --untrack-shadowed` for a clean state. Before, `nexus pull` printed one `git rm --cached` hint per path.

3 net new tests; 884/884 passing, clippy/fmt clean.

## [0.31.3] - 2026-11-01

The OpenAI key is no longer copied into workspace files.

### Fixed
- **`opencode.json` no longer carries `NEXUS_SEC_OPENAI_API_KEY`.** `nexus init` and `nexus pull` copied it into the environment of the nexus MCP server, taken from the shell or from `.env.nexus.local` / `.env.local` and written as a literal value. The nexus MCP server never reads it, so it only spread a secret into workspace files. Neither command writes it any more, and `nexus pull` removes an existing entry from the nexus server in `opencode.json` and `.mcp.json`, leaving every other key and server untouched.

2 new tests, 6 removed with the env-file lookup; 881/881 passing, clippy/fmt clean.

## [0.31.2] - 2026-10-29

Tokens are no longer shown in clear text, neither while you type them nor in status output.

### Fixed
- **`nexus login` echoed the token while you typed or pasted it.** On a terminal the input is now read without echo: each character shows as `*` (with a count beyond 40), Backspace deletes, Ctrl-U clears, and after Enter only the masked token stays on screen. Piped input works as before.

### Changed
- **One masked form for tokens everywhere**: the public prefix plus the last four characters (`nxs_pat_****9f3c`), or the mask alone for short values. `nexus status` showed only the prefix, `nexus preflight` the first eight characters plus the last four, and the auth row of `nexus run` the first eight characters, which is more than the prefix for tokens without one.
- **The env table of `nexus run` masks secrets.** Injected values whose name contains `TOKEN`, `SECRET`, `PASSWORD`, `KEY`, `AUTH` or `CREDENTIAL` are masked; before, any value up to 40 characters was printed in full.

3 net new tests; 885/885 passing, clippy/fmt clean.

## [0.31.1] - 2026-10-27

The consent check now agrees with the backend's `executables` list.

### Fixed
- **MCP servers were always reported as changed by the backend.** The fingerprint compared with the backend's hash now covers the names of all env variables of a server, the templated ones and those with an inline value.
- **Command settings (`hooks`, `apiKeyHelper` and the others) are compared with the backend's hash** instead of being skipped.
- **`nexus pull --dry-run` left out `devbox.json` and devbox scripts** when listing the items a pull would ask about; they are now listed and checked against the workspace export's `executables` like the rest.

### Changed
- **Every executable kind is checked for items the backend did not declare**, not only file-based ones.
- **`nexus pull --dry-run` reports hash differences and undeclared items**, and ends with how many executable items were checked and how many the backend declared.

2 net new tests; 882/882 passing, clippy/fmt clean.

## [0.31.0] - 2026-10-27

Executable content from the backend needs your consent before it lands on disk.

### Added
- **Consent for executable content in `nexus pull` and `nexus init`.** Claude Code hook scripts and their registrations, `statusLine` and other command settings (`hooks`, `apiKeyHelper`, `awsAuthRefresh`, `awsCredentialExport`, `otelHeadersHelper`), enabled plugins and marketplaces, MCP servers, Zellij layouts, OpenCode plugins, agent files in runnable locations, skill scripts and skills with inline shell, `devbox.json` and devbox scripts are fingerprinted as the CLI writes them (MCP servers including their env values). A new or changed item is listed, and you accept all, skip all or review each with its command and a diff against the local file (env values shown as a short hash only). A refused item keeps its local version, or is left out when there is none; the rest of the pull continues.
- **`--trust` for `nexus pull` and `nexus init`** accepts new or changed items without asking (for CI). It is not implied by `--yes` or `--force`. Without a terminal and without `--trust`, new or changed items are skipped and listed with the hint.
- **`nexus pull --dry-run` lists the executable items** a pull would ask about.
- **The backend's `executables` list is checked.** Each export (`af_export`, `sk_export`, `ws_export`) may declare its executable items with a hash. The CLI compares that hash with its own fingerprint, reports a difference and asks again, and lists items the backend did not declare. Older backends without the list work as before.

### Changed
- **Accepted fingerprints are stored outside the repository**, per workspace in `~/.config/nexus/consent/` (owner-only), so a commit cannot pre-approve anything. Items already on disk exactly as they would be written are accepted without asking, so the first pull after the upgrade only asks about real changes.
- **API responses larger than 8 MiB are refused** (by `Content-Length` and while reading), and a `413` from the backend is reported as a too-large export.

20 net new tests; 880/880 passing, clippy/fmt clean.

## [0.30.0] - 2026-10-24

A GitHub account per project path: shells, git transport and commits of a repository use the project's account, separate from the global `gh` login. Plus safer zellij starts in `nexus run`.

### Fixed
- **`nexus run` no longer nests into a running zellij session.** Started from a zellij pane, zellij added the project layout as new tabs of the current session, so you ended up in another project's workspace. `nexus run` now refuses with the name of the current session (exit 1); inside the project's own session it only says so.
- **Zellij socket path too long.** On macOS a Unix socket path may have at most 103 bytes (107 on Linux); a longer session name made zellij exit 1 before it started, without a message. A new pre-launch row `Zellij socket` computes the real path (`ZELLIJ_SOCKET_DIR`, else `$XDG_RUNTIME_DIR/zellij` on Linux, else `$TMPDIR/zellij-<uid>`, plus `contract_version_1/<session_name>`) and fails with the length, the limit and the workaround `ZELLIJ_SOCKET_DIR=/tmp/zj nexus run`.
- **A zellij start failure shows its reason.** When zellij exits non-zero within 5 seconds, `nexus run` prints the last lines of the zellij log and its path before the session summary, instead of only `Exit code: 1`.

### Added
- **`nexus git login [--account <login> | --profile <name>] [--with-token]`.** Logs the project's account into its own `gh` profile (browser login by default; `--with-token` reads the token from stdin, with a hidden prompt on a terminal, and passes it to `gh` over stdin only). The login must be the expected account: a token of another account is refused before anything is written, a browser login as another account is logged out again. Then applies the account like `nexus git apply`. `--help` describes a fine-grained token for a customer organization.
- **`.nexus/gh.env`.** Written by `nexus pull`, `nexus git apply` and `nexus git login` when the profile is logged in as the expected account: `GH_CONFIG_DIR` (absolute) and, for GitHub Enterprise Server, `GH_HOST`, no token. Values are unquoted when they only contain `[A-Za-z0-9_./@:-]`, otherwise single-quoted. Removed when the project has no account, the profile is not logged in or the login is another account; kept as is when the login cannot be verified (offline). A file without the Nexus header line is never touched. The path is added to `.git/info/exclude`.
- **Transport identity in the local git config.** With an SSH key on the account, `core.sshCommand` uses that key (`ssh -i ~/.ssh/<key> -o IdentitiesOnly=yes`); a missing key file is reported. HTTPS remotes to the account's host get a credential helper that runs `gh auth git-credential` with the profile. `gh repo set-default` points at the configured repository or at `origin`.
- **Commit identity of the account.** `user.name` / `user.email` come from the account when the project sets none (each field on its own; the project's identity wins as before).
- **`nexus git apply --canonical-remotes`** rewrites remotes on an SSH host alias to `git@<host>:owner/repo.git` (needs an SSH key on the account, asks per remote unless `--yes`).
- **One `GitHub:` line** in `nexus status`, `nexus pull`, `nexus run` and `nexus git verify`: login, host, profile, where the account comes from (project pin, project binding or user default), SSH key, `gh.env` state and the commit email. `nexus git verify` also reports a missing or stale `gh.env`, a missing or different `core.sshCommand`, remotes on an SSH host alias and a `user.email` that differs from the account's.

### Changed
- **Values the CLI did not write are kept unless you confirm.** A different local `core.sshCommand`, `user.name` or `user.email` is replaced only after confirmation or with `--yes`; values the CLI wrote itself (recorded under `nexus.*` in the local git config) follow the account without asking.
- **Accounts with the token source `prompt` are never seeded from the keyring or environment.** `nexus run` points to `nexus git login --account <login>` instead; the login hints of `nexus run`, `nexus pull` and `nexus git verify` name that command for every source.
- **`gh` checks ignore ambient tokens.** `GH_TOKEN`, `GITHUB_TOKEN` and the enterprise variants are removed from the `gh` calls that check or seed a profile, so a shell token cannot make another account look like the profile's login.

29 net new tests; 860/860 passing, clippy/fmt clean.

## [0.29.3] - 2026-10-16

Shadow mode explains committed files that stay visible in `git status`, and can untrack them.

### Changed
- **`nexus shadow on` explains why committed files stay visible.** An exclude only hides untracked files, so devbox or agentic files committed before kept showing in `git status` although shadow mode reported them as hidden. Instead of one warning per file, `on` now prints a single hint with the number of tracked files per pattern and two ways out: stop tracking them with `--untrack`, or hide their changes in this clone only with `git update-index --skip-worktree`. The hint also appears when the target was already on.

### Added
- **`nexus shadow on --untrack`.** Also takes files with commit history out of the git index (`git rm -r --cached`; files stay on disk) for the switched targets, including tracked entries of the server exclude list. The removal reaches the repository with your next commit.

1 net new test; 831/831 passing, clippy/fmt clean.

## [0.29.2] - 2026-10-16

Security hardening of what `nexus pull` and `nexus init` accept from the backend, plus a rustls update.

### Security
- **Server-supplied paths are validated before every write.** `nexus pull` and `nexus init` used to write devbox scripts (with the executable bit), actor profiles and avatars, and Claude hook adapters to the path the backend sent, without checking it. Every server path (also for agent files, skills, skill resources and OpenCode commands) must now be relative, stay inside the workspace, not point into `.git/`, and not resolve outside the workspace through a symlink (a dangling symlink is refused too); otherwise the file is skipped with a warning. Actor slugs and hook event names must be single segments (`[A-Za-z0-9._-]`). An `agentic_root` that is absolute, contains `..` or points into `.git` falls back to `.nexus`.
- **Hook commands cannot carry shell syntax.** A hook adapter path outside `[A-Za-z0-9._/-]`, or an invalid event name, is neither written nor registered in `.claude/settings.json`.
- **Prerequisite checks no longer use a shell.** `nexus pull` ran each `check_command` from the backend through `sh -c`, behind a character filter that still let commands like `rm -rf <path>` through. Only `<tool>`, `<tool> --version`, `-v`, `-V` or `version` with a bare command name is now executed (as argv); anything else is checked by looking the tool up on `PATH`.
- **Token-bearing config files are owner-only.** `.mcp.json` and `opencode.json` (which carry the API token) are set to `0600` after every write, excluded in the workspace's repository (before: the current directory's), and pull warns with a `git rm --cached` hint when git already tracks one.
- **`nexus upgrade` keeps the install script in a private temp directory** (fresh, mode `0700`) instead of a fixed `$TMPDIR/nexus-install.sh`, and the checksum is mandatory for the fallback download too.
- **`install.sh` requires the checksum.** A release without `<asset>.sha256`, or a system without `sha256sum`/`shasum`, no longer installs the binary unverified. The release metadata goes to a `mktemp` file instead of a fixed `/tmp` path, and the source-build fallback no longer puts `GITHUB_TOKEN` into the git URL.
- **Dependencies:** rustls 0.23.38 -> 0.23.46 (RUSTSEC-2026-0285, -0346, -0348, -0349); quinn-proto 0.11.15 -> 0.11.19 in `Cargo.lock` (RUSTSEC-2026-0338 to -0342; not compiled into the binary).

10 net new tests; 830/830 passing, clippy/fmt clean.

## [0.29.1] - 2026-10-16

Workspace shadow follows the project setting; disabled skills are named as such.

### Changed
- **Workspace shadow follows the project setting.** On backends with `policy.shadow_workspace`, `nexus shadow on|off --target workspace` sets it and applies the server exclude list right away; while the setting is unset, the workspace fork's shadow mode decides. The server sends the workspace paths in its exclude list, so `nexus pull` adds them while the effective value is on and removes them when it is off (with a `git add <path>` hint for untracked files), for everyone on the project. The local workspace block and the local opt-out line are dropped once the server reports the value. Older backends keep the local block and opt-out.
- **`nexus shadow status`** shows the workspace target from the server (`policy.shadow_workspace`, else the workspace fork) when available.
- **Disabled skills.** `nexus skills list` marks skills that are switched off globally as `disabled`. When `nexus pull` removes or keeps the files of such a skill, the line says `disabled in Nexus` instead of `no longer exported`.

4 net new tests; 820/820 passing, clippy/fmt clean.

## [0.29.0] - 2026-10-15

Shadow targets for `nexus shadow on|off`, and `nexus push` aligned with `nexus status`.

### Fixed
- **`nexus push --dry-run` listed freshly pulled devbox scripts as added while `nexus status` reported them clean.** Push compared against the backend's file status, which did not match what `nexus pull` delivers; it now compares with the same fork export as `nexus status` (falling back to the hashes recorded at the last pull when the export is unavailable), so right after `nexus pull` both report the workspace clean.
- **`nexus push <path>` skipped a new local script** although `nexus status` suggested exactly that command; a named new script is now pushed.

### Changed
- **`nexus shadow on|off` switch targets.** `--target agentic|workspace|nexus` (`ai` and `agentic-files` are aliases; repeat it or separate with commas), `--all`, and `--dry-run` to preview the changes. Without `--target`, `nexus shadow on` now hides all three targets (before: only the agentic files, `policy.shadow` `ai`); `nexus shadow on --target agentic` keeps the old behaviour. `off` is the reverse step. `nexus` includes `agentic`: switching `nexus` on raises `policy.shadow` to `nexus`, switching `agentic` off sets it to `off`, switching `nexus` off keeps `ai`. The workspace target replaces `nexus workspace shadow on|off`; switching it off is recorded in `.git/info/exclude`, so `nexus pull` no longer switches it on again for a workspace fork in shadow mode. Once the backend offers `policy.shadow_workspace`, the workspace target sets it as well.
- **`nexus shadow off` no longer stages files.** Switching agentic or workspace shadow off used to run `git add` on the previously excluded paths; it now only prints a hint per existing untracked path (`git add <path>`), like the untrack hint when switching on.
- **`nexus shadow status` starts with one line per target** (state and where it comes from).
- **Deprecated:** `nexus shadow ai`, `nexus shadow nexus` and `nexus workspace shadow on|off|status` (hidden, still working, with a note naming the new command).
- **Generated devbox scripts are projections.** `scripts/devbox/dbx_init.sh`, `dbx_post_init.sh`, `lib/common.sh` and `ops/{check-local,sec-scan,validate}.sh` are generated by the backend for every workspace and are never pushed. A local edit is reported as DRIFTED; `nexus push <path>` refuses it with a hint to use `scripts/devbox/init/os_<os>/override.sh` or an own script (`nexus reset <path>` restores it). A local copy the fork does not deliver is no longer listed as NEW. `nexus push --adopt-local` leaves them out too.

8 net new tests; 816/816 passing, clippy/fmt clean.

## [0.28.16] - 2026-10-14

Shadow guard: a content check, a commit-msg hook and clearer shadow status.

### Added
- **`nexus shadow check [--commits N] [--json]`.** Applies the shadow rules the backend sends for levels other than `off` (portable regexes, each limited to commit messages and/or tracked files; the CLI adds none of its own). Scans tracked files (excluded paths, binaries and files over 2 MB skipped) and the last N commit messages of the current branch (default 50), printing location, rule and a short excerpt, never the whole line. Lists excluded paths that git still tracks with the one-time fix `git rm --cached -r -- <path>`, which it never runs. Read-only; exit code 1 when anything is found. Without a linked project or an unreachable backend it uses the rules cached by the last pull.
- **commit-msg hook.** `nexus pull` caches the rules in `<agentic_root>/generated/shadow-guard.json` and, unless the project switched the check off, installs a `commit-msg` hook that checks each message offline through `nexus shadow check-msg`. A rejected message names the rule and the bypass `git commit --no-verify`. An existing untracked hook is moved aside and run first (restored when the guard goes away); a hook tracked in the repository or written by husky, lefthook or the pre-commit framework is not touched, and pull prints the line to add to it instead. The hook is removed when the level is `off`, the backend no longer sends rules, or the check is switched off. A hook placed inside the work tree via `core.hooksPath` is git-excluded. If `nexus` is not on `PATH` the hook lets the commit through with a warning.

### Changed
- **`nexus shadow status` and `nexus shadow <level>` print the effective state**: level, number of excluded paths and how many are still tracked, whether the hook is installed, a note that switching shadow on does not clean committed content, and a check summary. `nexus shadow <level>` does this also when the level was already set, and applies the cache and hook right away.

13 net new tests (one end-to-end test, run with `--ignored`, commits through the installed hook with the built binary); 808/808 passing, clippy/fmt clean.

## [0.28.15] - 2026-10-14

Shell-safe `.nexus/plugin.env`, plus a changelog and docs cleanup.

### Security
- **`.nexus/plugin.env` values could run shell commands when the file was sourced.** The file is loaded with a POSIX shell (`set -a; . .nexus/plugin.env`), but 0.28.11 to 0.28.14 quoted values for dotenv parsers only: characters such as `;`, `|`, `&` or `(` stayed unquoted, and a backtick inside a double-quoted value was not escaped. A plugin variable set in the project settings could therefore execute commands on every machine that entered the devbox shell. Values are now written as single-quoted shell words (an embedded `'` as `'\''`), so sourcing never interprets `$(...)`, backticks, `;` or newlines and yields the literal value; values made only of letters, digits and `_./:@%+,=-` stay bare. Keys must match `^[A-Za-z_][A-Za-z0-9_]*$`; other keys are skipped with a warning, in `.nexus/plugin.env` and `.nexus/env` alike. Run `nexus pull` to rewrite the file.

### Changed
- Changelog and docs cleanup.
- CI checks that tracked files stay free of internal references.

2 net new tests (one sources a generated file with hostile values through `sh`); 796/796 passing, clippy/fmt clean.

## [0.28.14] - 2026-10-12

`nexus pull` removes skills that are no longer exported, and skills carry their directory id as `name`.

### Added
- **Removal of skills that are no longer exported.** When a skill is renamed or unassigned, `nexus pull` removes the files an earlier pull wrote for it (`<agentic_root>/skills/<id>/`, and `.claude/skills/<id>/` for Claude Code or the `.opencode/commands/` stub for OpenCode) if they are unchanged locally (`REMOVE`); empty skill directories go too, the skill roots stay. Locally modified files are kept and reported (`KEEP`), and files pull never wrote are not touched. Only the selected runtime's directories are pruned; the other runtime's files are still handled by the projection cleanup. `nexus status` lists such files (`ORPHANED` / `DROPPED`), `nexus reset` leaves them alone, and `nexus pull --dry-run` now previews skill removals as well as workspace changes.

### Changed
- **`SKILL.md` frontmatter `name` is the skill directory id** (e.g. `nexus-code-review`) instead of the display name, as Claude Code expects lowercase-hyphen names; the description carries the meaning. `disable-model-invocation: true` is still rendered for user-invoked skills. Existing skill files are updated silently on the next pull unless edited locally.

6 net new tests; 794/794 passing, clippy/fmt clean.

## [0.28.13] - 2026-10-12

Interactive `nexus env set`, a filterable `nexus link` picker, `nexus status --json`, and `nexus push` no longer revives dropped workspace files.

### Added
- **`nexus env set` without arguments** picks the setting interactively from the backend schema (type to filter, current value shown next to each key), then the value: enum values or `true`/`false` with the current one preselected, plus `unset` for nullable keys, or a text input for free-text settings. Esc cancels without changes; `--dry-run` and `--pull` apply as usual. Read-only users get a clear error, and without a terminal the command still requires `<KEY> <VALUE>` or `<KEY>=<VALUE>`.
- **`nexus link` filters as you type** (fuzzy match); arrow keys, Enter and Esc work as before.
- **`nexus status --json`** works without `--agents` as a short form of `nexus --output json status`; with `--agents` it still prints the agent list.

### Fixed
- **`nexus push` brought dropped workspace files back.** A locally modified workspace file that the current fork no longer contains (shown as `DROPPED` by `nexus status`) was sent back into the new fork. It is now listed as skipped; `nexus push <path>` pushes it back on purpose. If the fork export cannot be read, nothing is skipped (previous behaviour).

4 net new tests; 788/788 passing, clippy/fmt clean.

## [0.28.12] - 2026-10-12

Devbox shell state in `nexus status`, `key=value` for `nexus env set`, and an arrow-key project picker for `nexus link`.

### Added
- **`nexus status` shows the devbox shell state** at the end of the `Workspace:` line: `[devbox shell: active]` inside this workspace's devbox shell (also in a subdirectory), `[devbox shell: active for <root>]` inside another project's devbox shell, and `[devbox shell: inactive, start with devbox shell]` when the workspace has a `devbox.json` but no shell is active. Nothing is shown when devbox is not used. Detection uses `DEVBOX_SHELL_ENABLED` and `DEVBOX_PROJECT_ROOT`. The JSON output (`nexus --output json status`) carries the same state as `devbox_shell` (`active`, `other_project`, `inactive`, `none`).
- **`nexus env set <KEY>=<VALUE>`** as an alternative to `nexus env set <KEY> <VALUE>`. The argument is split at the first `=`, so values may contain `=`. Missing values and mixing both forms are reported with a clear error.
- **`nexus link` project picker.** Projects are chosen with the arrow keys (Enter links, Esc cancels without changes), 15 per page, with the currently linked project preselected. Without a terminal (piped input, scripts) the numbered list with numeric input remains.

### Documentation
- README covers the new options above, plus the removal of dropped workspace files, `nexus pull --dry-run` and `.nexus/plugin.env` from 0.28.11.

## [0.28.11] - 2026-10-11

`nexus pull` cleans up workspace files the fork dropped, and the plugin env is available to devbox as a dotenv file.

### Added
- **Removal of dropped workspace files.** Workspace files (`devbox.json`, `scripts/devbox/**`) are recorded in the sync manifest with a `kind: workspace` marker (older entries are recognised by their shape). When the fork no longer contains a file that an earlier pull wrote, `nexus pull` deletes it if it is unchanged locally (`REMOVE`, empty parent directories are removed too). A locally modified file is never deleted: it is kept and reported (`KEEP ... modified, no longer in the workspace`). Files that pull never wrote are not touched.
- **`nexus status`** lists such files: unchanged ones as `ORPHANED` (the next pull removes them), modified ones as `DROPPED` (delete, or `nexus push` to add them back).
- **`nexus pull --dry-run`** previews the devbox workspace changes (create, update, kept files, removals) without writing anything.
- **`.nexus/plugin.env`.** The plugin variables are also written as a dotenv file (`KEY=value`, no `export`, values quoted only when needed) so devbox can load them with `"env_from": ".nexus/plugin.env"` (devbox only accepts paths ending in `.env`). `.nexus/env` stays for `nexus run`; both files are listed in `.nexus/.gitignore` and removed when the project has no plugin variables.

8 net new tests; 783/783 passing, clippy/fmt clean.

## [0.28.10] - 2026-10-10

Readable `nexus status`, a gitleaks config that actually scans, and two wording fixes for directives and shadow status.

### Changed
- **`nexus status` layout.** The first block has a `General` heading; all sections (General, Claude Code runtime, Git Identity Verification) share one key column, continuation lines (`Name:`, `Token:`, `ID:`) sit under the value column, `Environment` gets its own line group, and the Claude Code runtime heading is followed by a blank line like the other sections.
- **Git identity rows put the status before the expected value** (`local=<value>   [OK] expected=<value>`). The local and status columns are sized to the widest row (ANSI styling ignored), so the status stays aligned and visible next to long values such as signing keys. `nexus git verify` and the `gh` row use the same layout.
- **Root `CLAUDE.md` bootstrap:** when the directives rules file `.claude/rules/15-nexus-directives.md` is exported, step 2 reads "Apply the project directives (always loaded from `.claude/rules/15-nexus-directives.md`; readable copy: `<root>/directives.md`)"; otherwise the previous wording stays. The decision uses the export, because on a first pull the root file is written before the rules file. The file is still created once and never overwritten; `nexus deinit` recognises both wordings as the untouched template.
- **`nexus shadow status`:** when the server sets a shadow level, the local agentic block is shown as `Local shadow block (legacy): none|active` and the devbox block as `Workspace shadow (devbox files)`, instead of "Shadow mode is disabled" right below the server level.

### Fixed
- **Gitleaks pre-commit hook detected nothing.** `.gitleaks.toml` had no `[extend] useDefault = true`, so the custom config replaced the built-in ruleset and every scan passed. The defaults are now extended; the synthetic `gws_pat_` test fixture is allowlisted narrowly next to the existing `nxs_pat_` entries. A full history scan found no real secrets.

### Added
- **Gitleaks self-test in CI** (`scripts/ci/gitleaks_selftest.sh`, job `gitleaks`, pinned gitleaks 8.30.1): a synthetic token built at runtime must produce exactly one finding with the repo config, and `nexus-core/`, `nexusctl/`, `tests/` must produce none.

2 net new tests; 775/775 passing, clippy/fmt clean.

## [0.28.9] - 2026-10-08

Directives as short rules and the server shadow level; user-invoked skills.

### Changed
- **`.nexus/directives.md` is a compact rule list.** One `- MUST: <rule>` / `- SHOULD: <rule>` line per directive, grouped by category in the order the server sends (no longer alphabetical, no heading per directive). MUST/SHOULD comes from the new `level` field, falling back to `priority` (high/urgent = MUST) for older servers; a legacy `body` is kept as an indented continuation. The `nexus-platform` marker stays.
- **`nexus shadow` is a thin client of `policy.shadow`.** `nexus shadow on|ai|nexus|off` sets the project setting (`on` = `ai`) and applies the resulting exclude list at once; `nexus shadow status` shows the server level and the server exclude block. `off` also removes the old local shadow block. Unlinked workspaces and backends without `policy.shadow` keep the old local mode.
- The fallback `CLAUDE.md` bootstrap (used when `af_export` is unavailable) names `.claude/rules/15-nexus-directives.md` as the source Claude Code loads and `directives.md` as the readable copy, when the rules file exists.

### Added
- **`af_export.git_exclude` is applied on every pull** as a managed block in `.git/info/exclude` (`# >>> nexus managed exclude (server)`): paths the server stops sending (e.g. after `policy.shadow` goes back to `off`) leave the block, lines you wrote are never touched, paths already listed elsewhere are not duplicated, and unsafe entries (absolute, `..`, `!`, `#`, line breaks) are ignored. Files already tracked in git are never untracked automatically; pull prints a `git rm -r --cached <path>` hint per path. `af_export.shadow` is shown with the change.
- **User-invoked skills.** `invocation: user` from the skill export renders `disable-model-invocation: true` into the `SKILL.md` frontmatter of `.claude/skills/<id>/` and `<agentic_root>/skills/<id>/` (the server body's own frontmatter is stripped, so the key was lost before). Missing field = `model` (older servers). OpenCode has no equivalent; its command stub is unchanged.
- `ExportedDirective.level` / `source`, `ExportedSkill.invocation`, `AgentFileExportResponse.git_exclude` / `shadow` (all optional, additive).

### Verified
- The `policy.*` keys (`artifacts_language`, `docs_language`, `conventional_commits`, `no_em_dashes`, `personal_address`, `shadow`) appear in `nexus env keys` / `nexus env get` without CLI changes (schema is read dynamically); checked read-only against staging release-0.16.0 with the beta project, where `nexus status` also plans `CREATE .claude/rules/15-nexus-directives.md` through the generic CCX writer.
- 0.28.8 writes skill resources for claude-cli: the beta project's `.claude/skills/nexus-cr-review/` received its 4 resource files on a 0.28.8 pull.

12 net new tests; 773/773 passing, clippy/fmt clean.

## [0.28.8] - 2026-10-05

Install the Claude Code plugins a project selects in Nexus.

### Added
- **Managed plugins are installed, not only enabled.** `nexus pull --force` and `nexus run` (before every launch) install each `enabledPlugins` entry from `af_export.claude_settings` that Claude Code does not have yet: `claude plugin install <id> --scope project --json`. A plugin counts as present at user scope, or at project/local scope for this workspace (`projectPath`). A marketplace a missing plugin needs is added first from `extraKnownMarketplaces` (`claude plugin marketplace add <repo>#<ref> --scope project`, e.g. `gatewarden-nexus`) or refreshed if already registered. Never with `--yes` / `--accept-command`; each plugin is reported as `INSTALLED` / `PRESENT` / `FAILED` (with reason), and a failure never blocks the pull or the launch. Nothing is printed when everything is present. `nexus run` installs into the selected `--account`. `NEXUS_SKIP_PLUGIN_SYNC=1` skips the step.
- **Provenance in the CCX lock.** `.nexus/claude/manifest.lock.json` records the plugins Nexus installed (`plugins`). A plugin dropping out of the managed list is reported as `RELEASED`; nothing is uninstalled.
- **`nexus status`** marks managed plugins (`[managed]`) and shows the install scope and whether Nexus installed it (JSON: `managed`, `installed`, `scope`, `installed_by_nexus`).

### Fixed
- **`enabledPlugins` / `extraKnownMarketplaces` were replaced as a whole** on every pull, dropping plugins the operator enabled at project scope. Both are now merged per entry; a dropped entry is removed only if Nexus wrote it and it is unchanged (on an executioner switch, `--force` removes Nexus entries even if edited, never the operator's).
- **`nexus status` reported a plugin installed for another project as installed.** Project/local-scope installs only count for their own workspace.

Until now `nexus-core@gatewarden-nexus` was only enabled in `.claude/settings.json`; installing it relied on Claude Code's trust/install prompt. 16 net new tests; 761/761 passing, clippy/fmt clean. Verified end to end with Claude Code 2.1.289 in a scratch workspace (marketplace added, both plugins installed at project scope, unknown plugin reported without blocking, operator entry kept, second launch quiet).

## [0.28.7] - 2026-09-28

Project-local Zellij config per user.

### Added
- **Personal Zellij config.** `af_export.claude_workspace.zellij_config` (`{ path, body, sha256 }`, normally `.nexus/claude/zellij.local.kdl`) is written by `nexus pull` and now also by `nexus init` (which also writes the personal workspace layout now). It is handled like the layout: `sha256` and path checked, added to `.git/info/exclude`, recorded in the pull manifest (a local edit is kept unless `--force`; `nexus status` / `diff` / `reset` show it as a projection). When the backend stops sending the field, a file written by an earlier pull is removed (a locally edited one is kept and no longer managed).
- **`nexus run` passes the config to Zellij.** When `run_target.config` is set and the file exists, the workspace starts with `zellij --config <path> --layout <layout>`. If the file has not been pulled yet, the session starts with the global config and the Workspace row is a WARN ("run nexus pull"). An explicit `ZELLIJ_CONFIG_FILE` set by the user wins: no `--config` is passed and the row names it. `zellij --config` replaces the global `~/.config/zellij/config.kdl` for that session (Zellij has no include or merge); the CLI does not merge configs.
- **`nexus doctor claude` shows the Zellij config** a zellij workspace uses: project-local, `ZELLIJ_CONFIG_FILE`, or global (WARN when the project config is missing). JSON: `zellij_config: { source, label }`.

Older backends without the fields behave as before. The backend fields are not live yet; covered by unit tests against the proposed contract and smoke-tested against production (no field: unchanged; a stale pulled config is removed). 6 new tests; 745/745 passing, clippy/fmt clean.

## [0.28.6] - 2026-09-28

`.mcp.json` project binding and the staging follow-up to the per-user workspace and agent observer.

### Fixed
- **The Claude Code `nexus` MCP server got no `NEXUS_PROJECT_ID`.** `nexus init` and `nexus pull` now write it into `mcpServers.nexus.env` of `.mcp.json` as a literal (from `.nexus/config.toml`), like `opencode.json` already did, so project-scoped MCP tools work without an explicit `project_id`. A plain pull also rewrites an existing `.mcp.json` whose id is missing or stale (operator servers are kept), and `nexus run` adds or repairs it in place alongside the token refresh, so existing workspaces heal without a pull.
- **`export_warnings` were never shown in Claude Code projects.** They were only printed inside the `opencode.json` confirmation gate. Claude Code projects now print them too (no prompt, nothing is gated), e.g. the new `actors_not_exported`; the heading says "export warning(s)" instead of "model-routing warning(s)".

### Added
- **AgentHUD in `nexus doctor claude`.** When `claude_workspace.requires` contains `agenthud` (observer set to AgentHUD in My Settings > Workspace), doctor checks it and fails when it is missing. It is marked as third-party and unsupported: `--fix` prints the upstream install instruction (`npm i -g agenthud`) and never runs it. JSON output carries it as `third_party`. It is not in the default tool list.
- **`claude_workspace.observer_provider`** is parsed (any value, so future providers do not break pull) and shown when it is not `nexus`: in the pull line for the workspace layout (`observer agenthud`) and in `nexus doctor claude` (`observer_provider` in JSON).

### Changed
- `nexus status --agents` shows compact model names (`haiku-4-5` instead of a cut-off `claude-hai`); `--json` keeps the full model id.

7 new tests; 739/739 passing, clippy/fmt clean. Verified against staging.

## [0.28.5] - 2026-09-26

Claude Code workspace per user and the native Agent Observability renderer, CLI side of the matching backend release.

### Added
- **Personal workspace layout.** `af_export.claude_workspace` (`nexus.claude-workspace.v1`) is written by `nexus pull` to its `path` (normally `.nexus/claude/workspace.local.kdl`) after checking `sha256` and the path. The file and `.nexus/claude/observer/` are added to `.git/info/exclude`. It is recorded in the pull manifest: regenerated on every pull, a local edit is reported and kept unless `--force` (not `-y`), and `nexus status` / `diff` / `reset` show it as a projection (`nexus push` refuses it). `nexus run` keeps using `run_target.layout` with the existing precedence (`--plain`/`--workspace`, then `[run] workspace`, then the run target); while the personal layout has not been pulled yet it falls back to the committed `.nexus/claude/nexus-claude.kdl` with a WARN row.
- **`nexus status --agents [--watch] [--json] [--all] [--file <path>]`.** Folds the `nexus.agent-observation.v1` events in `.nexus/claude/observer/events.jsonl` per session and agent (later `null` values never erase known ones; an event without `agentId` is the session's main agent) and renders counts, the main agent with its subagents as a tree, background processes, state, current tool, runtime (counting up while working), model and repository/worktree. Sessions finished more than 30 minutes ago are hidden unless `--all`. `--watch` reads incrementally once per second, handles partial lines, rotation and truncation, and redraws in place; with `--json` it prints one compact DTO array per change. Local only: no config, login or network, so it also runs in a second terminal for `--plain` sessions. Without the file it reports "no observation data".
- **`nexus doctor claude [--fix]`.** Detects `claude`, `zellij`, `lazygit`, `ccusage` and `delta`; the required set comes from `claude_workspace.requires` (best effort, else the cached run target). Missing required tools fail (exit 1), optional ones are INFO, and the Claude Code version is checked against the CCX compatibility range. `--fix` prints devbox (devbox projects), brew or npm install commands and runs them only after confirmation or `-y`; optional tools are only listed. Supports `--output json`.
- **`nexus env set` shows the agent files a change assigns and unassigns** (`agent_files: { assign, unassign }`, e.g. an executioner switch), also for `--dry-run` ("would be assigned").

The backend `claude_workspace` field is not live yet (staging first); the layout handling is covered by unit tests against the proposed contract and awaits staging E2E. 16 new tests; 732/732 passing, clippy/fmt clean.

## [0.28.4] - 2026-09-26

Runtime switch without leftovers, plus workspace, git-hook and CCX safety.

### Added
- **`nexus pull` removes the projection of the runtime a project no longer uses.** `agent_owner` (`opencode` | `claude-cli`) can be switched at any time: after writing the selected projection, pull removes what Nexus had put on disk for the other runtime (new `projection_cleanup` module). It runs when the cached owner changed and whenever leftovers are still on disk (e.g. repos switched with an earlier CLI). This supersedes the 0.27.0 behaviour ("the stale-projection warning stays, nothing is deleted").
  - Switched to Claude Code: `.opencode/` commands, plugins and `package.json` Nexus recorded (pull manifest, sync manifest, rendered export content), OpenCode install artifacts (`node_modules/`, `package-lock.json`, `bun.lock`, `.gitignore`, `.DS_Store`). `opencode.json` loses the Nexus parts only: the operator's own `mcp` servers and `instructions` outside the agentic root are kept (the file goes when nothing else is left; a committed file is left alone without `--force`); `opencode.jsonc`, which Nexus never writes, only with `--force`.
  - Switched to OpenCode: CCX lock files and hook scripts (existing orphan rule), `.claude/skills/**` and `.claude/agents/*.md` Nexus rendered, the routing-guard inputs in `<agentic_root>/generated/`, the Nexus keys in `.claude/settings.json` (lock-recorded keys, hook registrations, baseline permissions, `includeCoAuthoredBy`, routing env; the file is deleted when only `$schema` remains), the Nexus servers in `.mcp.json`, the `CLAUDE.md` managed block (the file is deleted when only the untouched bootstrap template remains), then the CCX lock and empty directories. `.claude/settings.local.json` and files Nexus never wrote are never touched; `.claude/` goes only when empty.
  - Unmodified Nexus files are deleted. Locally modified ones, and files that only carry the `source: nexus-platform` marker, a registry plugin name or an actor frontmatter without a hash record (an edit cannot be ruled out), are kept and listed with a `--force` hint; a `CLAUDE.md` block the CCX lock does not record as written unchanged is kept too. `--force` / `--force-unmanaged` also remove them (and, for OpenCode, all of `.opencode/`); `-y` alone never does. `--force` on the `CLAUDE.md` bootstrap template keeps other tools' managed blocks (e.g. `next dev`'s `nextjs-agent-rules`). Removed files are dropped from the sync and pull manifests (kept ones stay recorded, a partial CCX lock keeps kept CCX files), so switching back recreates everything. Output: a `Projection cleanup:` section (`- path (projection removed)`, `~ path (Nexus settings removed)`, `! path (kept: modified locally)`); a second pull is a no-op.
  - Never deletes or rewrites through a symlinked directory (e.g. `.claude/skills` linked to a shared dotfiles tree).
  - Skipped when the backend could not tell the owner (unreachable, or no owner reported while the previous pull recorded Claude Code) or the `opencode.json` write was declined; a cleanup error is reported without aborting the pull.
- **Git hook self-heal.** At the end of every `nexus pull`, a repo shipping `.githooks/pre-commit` gets `core.hooksPath` set to `.githooks` when it is unset in every git config scope; a value set on purpose (global company hooks, husky, ...) is never overridden and only gets a hint. Warns when the hook runs `gitleaks` but gitleaks is not installed. With `.pre-commit-config.yaml` instead, pull only hints when its hook is not installed. Outside a git repository nothing happens.
- **Workspace overwrite guard.** When `devbox.json` or a `scripts/devbox/**` file is tracked in git, the local file equals `HEAD`, differs from what Nexus last delivered and the workspace fork has a different version, pull keeps it ("committed locally and differs from the Nexus workspace fork"; compare with `nexus diff`, then `nexus push` or `nexus pull --force`). A committed file that still equals the version Nexus last delivered is updated normally when the fork moved on. With `--force` (not `-y`) a guarded file is overwritten and listed in a prominent warning suggesting `git diff` / `nexus push`.

### Fixed
- **`permissions.deny` (and every nested managed setting) was never applied.** The backend sends `claude_settings.values` nested (`{"permissions": {"deny": [...]}}`), while merge, removal reconciliation, `status`/`diff` and the cleanup looked values up only by the dotted key `"permissions.deny"`. `ClaudeSettingsSpec::value()` resolves both forms; the next pull adds `Read(./.env)` / `Read(./.env.*)`.
- **Hook matchers were never updated.** An existing Nexus hook registration kept the matcher of the pull that first wrote it, so widened matchers (e.g. `mcp__nexus__.*` for session-guard and headroom-intercept) never took effect. A registration that holds exactly the Nexus adapter command now follows the backend matcher (entries the operator changed or extended stay untouched); removal matches the recorded command regardless of the matcher, so no registration is left pointing at a deleted hook script.
- **`nexus push` uploaded untracked scripts.** Files reported as "not tracked by Nexus, skipped" were still sent into the new workspace fork; only the tracked files are uploaded now.
- Agent files of the other runtime are skipped correctly with the legacy agentic root `.claude` (only `.claude/agents/` is Claude-only there).

### Changed
- `nexus status` reports leftovers of the unused runtime (not the mere presence of `.claude/`, which may hold the operator's own files) as STALE with the next action "run nexus pull to remove it"; `nexus reset` on it points to `nexus pull`.
- Agent files of the other runtime are skipped in both directions (pull and init; previously only `.opencode/**` for Claude Code projects). CCX files are applied and reported only for Claude Code projects, so an OpenCode project no longer gets `.claude/rules` etc.
- `nexus init` creates `.opencode/commands/` and installs OpenCode plugins only for OpenCode projects (and in the offline default).
- Rendered `.claude/skills/**` and `.claude/agents/*.md` and registry-downloaded OpenCode plugins are recorded in the pull manifest, so a later switch can tell them from local edits. `.mcp.json` / `opencode.json` get the Nexus server back when it is missing, and the routing-guard `env` keys are re-added to an existing `.claude/settings.json`.
- **Workspace files ignore trailing-newline-only and JSON key-order differences** in pull, status, diff, push and reset: a `devbox.json` committed with a final newline by an end-of-file fixer no longer flip-flops on every `nexus pull --force`, and a freshly pushed `devbox.json` (the backend returns it with its own key order) is no longer reported as UPDATE. Written workspace files end with exactly one newline. The v1 workspace fallback now skips locally modified files like v2 (one shared `sync_workspace_file`).

Verified end to end on a copy of test repo 701 (staging): `claude-cli` pull removing old `.opencode/` leftovers, switch to `opencode` and back, `--force`, each followed by a no-op pull. 44 new tests; 716/716 passing, clippy/fmt clean.

## [0.28.3] - 2026-09-25

### Added
- **`nexus run --plain` / `--workspace <none|zellij>`** and a local preference `[run] workspace` in `.nexus/config.toml`. Precedence: flag, then the local preference, then the project's `run_target.workspace`. `--plain` equals `--workspace none` and starts the tool directly; everything else `nexus run` does (preflight, env injection, gh profile, `--account`, headroom env, session summary) stays active. Unsupported values fail with the list of supported ones. Both flags work for Claude Code and OpenCode and combine with `--tool` (with `--tool` alone the project's workspace default does not apply). `nexus pull` never touches `[run] workspace`.
- The pre-launch check has a `Workspace` row naming the workspace and its source (`INFO` for a flag or local override, `PASS` for a working project default, `WARN` when zellij or the layout is missing; it replaces the former separate hint line). The former `Workspace` row (linked project) is now labelled `Project`. `nexus status` shows a local override in the Environment line, and the session summary prints the workspace used.

9 new tests (precedence and rows per source, `--plain` equals `--workspace none`, unsupported value, zellij/layout missing, OpenCode target without workspace, `--tool` combinations, CLI parsing, `nexus pull` preserving `[run] workspace`). 672/672 tests passing, clippy/fmt clean.

## [0.28.2] - 2026-09-25

### Fixed
- **`nexus run` session summary no longer shows another session's headroom numbers**. The headroom-intercept adapter writes `session_summary` only for sessions with activity; for a session without one the CLI used to fall back to the most recent older summary (e.g. yesterday's, from an adapter that did not log `mode`, hence "unknown mode"). Only summaries written at or after the run start are used now. Without one, the summary prints `Headroom: <mode> mode, no activity this session`, with the mode taken from `.nexus/headroom-gate-state.json` (`mode`, then `requestedMode`), falling back to `HEADROOM_MODE`; "unknown" only when neither exists. A summary without `mode` also uses this fallback.

4 new tests (stale summary ignored, current summary used, missing mode falls back to gate state, env fallback / unknown). 667/667 tests passing, clippy/fmt clean.

## [0.28.1] - 2026-09-25

Staging acceptance findings for v0.28.0.

### Fixed
- `AGENTS.md` and `CLAUDE.md` agent files are classified as **projection** (the backend regenerates them on every export and `af_sync` push rejects them): a local edit is DRIFTED with a `nexus reset` hint, `nexus push` refuses them, and `nexus stash` no longer stashes them.
- `<agentic_root>/directives.md` is now visible to `nexus status` / `nexus diff` / `nexus reset` as a projection generated from the project directives. `nexus pull` records its hash, so a local edit (DRIFTED) is distinguishable from a new backend version (UPDATE).
- `nexus diff` for content now uses the backend version as the base (`--- backend` / `+++ local`), so local additions show as `+`. Projection diffs are unchanged (local base, `+` = what the next pull writes).
- Drifted `.claude/rules/*` files no longer suggest `nexus env set claude.profile` (several rules ship with every profile); the hint is `nexus reset`. The push refusal only mentions the dashboard for skills.

Confirmed (no change needed): the UPDATE check ignores `generated_at`, so a timestamp-only re-export is not reported.

3 new tests, 3 updated to the new classification. 663/663 tests passing, clippy/fmt clean.

## [0.28.0] - 2026-09-25

One command per function group (revised specification).

### Added
- **Shared workspace classification** (`workspace_state`): every managed file is *content* (assigned agent files, `devbox.json`, `scripts/devbox/**`) or *projection* (CCX files, generated agent files such as `ccx-*`, `actor-profile-*`, `actors-json`, `env-nexus-local`, `rtk-filters*` and the headroom plugin, skills and OpenCode commands rendered by pull, the `CLAUDE.md` managed block, managed `.claude/settings.json` keys), with the same rules `nexus pull` applies. Unmanaged files are never listed; the non-selected runtime's projection is reported as STALE and never deleted.
- **`nexus status`** now also shows the agent environment (what `nexus run` starts), the Claude Code runtime (version vs. `ccx.compatibility.claudeCode`, plugins, last headroom summary), git identity (as `nexus git verify`), and every non-clean file with class, state and next action (`nexus push`, `nexus reset <path>`, `nexus env set ...`, `nexus pull`). `--output json`; exit 0 clean, 1 pending.
- **`nexus diff [path]`**: unified diffs for content (local vs backend) and projection (local vs what the next pull writes), key-level for managed settings and the `CLAUDE.md` block. Read-only; exit 1 when differences exist.
- **`nexus push [path]`**: content only. Modified agent files go through the agent-file sync; devbox changes become a workspace fork as before (`--name`, `--dry-run`, `--adopt-local` unchanged). Projection files are refused with the setting to change instead (e.g. `.claude/statusline/*` -> `nexus env set claude.hud`), so generated file keys never reach `af_sync` push.
- **`nexus reset [path]`**: content returns to the backend version, projection files to what the next pull writes (CCX lock, pull manifest, `CLAUDE.md` block hash and single settings keys updated accordingly). Without a path, all pending changes after one confirmation (`-y` skips it).
- **`nexus env get [key]` / `nexus env keys` / `nexus env set <key> <value> [--dry-run] [--pull]`** against `GET`/`PATCH /api/mcp/projects/{id}/settings`. Keys, types and allowed values come from the backend `schema`; bool values accept `true`/`false` (also `on`/`off`), nullable keys `unset`/`null`. `set` sends `expected_revision`, prints `changes` (empty = no-op), prints 400 `details` per field, reports 403 verbatim, and on 409 re-reads, shows what changed and retries once on confirmation. `claude.*` keys on an OpenCode project print a note. `--pull` runs `nexus pull` afterwards. Backends without the endpoint get a clear hint instead of a bare 404.
- **`nexus stash`** now also stashes modified agent content files (projection files never).

### Changed
- `nexus sync status|push|reset` and `nexus claude status|diff` are hidden, deprecated aliases for one release: they print the new command and delegate (`sync push/reset <file_key>` map to `nexus push/reset <path>`).
- Agent-file hashes are compared without the `generated_at:` line the backend re-stamps on every export (raw hashes recorded by older CLIs still match), so a local edit is reported as MODIFIED instead of CONFLICT, and pull records a hash that stays valid for the file on disk.
- When the backend sends several agent files for one `target_path`, pull (and status) use the first one and print a warning naming the ignored file keys, instead of letting them overwrite each other on every pull.

### Removed
- The old `nexus sync status` / `sync reset` implementations (replaced by `nexus status` / `nexus reset`).

28 new tests (classification per class incl. the timestamp case, projection detection, next actions, path matching, push refusal, reset per kind incl. CCX lock and single settings key, stash of agent files, duplicate agent files, env value parsing and schema handling, CLI parsing incl. deprecated aliases, and the settings endpoint against a local HTTP stub: GET, PATCH 200 with the exact request body, 400 details, 403, 409 revision). 661/661 tests passing, clippy/fmt clean.

## [0.27.0] - 2026-09-25

v0.26.0 acceptance findings and a single start command.

### Changed
- **`nexus run` follows the backend's `run_target`** (new `af_export.run_target: { tool, workspace, layout? }`, cached in `.nexus/config.toml` by `nexus pull` so `--no-db` resolves the same start). `workspace: "zellij"` starts zellij with the CCX layout through the full `nexus run` path (pre-launch checks, env injection, gh profile, `--account`, session summary); if zellij or the layout is missing, Claude Code starts directly with a one-line hint. Otherwise `run_target.tool` starts. `--tool` stays an explicit override; backends without `run_target` keep the previous `run.default_tool` / `agent_owner` resolution.
- **One runtime per project.** `agent_owner` is `opencode` or `claude-cli`; absent, unknown and the retired `both` value count as OpenCode (`config::is_claude_owner`). `nexus pull` / `nexus init` render exactly one projection: no `.opencode/commands`, `.opencode/plugins`, `opencode.json` or `.opencode/**` agent files for claude-cli projects, and no Claude Code projection (`.mcp.json`, `.claude/**`, `CLAUDE.md`) for OpenCode projects. The stale-projection warning stays (nothing is deleted).
- **`nexus claude launch` is deprecated**: hidden alias that prints "use nexus run" and delegates to it. README documents `nexus run` as the only start command.
- **Plain `nexus pull` no longer prompts for unchanged files.** Skills, skill resources and OpenCode commands are rendered and compared with disk: identical files are skipped silently, files unmodified since the last pull (hash in `<agentic_root>/generated/pull-manifest.json`) are updated without a prompt, and only locally edited files are listed and confirmed with one prompt. Declining keeps just those files; the rest of the pull (including CCX reconciliation) always continues. `nexus init` uses the same renderer and hash record.
- Agent files, `directives.md`, `devbox.json`, workspace scripts, `opencode.json`, `.mcp.json`, `model-routes.json`, `<agentic_root>/env` and `.claude/skills/` are no longer rewritten or reported when their content is unchanged (agent-file comparison ignores the `generated_at:` line the backend re-stamps on every export). Files Nexus wrote that cannot carry the `source: nexus-platform` marker (YAML/TOML/JSON) are recognised as managed via the sync manifest instead of being reported as user-managed.
- **`nexus upgrade` verifies the whole chain.** Releases now publish `install.sh` and `install.sh.sha256`; `nexus upgrade` fetches both from the latest GitHub release, verifies the SHA-256 in-process, and aborts on a missing or mismatching checksum. Only releases without the asset fall back to `nexus.gatewarden.eu` (verified when a checksum is published there).

### Fixed
- The "Existing .claude/ files detected ... nexus import" hint no longer lists Nexus-generated files (marker, nexus-managed block, sync manifest, or a claude-cli project's `.claude/settings.json`).
- No more `!! .env.nexus.local is a protected file, refusing to overwrite` on every pull: existing protected scaffolds are skipped silently (write-if-missing).
- The final tip names what `nexus run` starts (OpenCode, Claude Code, or the Claude Code workspace) instead of always "OpenCode".
- Doubled dot in pull output paths (`..nexus/env`, `..nexus/generated/model-routes.json`) and in the `.nexus/env` header.

14 new tests (run_target resolution for all shapes incl. zellij/layout missing, `--tool` override, fallback and legacy `both`; generated-file classification, pull twice without prompt or writes, locally edited file prompts only for itself, force; import-hint filtering; run tip labels; agent-file timestamp comparison; install-script checksum; run_target cache); MCP/run tests updated to the one-runtime rule. 633/633 tests passing, clippy/fmt clean.

## [0.26.0] - 2026-09-24

Completes the CCX (Claude Code Experience) CLI scope.

### Added
- **Per-file CCX reconciliation in `nexus pull`.** New `af_export.ccx: { bundle, version, revision, compatibility.claudeCode }` field. When present, `agent_files` with category `claude_experience` are no longer written unconditionally: each is classified against the CCX lock (`<agentic_root>/claude/manifest.lock.json`) as create/clean/updated/drifted/conflict/unmanaged/adopt/orphaned and handled per the CCX state table. Local edits and never-managed files are kept and reported. Orphaned files (still locked, no longer sent) are deleted only if unmodified. The lock records bundle metadata and the sha256 of the exact bytes written, and is rewritten once, only after every CCX file was reconciled. When `ccx` is absent, nothing CCX-specific happens and an existing lock is left untouched.
- **Migration rule:** on the first CCX-aware pull (no lock, or a v0.25.x lock without a revision), hashes from `.nexus/sync-manifest.json` stand in for lock hashes, so files written by earlier CLIs are recognised as managed.
- **`nexus pull --force` / `--force-unmanaged` for CCX files.** `--force` overwrites drifted/conflicting files, deletes modified orphans, and replaces a locally edited `CLAUDE.md` block; `--force-unmanaged` additionally replaces files never managed by Nexus. `-y/--yes` deliberately does not imply either, so accepting prompts never discards local edits.
- **`CLAUDE.md` managed block conflict handling.** The sha256 of the block text is recorded in the lock; if the block was edited locally and a different block arrives, it is kept and reported as CONFLICT unless `--force`.
- **CCX section in the pull output** (CREATE/UPDATE/CLEAN/DRIFTED/CONFLICT/UNMANAGED/ADOPT/ORPHANED per file, the `CLAUDE.md` block, a SETTINGS line per managed key, and a HOOKS line per removed hook adapter).
- **`nexus claude status`**: read-only overview (only network call: `af_export`) of desired vs. locked bundle revision, per-file state, managed settings keys, `CLAUDE.md` block, `claude --version` vs. `compatibility.claudeCode` (warns outside the range), enabled plugins vs. `claude plugin list --json` (skipped if unavailable), and the last headroom `session_summary`. Supports `--output json`. Exit 0 when clean, 1 when changes are pending or conflicts exist.
- **`nexus claude diff`**: unified diff (local vs. desired) for every non-clean CCX file, key-level diff for managed settings, and the `CLAUDE.md` block. No writes; same exit codes.
- **`nexus claude launch`**: runs `<agentic_root>/claude/nexus-claude.kdl` through the regular `nexus run --tool zellij -- --layout <file>` path (all pre-launch checks and env injection) when the layout exists and zellij is on PATH; otherwise falls back to `nexus run --tool claude` with a hint. Supports `--account`, `--force`, `--skip-checks`.

### Fixed
- `classify_file_state()` classified a locked file whose local content already equals the desired content as CONFLICT when the lock hash was stale (e.g. after a pull that wrote files but failed before saving the lock). It is now CLEAN, per the state table (`clean: L == D`).
- Settings reconciliation now also drops array entries of a **still-managed** key that Nexus previously added but no longer sends (e.g. one entry removed from `permissions.deny`), keeping operator-added entries.
- The CCX lock's `applied_at` is now an ISO 8601 UTC timestamp (was epoch seconds).

### Changed
- `merge_claude_generic_settings()` now delegates to a pure `apply_generic_settings()`, which `nexus claude status`/`diff` run on a copy, so the commands never disagree with what a pull would do.
- New workspace dependency: `similar` (unified diffs).

30 new unit tests (every state-table row through the pull wiring incl. pull-twice-all-clean, drifted then `--force` restore, orphan deletion/keep/drop, sync-manifest migration incl. a v0.25.x settings-only lock, path traversal rejection, lock untouched on apply error, `CLAUDE.md` block conflict/force/update, still-managed array entry removal, settings change descriptions, version range and plugin list parsing, CLI parsing). 619/619 tests passing, clippy/fmt clean.

## [0.25.1] - 2026-09-24

### Added
- **Hook adapter removal when Nexus stops managing one** (the same "stopped sending" problem as the v0.25.0 settings-key removal), e.g. when a project enables the `nexus-core` Claude Code plugin which carries the same five hooks and `claude_hook_adapters` becomes empty as a result. `merge_claude_hooks()` now records each adapter's registrations (event/matcher/command) and hook-file SHA-256 in the CCX lock (`<agentic_root>/claude/manifest.lock.json`), and on a later pull removes only the exact `.claude/settings.json` hook entries Nexus itself wrote (matched on event, matcher, and command) plus the corresponding file under `.claude/hooks/` -- but only if that file's content on disk still matches what Nexus last wrote there. An operator's own hook entries and any locally-modified hook script are left untouched.

4 new unit tests (removal of an entry no longer present, preservation of an operator-customized hook file, preservation of an operator's own settings entry for the same event, and confirmation a still-managed adapter is never reported as removed). 589/589 tests passing, clippy/fmt clean.

## [0.25.0] - 2026-09-24

### Added
- **CCX lock foundation and settings-key removal**, closing the gap explicitly flagged as missing in v0.24.0: `merge_claude_generic_settings()` now removes a `.claude/settings.json` key (or array entries) that Nexus used to manage but no longer sends, without ever touching a value the operator changed themselves. New `<agentic_root>/claude/manifest.lock.json` (CLI-owned, atomic write via temp file + rename) records the settings state from the last pull; on the next pull, any key present in the lock but absent from the new `claude_settings.managed_keys` is removed if (and only if) its current value still matches what the lock recorded, and for array values only the lock's own entries are removed, leaving operator additions untouched.
- New `nexusctl::cmd::ccx` module also includes `classify_file_state()`, the full per-file reconciliation state machine (create/clean/updated/drifted/conflict/unmanaged/adopt/orphaned) from the CCX specification, built and unit tested against every row of the state table now so the next phase is pure wiring rather than new design. Not yet consumed by `nexus pull`.

### Deferred
- Per-file CCX pull wiring (writing CCX-governed files with lock-tracked hashes, the migration-adoption rule, `--force`/`--force-unmanaged` semantics, orphan deletion), the CLAUDE.md-block conflict path, the CCX pull output section, and the three new `nexus claude status`/`diff`/`launch` commands remain open, tracked against the same follow-up dispatch. The lock format's `bundle`/`version`/`revision` fields are `Option`al for now (populated once that wiring lands) so the lock can already track settings-merge history on its own in the meantime.

15 new unit tests (lock round-trip incl. atomic-write and corrupt-file handling, all 8 state-table rows, settings-key removal across scalar/array/still-managed/no-previous cases, and 2 end-to-end tests through `merge_claude_generic_settings`/`render_claude_projection` simulating two pulls). 585/585 tests passing, clippy/fmt clean.

## [0.24.0] - 2026-09-24

### Added
- **Generic `.claude/settings.json` merge from `af_export.claude_settings`**. New `claude_settings: { managed_keys, values }` af_export field; new `merge_claude_generic_settings()` sets/replaces each managed dot-path (e.g. `permissions.deny`, `statusLine`, `attribution`, `enabledPlugins`, `extraKnownMarketplaces`) on every init/pull. Array values under a managed path are unioned with any existing entries rather than replaced, so an operator's own `permissions.deny` rules are preserved alongside Nexus's. `attribution` (Claude Code 2.1.281+) is delivered through this generic mechanism; the existing `includeCoAuthoredBy` write (v0.21.2) is unchanged for older CLIs.
- **Root `CLAUDE.md` managed block.** New `claude_md_managed_block` af_export field (markdown); new `merge_claude_md_managed_block()` maintains it between `<!-- BEGIN:nexus-managed -->`/`<!-- END:nexus-managed -->` markers on every init/pull. Everything outside the markers is user-owned and never rewritten; if no markers exist yet, the block is inserted at the top once, preserving the rest of the file (including other tools' own managed blocks, e.g. a Next.js `nextjs-agent-rules` block) untouched below it.
- **Path traversal hardening for `write_agent_file`.** The existing guard only rejected `..` components; a `target_path` that was merely *absolute* (e.g. `/etc/passwd`) previously slipped past it, since `Path::join` on an absolute path replaces the base entirely rather than nesting under it. New `validate_agent_file_target_path()` rejects any absolute path component in addition to `..`, then confirms in depth that the joined, lexically-normalized result still starts with the workspace root. Used by both `nexus init` and `nexus pull`.

### Deferred
- The CCX lock/manifest (`.nexus/claude/manifest.lock.json`, per-file clean/updated/conflict/create/unmanaged state, `--force-unmanaged`) and the new `nexus claude status`/`nexus claude diff`/`nexus claude launch` commands from the same specification are a substantially larger, separate subsystem and are not part of this release. `merge_claude_generic_settings()` does not yet remove a managed key that a project stops sending (needs the lock to track prior state) -- every call is purely additive/replacing for whatever `managed_keys` the current `af_export` lists. Tracked as nexus-cli follow-up work.

25 new unit tests (path hardening, generic settings merge across top-level/nested/array-union/idempotency/preservation cases, CLAUDE.md managed-block creation/replacement/coexistence). 572/572 tests passing, clippy/fmt clean.

## [0.23.0] - 2026-09-24

### Changed
- **Per-project `gh` CLI profile handling now implements the accepted design**, superseding the behaviour shipped hours earlier in v0.22.0 (the design was amended right after that release, so v0.22.0 shipped the superseded variant). The bug in v0.22.0: an empty profile directory caused `nexus run` to strip `GH_TOKEN`/`GITHUB_TOKEN` and launch with an unauthenticated `GH_CONFIG_DIR`, silently defeating `gh` for the whole session.
- **Input source switched** from `git_config.gh` to `project.gh_effective` (`{ host, user, profile, source, origin }`). A `null`/absent `gh_effective` leaves the environment completely untouched, exactly as before.
- **Empty profile is now seeded, not silently broken.** When the profile has no cached login, `nexus run` resolves a token per `source` (`keyring` via `gh auth token`, `env:<VAR>`, or `auto` trying keyring then `GH_TOKEN` then `GITHUB_TOKEN`), verifies it via `gh api user` against the expected user, prompts `Import GitHub login <user> from <source> into profile <profile>? [Y/n]` (auto-accepted by the global `-y`/`--yes` flag), and writes it into the isolated profile via `gh auth login --with-token` on stdin. The token is never logged, printed, or passed as a command argument at any point.
- **Hard safety rule: if seeding is impossible, the resolved token belongs to the wrong user, or the operator declines, the environment is left *completely* untouched** (no `GH_CONFIG_DIR`, no token stripped) and a warning with the exact one-time login command is printed instead. A session must never end up less authenticated than it would have been without Nexus.
- `nexus run` and `nexus pull` now print a login follow-up line (e.g. `GitHub: octocat@github.com via profile octocat (project)`) reflecting the resolved identity, or the next-step hint if none is authenticated yet. `nexus pull`'s version is informational only and never attempts seeding.
- `nexus git verify`'s `gh` check now reads `gh_effective` instead of `git_config.gh` (same verification logic, `gh api user --jq .login --hostname <host>`, unchanged output shape). `nexus git verify`/`nexus git apply` also now tolerate a project with `gh_effective` but no `git_config` at all (previously required `git_config` to be present for either subcommand to do anything).
- New `nexus_core::api::GhEffective` type. `git_config.gh`/`GhConfig` are kept for backward wire deserialization but are no longer read by any nexus-cli logic.

25 new/updated unit tests across the seeding-source priority logic, verify-output classification, host-override rules, and the login-hint/status-line formatting. 545/545 tests passing, clippy/fmt clean.

## [0.22.0] - 2026-09-24

### Added
- **Per-project `gh` CLI profile support** (targeting the nexus-app 0.14.0 release). Projects can now declare `git_config.gh = { host, user, profile }`; the GitHub token itself never leaves the operator's machine and never passes through the Nexus backend, only the local profile name is recorded.
  - `nexus run` (all tools, not just Claude Code): when `git_config.gh` is set, launches the child process with `GH_CONFIG_DIR=~/.config/nexus/gh-profiles/<profile>` (created with `0700` permissions if missing) and strips `GH_TOKEN`/`GITHUB_TOKEN`/`GH_ENTERPRISE_TOKEN`/`GITHUB_ENTERPRISE_TOKEN` from the child environment, printing a one-line notice naming which variables were removed. Sets `GH_HOST` for a non-`github.com` host. Never modifies the parent shell, never runs `gh auth switch`, never writes a token to disk. `--show-env`/`--dry-run` show `GH_CONFIG_DIR`/`GH_HOST` and the names (not values) of any removed token variables.
  - New "gh Auth" pre-launch check: warns (never blocks) if the profile has no cached login for its host yet, printing the exact one-time command to run (`GH_CONFIG_DIR=... gh auth login --hostname <host>`).
  - `nexus git verify` gained a `gh` check: resolves the active login via `gh api user --jq .login --hostname <host>` under the profile's isolated `GH_CONFIG_DIR` and reports ok / mismatch (active vs. expected) / not logged in / `gh` not installed. `nexus git apply` is unchanged for `gh` (login is interactive by design; nothing to apply).
  - New `nexus_core::api::GhConfig` type and `GitConfig.gh: Option<GhConfig>` field (additive, no wire schema change).

### Confirmed
- `includeCoAuthoredBy` (shipped in v0.21.2): a missing `git_config.include_co_authored_by` is, and continues to be, treated as `false` (suppressed), matching nexus-app's own migration backfill for existing projects.

## [0.21.4] - 2026-09-24

### Added
- **`.claude/settings.json` now pre-approves a baseline of 14 read-only, side-effect-free Nexus MCP tools** (`session_list`, `kb_memory`, `kb_search`, `kb_get`, `dispatch_sweep`, `dispatch_inbox`, `dispatch_get`, `task_list`, `sk_list`, `sk_get`, `pd_list`, `project_list`, plus `session_create`/`session_append` on the same "expected every session, low risk" basis), reducing first-session approval-prompt friction for the calls every session-bootstrap skill makes in its opening turns. New `merge_claude_baseline_permissions()` follows the same idempotent, non-destructive merge pattern as the existing hooks and `includeCoAuthoredBy` merges: only appends missing entries into `permissions.allow`, never removes or reorders an operator's own additions, only rewrites the file when something actually changed. Deliberately excludes anything that creates, mutates, or deletes platform state (`adr_decide`, `task_create`, `dispatch_resolve`, `sk_update`, `doc_ingest`, `doc_delete`, etc.), which stay gated behind explicit per-session approval.
- **`nexus pull` now warns when a stale toolstack projection is left on disk after an `agent_owner` flavor change.** `pull` is intentionally additive-only and never deletes an unselected projection, so switching a project's flavor (e.g. `both`/`opencode` to `claude-cli`) previously left the no-longer-selected projection's files (`.opencode/` or `.claude/`) silently orphaned. An explicit warning is now printed instead, without auto-deleting anything, consistent with this codebase's conservative stance on operator data.

Both are follow-ups to a live `claude-cli` diagnostic pass against Nexus Showcase Beta, in the same vein as the `description`/`command_slug` fix shipped in v0.21.3.

## [0.21.3] - 2026-09-23

### Fixed
- **Skill `SKILL.md` writers no longer discard the backend's `description` and `command_slug`, and no longer duplicate frontmatter**. All three local skill writers (`write_claude_skill` in the Claude Code renderer, and `write_skill` in both `nexus init` and `nexus pull`) rebuild their own frontmatter block around `ExportedSkill.body` using a hardcoded local template that only carried `skill_id`/`name`/`version`/`source` (plus `command_slug` in the OpenCode writers only). `description` was dropped everywhere, which meant Claude Code's `/` command palette fell back to a raw slug or a blank summary instead of the platform-configured one-line description.
- Investigating this surfaced a second, more serious defect confirmed live in this repo's own `.nexus/skills/` workspace state: `ExportedSkill.body` already carries its own frontmatter block from the backend, which the local template was duplicating verbatim underneath its own, producing two stacked frontmatter blocks in the same file. New `claude_render::strip_frontmatter()` removes the backend's block before the local template rebuilds its own; used by all three writers.
- `description` is now written as a quoted, escaped YAML string (new `claude_render::yaml_escape()`) since free-text descriptions may contain `:` or other characters that break an unquoted YAML scalar; absent means an empty string is written, not the field being omitted, so the frontmatter shape stays uniform across skills.

## [0.21.2] - 2026-09-23

### Fixed
- **Claude Code no longer silently adds a `Co-Authored-By: Claude ...` trailer to commits** (escalated to a hard blocking requirement). Previously this depended entirely on an agent remembering the project directive against AI self-references on every single commit, which kept being missed. `includeCoAuthoredBy` (Claude Code's own runtime setting for this, verified against the shipped `cli.js`) is now written into `.claude/settings.json` from the project's `git_config.include_co_authored_by`, uninverted in Claude Code's own semantics (`true` means the trailer is added). Absent means suppress: a project with no value configured (created before this shipped) gets `includeCoAuthoredBy: false` written, not Claude Code's own default, since the whole point is that operators must not have to remember to configure this per project.
- The merge runs on every `nexus init`/`nexus pull`, not just at first creation, and is safe against an already-existing, operator-customized `settings.json`: only the `includeCoAuthoredBy` key is touched, every other key (including the `hooks` block of the hook adapters) is preserved verbatim. New `nexus_core::api::GitConfig::include_co_authored_by` field (additive, `serde(default)`, no schema change on the wire since `git_config` already reaches the CLI through the existing project-detail endpoint).

## [0.21.1] - 2026-09-22

### Added
- **`nexus run --account default`: reserved alias for the implicit `~/.claude` identity** (follow-up to `--account` in v0.21.0). Previously the only way to use the already-logged-in default Claude identity was to omit `--account` entirely; every literal name unconditionally created a new, unauthenticated directory. `--account default` now behaves identically to omitting the flag (no `CLAUDE_CONFIG_DIR` override, no directory created), so scripts and aliases can always pass an explicit `--account <name>` regardless of how many real named accounts currently exist. Never warned about on non-`claude-cli` projects (unlike a real name), and never treated as a creatable/reservable slot: a literal `default` directory under `claude-accounts/` can never be created via `--account`. The pre-launch check panel shows `default (~/.claude, explicit)` to confirm the explicit choice was honored, distinct from the implicit `default (~/.claude)` shown when `--account` is omitted.
- The `--account` resolution logic was split into a pure decision core (`resolve_account`) separate from directory creation, so the `default`-alias behavior, the non-claude-project warning, and the real-account-name path are each independently unit tested without filesystem or network I/O.

## [0.21.0] - 2026-09-21

### Added
- **`nexus run --account <name>`: named Claude Code account switching for multiple Claude Max subscriptions** (built after the v0.20.2 billing-auth fixes). Claude Code derives its Keychain credential storage key from `CLAUDE_CONFIG_DIR`; pointing an invocation at a Nexus-managed directory under `~/.config/nexus/claude-accounts/<name>/` gives that name its own isolated login and OAuth refresh cycle, entirely client-side. Nexus never stores or is aware of which account is selected; this is a pure local runtime convenience, scoped strictly to `claude-cli`/`both` projects (`agent_owner` gate via `wants_claude()`), and has no effect (with a warning) elsewhere. Without `--account`, behavior is unchanged (default `~/.claude`). A new "Account" entry in the `nexus run` pre-launch check panel shows which account name (or the default) is active, so the operator is not guessing.
- **Explicit only, by design**: a single named account per invocation, never automatic. There is no quota/rate-limit detection, no rotation list, and no fallback-on-failure logic, matching the operator's own posture of manually switching between their own subscriptions rather than tooling silently deciding for them. An already-set `CLAUDE_CONFIG_DIR` in the shell is never overwritten.
- Account names are validated before use (`validate_account_name`): plain alphanumeric/`-`/`_` identifiers only, rejecting empty names, `.`/`..`, and path separators, so a name cannot escape `~/.config/nexus/claude-accounts/`.

## [0.20.2] - 2026-09-21

### Fixed
- **`nexus run --force` no longer skips pre-launch checks entirely** (regression found and reproduced live within minutes of the v0.20.1 release). The `Command::Run` dispatch in `mod.rs` computed `skip_checks || force`, so passing `--force` alone (without `--skip-checks`) skipped the whole `run_prelaunch_checks` panel, including the just-shipped Billing Auth check that is deliberately not supposed to be bypassable by `--force`. `--force` is documented as "skip pre-launch confirmation prompt (non-interactive/CI mode)" and must not imply skipping the checks themselves. Extracted the call-site mapping into `should_skip_prelaunch_checks(skip_checks, force)` (now `skip_checks` alone) with 3 dedicated regression tests pinning the exact bug shape, since the previous fix's unit tests exercised `run_prelaunch_checks`'s internal logic in isolation and could not see this call-site wiring bug.

## [0.20.1] - 2026-09-21

### Fixed
- **`nexus run` now hard-fails when an inherited `ANTHROPIC_API_KEY` or `ANTHROPIC_AUTH_TOKEN` would silently defeat a Claude Max subscription**. Claude Code's auth precedence puts these credentials ahead of the Keychain OAuth subscription login: if either is present and non-empty, `claude` authenticates via metered API-key billing instead of the Max subscription, with no warning or error in the common case. Nexus workspaces commonly carry `ANTHROPIC_API_KEY` in `.env.nexus.local` for unrelated reasons (BYOK provider keys, other tooling), and `nexus run` already injects those vars into the process environment before spawning the tool, so this was the default shape of such a workspace, not a contrived edge case. This new "Billing Auth" pre-launch check is scoped strictly to `claude-cli`/`both` projects (`direct_provider`/`nexus_gateway` projects rely on `ANTHROPIC_API_KEY` and are unaffected), and unlike every other pre-launch check it is deliberately NOT bypassable via `--force`: this is a billing-correctness bug, not a UX rough edge.

## [0.20.0] - 2026-09-21

### Added
- **`nexus run` and `nexus preflight` now respect the project's `agent_owner`** instead of assuming OpenCode. `nexus run --tool claude` already worked mechanically, but every surrounding check was OpenCode-specific, so a `claude-cli` project got actively misleading output.
- `[project].agent_owner` is cached in `.nexus/config.toml` by `nexus link`, `nexus init`, and `nexus pull`, so launch-time commands resolve the tool flavor without a network round-trip. `nexus run` additionally refreshes it from `af_export` when it is talking to the backend anyway (no extra request). New `nexus_core::config` helpers: `load_agent_owner`, `update_agent_owner`, `tool_for_agent_owner`.
- `nexus preflight` checks for the `claude` binary, gated on `agent_owner` being `claude-cli` or `both`. OpenCode-only projects are never told to install a binary they do not launch.

### Changed
- The `nexus run` pre-launch MCP config check inspects the artifact that actually applies to the flavor: root `.mcp.json` for `claude-cli`, `opencode.json` for `opencode`, both for `both`. Previously a `claude-cli` project was warned "No opencode.json - run 'nexus init'" about a file it is never supposed to have.
- The post-session Headroom section detects the Claude Code hook adapter under `.claude/hooks/` (shipped in 0.19.0) in addition to the OpenCode plugin at `.opencode/plugins/nexus-headroom-intercept.ts`. The adapter file name is server-supplied, so detection matches on the plugin name rather than a fixed path.
- `run.default_tool` is now optional (`Option<String>`), so "not configured" is distinguishable from an explicit `"opencode"`. Resolution order for `nexus run`: `--tool` > explicit `run.default_tool` > `agent_owner` (`claude-cli` -> `claude`) > `opencode`. Existing config files with an explicit `default_tool` are unaffected; an unset value is no longer written back to `~/.config/nexus/config.toml`.
- `both` and unknown/absent flavors continue to resolve to `opencode`. Workspaces linked before `agent_owner` was cached behave exactly as before until the next `nexus link` / `nexus init` / `nexus pull`.

### Notes
- Out of scope: no job/queue/daemon semantics, no headless plumbing or result write-back (those belong to separate delegation work), and no changes to `claude_render.rs` or `.mcp.json` generation.

## [0.19.0] - 2026-09-21

### Added
- **Distribution for Claude Code plugin hook adapters**. Previously `nexus pull`/`nexus init` had no way to get the actual `session-guard`/`headroom-intercept`/`compaction-plus`/`routing-guard`/`cost-control` adapter scripts onto a Claude Code project's disk, or to wire them into `.claude/settings.json`'s `hooks` block -- verified live end-to-end only via a manual, machine-specific workaround. Mirrors the existing OpenCode plugin distribution pattern (`.opencode/plugins/*.ts`, embedded server-side and written out by the CLI):
  - New additive `af_export` field `claude_hook_adapters: Option<Vec<ClaudeHookAdapter>>` (`nexus_core::api`): each entry carries a `plugin_name`, `target_path` (e.g. `.claude/hooks/nexus-session-guard.mjs`), the bundled single-file `body`, and a list of `hook_events` (`event`, optional `matcher`, optional `timeout`). nexus-cli is a thin consumer -- nexus-app/nexus-oc-plugins own the bundled script content and versioning.
  - `nexus init`/`nexus pull` now write each adapter's `body` to its `target_path` under `.claude/hooks/` (platform-managed generated code, always re-synced on every pull, like `.opencode/plugins/*.ts`).
  - `.claude/settings.json`'s `hooks` block is merged idempotently, keyed by plugin: a new `{matcher, hooks: [...]}` entry is appended per `(event, adapter)` pair only if no existing entry's command already references that adapter's `target_path`; existing entries (including operator-hand-written ones) are never touched or removed. Unlike the `env` block (routing-guard follow-up, create-once-only), this merge runs on every `nexus pull`/`nexus init`, including against an already-existing `settings.json` -- confirmed multiple plugins can validly share the same event key as independent array entries (e.g. `headroom-intercept` and `cost-control` both on `Stop`).
  - Hook event names are converted from Claude Code's PascalCase to the adapters' own kebab-case `argv[2]` subcommand contract (`PostToolUse` -> `post-tool-use`), confirmed directly against the adapter source; the hook payload itself is always read from stdin by the script, never passed as an argument.
  - No new `nexus preflight` check added: the existing generic Node.js check already covers this (Node is already a hard requirement for the npm-sourced MCP server).
  - 9 new unit tests: kebab-case conversion, script writing/re-sync, hooks-block merge (basic, idempotency, multi-plugin-same-event, operator-customization preservation, no-op with zero adapters), and a full-render integration test. Full workspace suite: 302/302 green, no clippy warnings, cargo fmt clean.

## [0.18.1] - 2026-09-21

### Added
- **`nexus_cost_summary` (local MCP server) now implements real Helicone-backed cost/spend queries**. Per the exact spec supplied (`core/cost-control/helicone.ts`): queries `POST https://api.helicone.ai/v1/request/query` filtered by `Helicone-Session-Id`, aggregates `prompt_tokens`/`completion_tokens`/`prompt_cache_read_tokens`/`prompt_cache_write_tokens`/`helicone_cost` per model, and renders a markdown table plus grand totals. Reads `HELICONE_API_KEY` and `HELICONE_SESSION_ID`/`NEXUS_SESSION_ID` from the process environment; degrades gracefully with an honest, non-error message (not a crash, not fabricated numbers) when either is absent, matching the existing plugin's documented graceful-degradation behavior for an optional prerequisite. 6 new unit tests (credential-injected, no env-var mutation to keep parallel test execution safe): both graceful-degradation paths and markdown aggregation across multiple models. Full workspace suite: 293/293 green, no clippy warnings, cargo fmt clean.

## [0.18.0] - 2026-09-20

### Added
- **`nexus mcp-local`: a local stdio MCP server exposing tools with no Claude Code custom-tool equivalent**. Claude Code has no custom-tool-registration hook, so MCP is the only path to a new agent-callable tool; nexus-mcp (the hosted server) correctly declined to own these since they need machine-local filesystem/session state a hosted server cannot have. `nexus mcp-local` is a hidden CLI subcommand speaking MCP's newline-delimited JSON-RPC 2.0 stdio transport, spawned automatically by Claude Code via a new `nexus-local-tools` entry generated in `.mcp.json` for Claude Code projects (alongside the existing `nexus`/`nexus-headroom` entries). Exposes:
  - `nexus_headroom_intercept_retrieve` - reads the original uncompressed content behind a Headroom-compressed tool result, by content hash, from the project-local `.nexus/headroom-cache/<project_id>/<hash>.json` cache (nexus-oc-plugins' `OriginalStore` format). Supports an optional `query` argument to filter to matching lines, mirroring the equivalent OpenCode plugin tool. Hash input is validated (hex-only, bounded length) against path traversal.
  - `nexus_cost_summary` - registered for tool discovery, but intentionally returns an honest "not yet available" message rather than fabricated numbers: the underlying cost/spend computation (Helicone-backed telemetry) lives in nexus-oc-plugins' `core/cost-control` (TypeScript) and nexus-cli has no local data source to read it from yet. Flagged back to the backend as a follow-up (needs either a concrete local data file or an API endpoint).
  - New `nexusctl::cmd::mcp_local` module, wired into both `.mcp.json` writers (`nexus init` and `nexus pull`, added if missing, never overwritten if the operator has customized the file). Logging and the CLI's own update-check are both suppressed/redirected to stderr for this subcommand so nothing but the JSON-RPC protocol itself ever reaches stdout.
  - 11 new unit tests (protocol shape, hash validation incl. path-traversal rejection, cache-read and query-filter behavior, honest-unavailable cost summary). Full workspace suite: 290/290 green, no clippy warnings, cargo fmt clean.

## [0.17.2] - 2026-09-20

### Added
- **`nexus init`/`nexus pull` now generate routing-guard adapter inputs for Claude Code projects**. OpenCode's `routing-guard` plugin detects provider/model routing divergence live via the OpenCode SDK (`client.config.providers()`, `client.app.agents()`); Claude Code has no equivalent SDK surface, so its adapter instead reads two JSON files from disk. For `terminal_runtime=claude_code` / `claude-cli`-flavored projects where the backend supplies `runtime_spec` (additive af_export field):
  - `<agentic_root>/generated/routing-catalog.json` - sourced from `runtime_spec.model_routes`.
  - `<agentic_root>/generated/agent-routing.json` - sourced from `runtime_spec.actors` and `runtime_spec.primary_agents`.
  - `.claude/settings.json` (on first creation only) now includes an `env` block with `NEXUS_ROUTING_GUARD_CATALOG_PATH` / `NEXUS_ROUTING_GUARD_AGENTS_PATH` pointing at the two files above, so the plugin adapter finds them without extra user configuration.
  - Fully additive and backward compatible: absent when the backend does not yet supply `runtime_spec` (older API versions), and does not change any existing `opencode.json` / `.mcp.json` / `.claude/skills/` / `.claude/agents/` behavior.
  - New `nexus_core::api::AgentFileExportResponse::runtime_spec: Option<serde_json::Value>` field (additive, untyped since the schema is server-owned).
  - 8 new unit tests covering catalog/routing-table generation, settings.json env injection (present and omitted), and the no-runtime_spec fallback. Full workspace suite: 279/279 green, no clippy warnings, cargo fmt clean.

## [0.17.1] - 2026-09-20

### Fixed
- **`.claude/agents/` was not rendered at all for `agent_mode=actor_based` + `claude-cli`-flavored projects** (found during live staging verification of v0.17.0). Root cause: the Claude Code renderer's actor writer only read the dedicated `actors` field on the af_export response (`ExportedActorFile`), but some backend project configurations deliver actor profiles exclusively through the generic `agent_files` list instead, with `target_path` already pointing at `<agentic_root>/actors/<slug>.md` (the same mechanism used for `AGENTS.md`/`directives.md`). That field can be empty even when actors are assigned and `<agentic_root>/actors/*.md` renders correctly via `agent_files`, since the two are actually different af_export fields. `write_claude_agents()` now merges both sources: the dedicated `actors` field and any `agent_files` entry whose `target_path` lives directly under an `.../actors/` directory (`.md` files only, so `AGENTS.md`/`CLAUDE.md` are never mistaken for actor profiles), deduplicated by slug. Verified against the reported repro (6 actors, `agent_mode=actor_based`, `agent_owner=claude-cli`): `.mcp.json`, `.claude/skills/`, and the OpenCode-side `.nexus/actors/*.md` were already confirmed correct in v0.17.0 and are unaffected by this fix. 4 new unit tests (regression test reproduces the exact reported shape: `agent_files`-only delivery, `actors` field empty). Full workspace suite: 271/271 green, no clippy warnings.

## [0.17.0] - 2026-09-20

### Added
- **Native Claude Code terminal renderer**. `nexus init` and `nexus pull` now additionally generate a first-class Claude Code project projection alongside the existing OpenCode output, so a project works natively with `claude` in the terminal, not just via `nexus run`:
  - Root `CLAUDE.md` (thin wrapper, created only if absent, never overwritten): bootstraps Claude Code into `<agentic_root>/AGENTS.md`, `<agentic_root>/directives.md`, and `.mcp.json`.
  - `.claude/settings.json` (created only if absent): Claude runtime behavior only, contains no secrets and no OpenCode-specific statements.
  - `.claude/skills/<canonical-id>/SKILL.md`: one native Claude Code project skill per canonical Nexus skill, with resource files carried over. Skill directory names become Claude Code's `/<canonical-id>` slash-commands.
  - `.claude/agents/<slug>.md`: one native Claude Code sub-agent file per assigned project actor, reusing the same profile body already delivered for `<agentic_root>/actors/<slug>.md` (one canonical actor definition, two projections).
  - `.claude/hooks/` is intentionally **not** generated in this pass: hook *behavior* (Headroom, Compaction Plus, Session Guard, Routing Guard, Cost Control adapters) is separate follow-up work, and Claude Code does not require the directory to exist for a hookless project.
  - New skill-naming migration: legacy `nx-*` canonical skill IDs are rendered under the `nexus-*` Claude Code command namespace (e.g. `nx-sec-scan` -> `.claude/skills/nexus-sec-scan/`) for a canonical command identity. `nexus-*` IDs pass through unchanged.
  - Additive and opt-in by flavor: entirely skipped when a project's tool flavor is `opencode`-only; the existing OpenCode projection (`opencode.json`, `.opencode/commands/`) is completely unaffected in every flavor. `.mcp.json` at the project root (already fixed in v0.16.9) is the shared MCP config consumed by this renderer.
  - New module `nexusctl::cmd::claude_render` with 12 new unit tests, including a skill-set parity check (no ID collisions from the `nx-*` -> `nexus-*` migration) as required by the acceptance criteria. Full workspace suite: 267/267 green, no clippy warnings.

## [0.16.9] - 2026-09-20

### Fixed
- **Claude Code project-scoped MCP config now renders to `.mcp.json` at the project root, not `<agentic_root>/mcp.json` (e.g. `.claude/mcp.json` or `.nexus/mcp.json`)** (blocker for the Claude Code renderer). Per Claude Code's documented MCP installation scopes (code.claude.com/docs/en/mcp), a project-scoped, team-shared, git-committed MCP config must live at `.mcp.json` in the project root; the CLI previously wrote it under the configurable `agentic_root` instead, and a test in `init.rs` actively asserted that a root-level `.mcp.json` must NOT exist, treating the correct format as a "legacy" one. `nexus init`, `nexus pull`, and `nexus run`'s credential auto-sync now consistently read/write `.mcp.json` at the workspace root for the Claude Code projection; `nexus preflight`'s MCP config detection was updated to match. The OpenCode projection (`opencode.json`) and the `agentic_root`-relative convention for all other artifacts (skills, commands, directives, `CLAUDE.md`) are unaffected. `nexus deinit` already removed root `.mcp.json` correctly and required no change. Full workspace test suite (255/255) green, no clippy warnings.

### Added
- **Project-scoped commands now show which API backend they are targeting and the project's human-readable name, not just its opaque UUID.** `nexus pull`, `nexus push`, `nexus sync status`, `nexus project status`, and `nexus init` now print a consistent `API: <url>` / `Project: <Name> (<uuid>)` banner up front. The name is resolved from the locally linked `.nexus/config.toml` when available (no extra network call), falling back to a live `GET /api/mcp/projects/{id}` lookup otherwise; the UUID always remains visible in parentheses for exact identification, and the raw UUID alone is still shown if the name cannot be resolved (e.g. offline). Addresses feedback that `nexus pull` (and siblings) only ever showed a bare project UUID with no indication of which API URL was in effect, making it hard to spot a workspace silently pointed at the wrong environment. New shared helper module `nexusctl::cmd::display` with 2 new unit tests; full workspace suite: 255/255 green.

## [0.16.7] - 2026-09-20

### Fixed
- **`nexus login`/`nexus logout` no longer leak PAT scope across projects** (a PAT scope leaked globally and overrode other projects' prod tokens). Previously `Credentials` had a single flat global store at `~/.config/nexus/credentials.toml`, so logging in to any project silently overwrote the token used by every other authenticated project on the machine. `nexus login`/`nexus logout` now default to a project-local `.nexus/credentials.toml` in the current workspace (already git-excluded via `nexus shadow`), scoped to that project only, mirroring the local/global provenance model already used by `nexus config set --local/--global`. Pass `--global` to opt in to the shared, machine-wide credential store explicitly. Token resolution order is now: `NEXUS_PRIVATE_TOKEN` env var, then project-local `.nexus/credentials.toml`, then global `~/.config/nexus/credentials.toml`. `nexus status` now reports which layer (`env`/`local`/`global`) supplied the active token. Added regression tests asserting that logging in/out of one project's local scope never mutates another project's local credentials.

## [0.16.6] - 2026-09-19

### Added
- **`nexus run` now auto-syncs project-scoped Nexus MCP credentials with the current global login** (a single place to maintain the token). `opencode.json` and `.claude/mcp.json` deliberately bake a literal `NEXUS_API_URL`/`NEXUS_PRIVATE_TOKEN` (not an `{env:}` reference) so the MCP config keeps working even when the tool is launched without `nexus run` — that's an intentional, tested design, not a bug. The actual gap was that this baked copy silently drifted from the global login token whenever `nexus login` rotated it, with nothing short of a manual `nexus init`/`nexus pull` to fix it. `nexus run` already resolves the current, live-verified token on every invocation, so it now also rewrites the baked copy in place whenever it differs — only the two credential fields, no other formatting/keys touched, silent no-op when already in sync. In practice this means the user only ever manages one thing (`nexus login`), and every subsequent `nexus run` self-heals both `opencode.json` and `.claude/mcp.json`. Verified end-to-end against a deliberately-staled `opencode.json`: printed `refreshed Nexus credentials in: opencode.json`, rewrote the token, and the (also-new, see 0.16.5) live Headroom preflight check then passed. 4 new unit tests + full workspace suite (250/250) green.

## [0.16.5] - 2026-09-19

### Fixed
- **`nexus run`'s "Headroom" pre-launch check was env-var-presence-only and could report PASS while the `nexus-headroom-intercept` OpenCode plugin was silently running in `observe` mode** (root cause: a stale/rotated global CLI token caused the plugin's own preflight call to fail, silently downgrading `transform` -> `observe` for weeks while this check kept showing `PASS  Headroom  HEADROOM_MODE=transform`). The check now live-verifies via the same `GET /api/mcp/projects/{id}/preflight` endpoint the plugin itself calls (new `NexusClient::mcp_preflight()` / `McpPreflightResponse`), using the already-resolved auth token and linked project id. It now distinguishes: no project linked, not authenticated, live preflight unreachable/unauthorized (`FAIL`, with a pointer to `nexus status` / `nexus login`), and headroom disabled server-side for the project (`FAIL`) from an actually-verified `transform` mode (`PASS ... (preflight verified)`).

## [0.16.4] - 2026-09-11

### Fixed
- **`nexus run` post-session summary could appear to hang, unblocked only by a keypress** - two independent, compounding issues in the post-session stats collection:
  - `git_head_sha`/`git_tags` (used to detect commit/tag activity during the session) are synchronous calls (`std::process::Command::output()` blocks the current OS thread until the subprocess exits). They were called directly inside the `async` block raced against `tokio::signal::ctrl_c()` via `tokio::select!`. Since a synchronous call runs to completion before the block's first real `.await` point, it silently defeated the "Press Ctrl+C to skip" promise shown to the operator for as long as the git call took -- Ctrl+C could not be observed until the blocking call returned, no matter how long that was. Both calls are now dispatched via `tokio::task::spawn_blocking`, so the race is genuine and Ctrl+C actually works regardless of how long the underlying git call takes.
  - All `git` subprocess invocations used for post-session stats (`git_head_sha`, `git_tags`, `git_count_commits`, `git_diff_stat`) and `nexus shadow`'s file-tracked-in-history check now pass `--no-pager`, so a `core.pager`/`GIT_PAGER` override that forces pagination can never make one of these calls wait on a keypress read from the controlling terminal.

### Changed
- Test suite: git-invoking test helpers (in `run.rs` and `shadow.rs`) now explicitly set `commit.gpgsign=false` on their temp repos. This removes a latent, pre-existing source of intermittent test flakiness on machines with `commit.gpgsign=true` set globally (common on dev machines), where concurrent test-suite `git commit` calls could contend for `gpg-agent` under parallel execution. No behavior change outside the test suite.

## [0.16.3] - 2026-09-10

### Fixed
- **Raw Rust stack backtrace printed alongside auth/API errors** - commands like `nexus pull` printed a `Stack backtrace:` block (with unhelpful, stripped-symbol frames such as `__mh_execute_header`) after errors like an invalid or missing API token, whenever `RUST_BACKTRACE` was set in the shell (common in dev shells / devbox). Root cause: `main()` returned the error up through Rust's default `Termination` handling, which Debug-formats `anyhow::Error` and includes any captured backtrace. `main()` now handles the dispatch error explicitly and prints only the clean, human-readable message (plus any cause chain) via `Display`, then exits with status 1 -- matching the clean error style `nexus status` already used. No behavior change for successful commands.

## [0.16.2] - 2026-09-08

### Added
- **Pull-time gate on `af_export` model-routing warnings** - `af_export` can now return an optional `export_warnings` array (e.g. an agent's model uses a provider Nexus can't verify, or a route-alias migration hasn't been applied on this backend). `nexus pull` renders these warnings verbatim, grouped by code with their hints, before writing `opencode.json` (and `<agentic_root>/mcp.json`), so a broken model/provider configuration is caught at pull time instead of surfacing mid-session as an opaque OpenCode error. Warnings are rendered as-is from the backend; the CLI does not re-derive the analysis client-side, since only the backend knows execution_mode, agent_mode, gateway availability, and the provider blocks it actually emitted.
  - Interactive sessions get a single-keypress `Continue anyway? [y/N]` prompt (default `N` -- declining skips the `opencode.json` / `mcp.json` write only; the rest of the pull, e.g. skills and directives, still completes).
  - `--yes` (or `--force`) bypasses the prompt and proceeds.
  - Non-interactive sessions (no TTY on stdin, e.g. CI) never block: warnings are printed and the pull proceeds automatically.
  - Unknown/future warning codes render generically rather than erroring, so this stays forward-compatible with new codes the backend may add.

## [0.16.1] - 2026-09-08

### Fixed
- **`opencode.json` MCP env missing `NEXUS_PROJECT_ID` -- agent could silently bind to the wrong project** - the generated `mcp.nexus.environment` block only ever contained `NEXUS_API_URL` and `NEXUS_PRIVATE_TOKEN`; with no project_id signal in the environment, an agent that lost track of which project it was working in had no reliable way to recover it short of guessing via a project-listing tool and name/slug matching. `nexus pull` and `nexus init` now also write `NEXUS_PROJECT_ID` (sourced from the `af_export` response / the resolved project id, which the CLI already has in hand) into that same environment block, so the correct project binding reaches the MCP server process deterministically.

### Added
- **Merge `opencode_instructions` into `opencode.json`'s `instructions[]` array** - `POST /api/mcp/agent-files` (`af_export`) can now return an `opencode_instructions` field (e.g. `["<agentic_root>/AGENTS.md"]`). `nexus pull` merges these paths into the top-level `instructions` array the same way `opencode_agents` is already merged into `agent`, so OpenCode loads the project's agent policy deterministically at session start instead of relying on its own upward `AGENTS.md` auto-discovery, which has no awareness of the `agentic_root` convention (default `.nexus/`) and was observed to non-deterministically miss the file across otherwise-identical runs. The merge is additive: pre-existing user entries in `instructions[]` are preserved, and re-running `pull` does not duplicate entries already present.

## [0.16.0] - 2026-09-06

### Added
- **`nexus config` git-style `--local` / `--global` precedence** - `nexus config` now supports two layers, mirroring git's own config model:
  - **Global** - `~/.config/nexus/config.toml` (machine-wide default, unchanged behavior).
  - **Local** - the project-local `.nexus/config.toml` gains a `[config]` section supporting `api_url`, `default_output`, and `no_color`, scoped to the current project only.
  - `nexus config set K=V --local` writes to the project-local file; `nexus config set K=V --global` (or no flag, unchanged default) writes to the global file.
  - Read-side precedence for every command: `--api-url`/`--output` CLI flag > `NEXUS_API_URL` env var > project-local config > global config > compiled-in default. Any command run inside a directory with a `.nexus/config.toml` automatically prefers the local value, falling back to global then default for keys the local file doesn't set.
  - `nexus config show` now prints per-key provenance (`local` / `global` / `default`) alongside both the global and (if present) local config file paths, so it's obvious at a glance which layer is in effect.
  - `nexus config path` gained `--local` / `--global` flags for symmetry; the unflagged default is unchanged (prints the global path).
  - This closes a real gap where juggling multiple projects across environments (e.g. a staging-only alpha-test project alongside production-bound projects) required either a one-off `--api-url` flag on every command, or a global `nexus config set api_url=...` that silently repointed every other project on the machine.

### Fixed
- **`nexus status` reported "Project OK" without any server-side validation** - the Project check previously just echoed the `.nexus/config.toml` binding back, so a workspace pointed at the wrong backend (e.g. `api_url` resolved to production while the linked project only exists on staging) got a clean bill of health with no way to detect the mismatch short of a later `pull`/`push` failure. `nexus status` now makes a real API call (`GET /api/mcp/projects/:id`) to confirm the project exists and is reachable at the effective `api_url`:
  - `OK <name> (<slug>)` only when the server confirms the project.
  - `ERR Not found at <api_url>` when the project does not exist there, with a hint to check `NEXUS_API_URL` / `--api-url` / `nexus config show` or re-link, distinct from an auth failure (different fix: rotate token vs. fix api_url/re-link).
  - `ERR Access denied at <api_url>` on a permissions failure, distinct from "not found".
  - `-- ... unverified` when authentication already failed or no token is configured, since the project binding cannot be confirmed without a valid session (avoids a redundant network call and misleading claims).
  - The `API URL:` line now also reports which layer supplied it (`flag`, `env`, `local`, `global`, `default`), composing directly with the `--local`/`--global` config precedence above so a mismatch is diagnosable from `nexus status` alone.

## [0.15.1] - 2026-09-03

### Fixed
- **`nexus push` misleading "run nexus pull first" error** - push now verifies the target project exists on the resolved backend before checking for a local baseline. A project that is absent from the targeted API URL (for example, targeting staging when the project lives on prod) now produces a precise "project not found on <api_url>, check NEXUS_API_URL / wrong backend" error instead of the misleading pull-first message. Auth and access failures are reported distinctly.
- **Precise workspace-scope diagnostics** - when the sync manifest is missing, empty, or tracks only the agent-files scope (workspace never pulled), the error now names the exact cause and points to `nexus pull --scope workspace` or `nexus push --adopt-local`, instead of the generic pull-first message.

### Added
- **`nexus push --adopt-local`** - publishes the current local workspace (devbox.json, scripts/devbox/**) as a new fork without a prior pull, bypassing the sync-manifest origin guard. This bootstraps a first fork from an untracked-but-existing local workspace without risking a clobber from pulling an older server-side fork. Honors `--dry-run` and `--name`.
- **Backend visibility in `nexus push`** - push output now prints the effective backend API URL alongside the project id, making wrong-backend situations diagnosable in one step (including under `--dry-run`).

## [0.15.0] - 2026-09-03

### Added
- **`nexus project link` — project inference tokens (`nxs_proj_*`)** - new command group that provisions project-scoped inference credentials for the Nexus Model Gateway, bootstrapped from the user PAT. Subcommands:
  - `nexus project link` issues a token for the linked project (or `--project-id`), defaulting the logical `--runtime-id` to the hostname. Supports `--expires` (relative `30d`/`12h`/`2w` or ISO 8601) and `--restrict-profiles` (tighten-only profile ceiling). Shortcuts: `--rotate`, `--status`.
  - `nexus project rotate` performs a zero-downtime rotation (previous token stays valid); `--finalize` revokes the superseded token after the overlap window.
  - `nexus project unlink` revokes the token(s) server-side and clears local state.
  - `nexus project status` lists issued tokens (runtime, prefix, created/last-used/expiry, status) and never prints secrets.
- **Project token storage** - tokens are stored in `~/.config/nexus/project-tokens.toml` (mode `0600`, never committed) and exposed to tools as `NEXUS_PROJECT_TOKEN` via the gitignored `.env.nexus.local`. The `NEXUS_PROJECT_TOKEN` environment variable overrides the store (CI-friendly). Existing linked workspaces need no relink: `nexus project link` reuses the project from `.nexus/config.toml`.
- **API client** - `issue_inference_token`, `rotate_inference_token`, `revoke_inference_token`, and `list_inference_tokens` methods against `/api/projects/:id/inference-tokens`, plus a generic authenticated `DELETE` helper.

## [0.14.5] - 2026-08-24

### Fixed
- **Workspace files now tracked in sync-manifest after pull** - `nexus pull` writes workspace files (devbox.json, scripts/devbox/*) but did not add them to `.nexus/sync-manifest.json`. This caused the `nexus push` origin guard to always block workspace pushes ("not tracked by Nexus"). Both v2 (ws_export) and v1 (wf_export) code paths now track pulled workspace files in the manifest with their content hashes.

## [0.14.4] - 2026-08-23

### Fixed
- **`nexus status` ignored `NEXUS_PRIVATE_TOKEN` env var** - the status command used `Credentials::load()` directly instead of `resolve_token()`, bypassing the env var override. Now uses the same resolution order as all other commands (env var > credentials.toml). Token source is shown as `(env)` when resolved from environment.
- **`nexus preflight` ignored `NEXUS_PRIVATE_TOKEN` env var** - same fix applied to the credentials check in preflight. Shows `(env)` indicator when token comes from environment.

## [0.14.3] - 2026-08-23

### Fixed
- **CI: `make_latest` on GitHub Release** - release workflow now explicitly marks non-prerelease builds as `latest`, fixing `nexus upgrade` and `install.sh` resolving stale versions when multiple releases are published in quick succession.

## [0.14.2] - 2026-08-23

### Added
- **Origin guard for `nexus push`** - push now requires a sync manifest (`.nexus/sync-manifest.json`) to exist, proving that `nexus pull` was run at least once. Only files tracked in the manifest are included in the push; untracked local files are skipped with a warning. Prevents pushing arbitrary local files to Nexus workspace forks.

## [0.14.1] - 2026-08-23

### Added
- **`NEXUS_API_URL` env var override** — API URL is now resolved as: `--api-url` flag > `NEXUS_API_URL` env var > config.toml > default. Enables temporary staging testing without permanent config changes.
- **`nexus pull` local modification warning** — before overwriting agent files or workspace files, pull now checks if the local file was modified since the last pull (via sync-manifest hash comparison). Modified files are skipped with a warning; use `--force` to overwrite or `nexus stash` to save changes first.
- **`nexus_core::hash` module** — shared `sha256_hex()` utility extracted from duplicate implementations across push, stash, and sync commands.
- **Integration tests** for `WorkspacePushResponse` and `FileStatusResponse` deserialization (roundtrip + edge cases).

### Fixed
- **`chrono_lite_timestamp()`** — correct date calculation with proper leap year handling and per-month day lengths (was using approximate `days / 365` and `remaining_days / 30`).
- **Hash key format** — script file hashes now use workspace-relative paths (`scripts/devbox/init.sh`) instead of the `script:` prefix, matching the `af_status` server endpoint format.
- **Silent file read failures** — push and stash commands now log `tracing::warn!()` when file reads fail instead of silently skipping.
- **`nexus stash` default subcommand** — running `nexus stash` without a subcommand now defaults to `nexus stash save`.
- Removed unused `_workspace_only` parameter from `push::run()`.
- Removed direct `sha2` dependency from `nexusctl` (uses `nexus-core` re-export).

## [0.14.0] - 2026-08-23

### Added
- **`nexus push`** — push local workspace changes (devbox.json, scripts/devbox/) to the linked Nexus project as a new workspace fork. Archives the current active fork automatically. Supports `--name` for custom fork naming, `--dry-run` for preview, `--workspace` flag (default scope for this release).
- **`nexus stash save`** — save modified workspace files to a local stash (`.nexus/stash/<timestamp>/`). Detects modifications by comparing SHA-256 hashes against the sync manifest from the last pull.
- **`nexus stash pop`** — restore the most recent stash and remove it from the stash directory.
- **`nexus stash list`** — list all available stashes with timestamps and file counts.
- **API: `workspace_push`** — new client method calling `ws_push` action on the MCP agent-files endpoint. Creates a new fork with pushed devbox.json and script_files.
- **API: `file_status`** — new client method calling `af_status` action. Compares local file hashes against server-side content hashes, returns categorized diff (modified, new_local, deleted_local, unchanged).
- **API types** — `WorkspacePushResponse`, `FileStatusResponse`, `StatusModifiedFile`, `StatusNewFile`, `StatusDeletedFile`, `StatusUnchangedFile` response structs for the new endpoints.

### Changed
- Version bumped to 0.14.0 — bidirectional workspace sync milestone.

## [0.13.5] - 2026-07-29

### Security

- **SEC-001: Path traversal protection in `sync.rs`** — added `ParentDir`
  component validation to `sync::status()` and `sync::reset()` functions.
  Server-supplied `target_path` values from the sync manifest are now rejected
  if they contain `..` traversal components, matching the existing guard in
  `write_agent_file`. (CWE-22, OWASP A03)

- **SEC-002: Token-bearing config files auto-excluded from git** — `nexus pull`
  and `nexus init` now automatically add `opencode.json`, `opencode.jsonc`, and
  `<agentic_root>/mcp.json` to `.git/info/exclude` after writing PAT tokens
  into these files. This prevents accidental credential commits without
  requiring manual `nexus shadow on`. (CWE-312, OWASP A02)

- **SEC-003: Install script integrity verification in `nexus upgrade`** — the
  upgrade command now downloads the install script to a temp file and verifies
  its SHA-256 checksum against a `.sha256` sidecar file before execution.
  If the checksum file is unavailable, a warning is shown but execution
  proceeds (graceful degradation). (CWE-494, OWASP A08)

- **SEC-004: Prerequisite check command sanitization** — server-supplied
  `check_command` strings from the agent-file export are now validated against
  an allowlist of safe characters before shell execution. Commands containing
  shell metacharacters are skipped. (CWE-78, OWASP A03)

- **SEC-005: Reduced token exposure in preflight output** — the credential
  check now shows only the first 8 and last 4 characters of the PAT token
  (e.g., `nxs_pat_...4567`) instead of the first 16 characters.
  (CWE-200, OWASP A02)

## [0.13.2] - 2026-07-14

### Fixed

- **Spurious update notification after `nexus upgrade`** — the update-available
  banner was displayed after a successful upgrade because the check ran against
  the old binary's cached version data. The notification is now suppressed when
  the active command is `nexus upgrade`.

## [0.13.1] - 2026-07-13

### Fixed

- **`nexus shadow on` no longer silently corrupts the git index** — previously,
  `git rm --cached` was called unconditionally for every matched file, including
  files that had commit history on the current branch. This staged deletions
  that would be committed on the next `git commit`, causing silent data loss.

  The fix introduces a per-file guard in `untrack_patterns`: before calling
  `git rm --cached`, each resolved path is checked via `git log --oneline -1 --
  <file>`. If the file has commit history, it is skipped with a warning:

  ```
  warning: skipping '<file>' — file has commit history on this branch
           (use 'git rm --cached <file>' manually if intended)
  ```

  Files that are staged-only (in the index but never committed) continue to be
  removed from the index as before.

  The same guard applies to `nexus shadow workspace on`.

### Added

- **Configurable launch countdown** — `nexus run` now displays a per-second
  countdown after the pre-launch checks complete before starting the tool.
  The default is 5 seconds; the user can abort at any time with `Ctrl+C`.
  Replaces the previous "Press Enter to launch" prompt for the all-pass and
  warnings-only cases.

  Configurable via `~/.config/nexus/config.toml`:

  ```toml
  [run]
  launch_countdown_secs = 5   # default; set to 0 to launch immediately
  ```

  Or via CLI:

  ```bash
  nexus config set run.launch_countdown_secs=3
  nexus config set run.launch_countdown_secs=0   # skip countdown
  ```

## [0.12.1] - 2026-07-10

### Fixed

- **headroom JSONL timestamp parsing** — `read_headroom_stats()` failed to parse
  ISO 8601 timestamps (`"2026-07-09T15:18:06.407Z"`) and fell back to
  `run_start_epoch`, causing all headroom entries to be treated as "too old".
  Introduced `iso8601_to_unix_secs()` — a dependency-free parser for the UTC
  subset used by headroom-intercept.

- **Token usage "unavailable" regression** — Session entries lookup used a
  chained `and_then(|_| ...)` that always returned `None` after the first failed
  path. Now uses defensive multi-path traversal: `.entries`, `.document.entries`,
  `.session.entries`. Error message improved:
  `unavailable (nexus-cost-control plugin not active for this project)`.

### Added

- **Pre-launch spinner** — `nexus run` now shows an animated `indicatif` spinner
  (`⠋ Running Nexus pre-launch checks...`) while collecting check results, then
  clears it before printing the result table. Improves perceived responsiveness
  on slow filesystems or API calls.

- **Activity Stats: ingested documents** — `research_added` session entry type
  is now counted and displayed as `Docs: N ingested` in the post-session
  Nexus Activity block.

## [0.12.0] - 2026-07-09

### Added

- **Pre-launch confirmation prompt** — after all pre-launch checks pass (or only
  produce warnings), `nexus run` now pauses with `Press Enter to launch <tool>,
  or Ctrl+C to abort...` before starting the tool. Gives the user a chance to
  review the check results.

- **`--force` / `-f` flag** — skip the confirmation prompt and launch immediately
  after checks (non-interactive/CI mode). Also skips pre-launch checks entirely
  (equivalent to `--skip-checks --force`).

- **Post-session token usage** — after the tool exits, `nexus run` queries the
  Nexus backend session API (`session_list` + `kb_get`) and displays the latest
  token cost snapshot: input/output/cache tokens, total, and estimated cost in USD.
  Shows `unavailable (no session data)` if no cost entry exists.

- **Post-session Nexus activity stats** — session entries are counted by type:
  ADRs created/accepted, tasks created/completed, dispatches sent/replied, notes.
  Displayed in the summary when any activity occurred during the session.

- **`NexusClient::list_sessions()`** — new API method for `POST /api/mcp/sessions`
  with `session_list` action.

- **`NexusClient::get_session()`** — new API method for `POST /api/mcp/kb` with
  `kb_get` action (entity_type=session).

### Changed

- **Pre-launch checks: warn/pass paths now prompt** — previously only failures
  prompted for confirmation. Now all outcomes (pass, warn) prompt unless `--force`
  is set.

## [0.11.1] - 2026-07-09

### Added

- **Post-session headroom stats** — `nexus run` now reads `.nexus/headroom-intercept.jsonl`
  after the tool exits and displays compression statistics: mode, compressions,
  local transforms, tokens saved, observations, skips, passthroughs, and cache
  integrity failures. Entries are filtered by session start time to show only
  stats from the current run.

- **Token usage hint** — post-session summary now shows `recorded in Nexus session
  (nexus pull to sync)` instead of a generic placeholder. Full cost readback from
  session entries will follow in v0.12.0 (approach A2).

## [0.11.0] - 2026-07-09

### Added

- **`nexus run` — pre-launch checks** — before launching the tool, `nexus run` now
  verifies workspace state, authentication, MCP config, plugin env vars, tool binary
  availability, and headroom mode. Checks are displayed in a formatted table. On
  failure, the user is prompted to continue or abort. Skip with `--skip-checks`.

- **`nexus run` — post-session summary** — after the tool exits, prints a summary
  including session duration, exit code, git activity (commits, file changes), and
  newly created release tags. Token usage and headroom stats sections are placeholders
  pending nexus-app integration.

- **`nexus run --exec` flag** — opt-in for the previous `exec()` behaviour (replaces
  the nexus process, no post-session summary). Default is now `spawn()+wait()` on all
  platforms, which enables the post-session summary and correct exit code propagation.

- **`nexus run --skip-checks` flag** — skip the pre-launch check suite for faster
  startup when the environment is known-good.

- **`nexus run --show-env` confirmation prompt** — `--show-env` now displays the
  resolved env block and waits for `Enter` before launching the tool (previously it
  launched immediately). `--dry-run` behaviour is unchanged (display only, no launch).

- **`nexus run` hint after `nexus init` and `nexus pull`** — both commands now print
  a contextual hint about `nexus run`:
  - With `devbox.json` present: optional tip (devbox shell already sets vars).
  - Without `devbox.json`: important notice that `nexus run` is required for plugin
    env var injection.

### Changed

- **`nexus run` default launch mode** — changed from `exec()` (Unix) to `spawn()+wait()`
  on all platforms. This enables the post-session summary and preserves the nexus
  process after the tool exits. Use `--exec` for the previous behaviour.

- **`preflight.rs` — check functions are now `pub(crate)`** — `CheckResult`, `print_check`,
  and `cmd_version` are reused by `nexus run` pre-launch checks.

## [0.10.2] - 2026-07-09

### Fixed

- **`McpServerConfig.command` — String vs. Array deserialization** — the backend
  delivers array commands (e.g. `["headroom", "mcp", "serve"]`) for plugin MCP
  servers. The previous `command: String` field caused a hard serde failure, making
  `nexus pull` silently fall back to the local template and skip `.nexus/env` entirely.
  `command` is now `Vec<String>` with a custom `StringOrVec` deserializer that
  accepts both forms. `opencode.json` writes the full array; `mcp.json` (Claude format)
  splits into `command` (first element) + `args` (remainder).

- **`McpServerConfig.environment` field missing** — inline env vars delivered by the
  platform (e.g. `HEADROOM_*` from `nexus-headroom` MCP config) were silently dropped.
  New `environment: HashMap<String, String>` field is now merged into the
  `opencode.json` and `mcp.json` environment blocks. Inline values take precedence
  over `env_keys` templates.

- **3 environment-dependent test failures** — `test_write_mcp_configs_npm_mode`,
  `test_write_mcp_configs_if_missing_creates_both`, and
  `test_write_mcp_configs_reads_key_from_env_file` failed when `NEXUS_SEC_OPENAI_API_KEY`
  was set in the shell (e.g. via devbox / `.env.nexus.local`). Each test now calls
  `std::env::remove_var` before the assertion to ensure deterministic results
  regardless of the shell environment.

### Tests

- **T1–T4** (`nexus-core/src/api/types.rs`): `McpServerConfig` string command,
  array command, `environment` map, and full `af_export` round-trip with
  `nexus-headroom` (array command + environment + `plugin_env`).

- **T5–T9** (`nexusctl/src/cmd/pull.rs`): `write_mcp_configs` plugin-server paths —
  array command in `opencode.json`, inline environment overlay, `env_keys` template
  rendering, inline-overrides-env_keys precedence, and `mcp.json` Claude format
  (`command[0]` → string, `command[1..]` + `args` → array).

## [0.10.1] - 2026-07-09

### Fixed

- **`nexus config set run.default_tool`** — `Config::set()` now recognises the
  `run.default_tool` key. Previously the key was silently absent from the setter,
  making it impossible to configure the default tool via `nexus config set`. The
  "valid keys" error hint is updated accordingly.

## [0.10.0] - 2026-07-09

### Added

- **`.nexus/env` — platform-managed plugin env vars** — `nexus pull` and `nexus init`
  now write `.nexus/env` from `af_export.plugin_env`. The file is the single source of
  truth for non-sensitive, platform-managed environment variables (e.g. `HEADROOM_*`).
  - Full overwrite on every pull/init (platform-owned file).
  - Automatically git-ignored via `.<agentic_root>/.gitignore` (entry `env` appended if missing).
  - Deleted gracefully when `plugin_env` is absent or empty in the API response.

- **`nexus run` — env-var injection before tool launch** — new command that launches a
  tool (default: `opencode`) with platform-managed plugin env vars injected into the
  process environment.
  - Env resolution order (low→high): `.nexus/env` → `.env.nexus.local` → shell (shell vars
    are never overwritten).
  - `--dry-run`: print resolved env block and exit without launching.
  - `--show-env`: print env block, then exec.
  - `--no-db`: offline mode — reads `.nexus/env` from disk only (no API call).
  - `--tool <name>`: override the default tool; configurable via `[run] default_tool` in
    `~/.config/nexus/config.toml`.
  - `-- <args...>`: extra args forwarded verbatim to the tool.
  - Unix: replaces the current process via `exec()` (same PID, signals work correctly).
  - Windows: spawns + waits; propagates exit code.

## [0.9.5] - 2026-06-30

### Security

- **SEC-001: quinn-proto upgraded to 0.11.15** — fixes RUSTSEC-2026-0185
  (remote memory exhaustion via unbounded out-of-order QUIC stream reassembly,
  CVSS 7.5 high). Transitive via `reqwest`.

- **SEC-002: anyhow upgraded to 1.0.103** — addresses RUSTSEC-2026-0190
  (unsoundness in `Error::downcast_mut()`). No direct call to `downcast_mut()`
  in nexus-cli source; upgrade is precautionary.

- **SEC-003: URL allowlist for plugin and avatar downloads** — `nexus pull` and
  `nexus init` now validate all remote download URLs (plugin registries, actor
  avatar assets) against a trusted-host allowlist before fetching:
  `nexus.gatewarden.eu`, `cdn.gatewarden.eu`, `raw.githubusercontent.com`,
  `github.com`, `objects.githubusercontent.com`. Non-HTTPS URLs and
  non-allowlisted hosts are rejected with a warning. Prevents SSRF if the
  API response is ever compromised. (CWE-918)

- **SEC-004: nexus upgrade — supply-chain risk documented** — module-level doc
  comment and runtime output now explicitly note that `nexus upgrade` runs
  `curl | bash` without checksum verification. Alternative GitHub Releases
  download URL shown on failure. (CWE-494)

`cargo audit` passes with 0 vulnerabilities and 0 warnings after these updates.

## [0.9.4] - 2026-06-29

### Fixed

- **`nexus init`: protected file refusal no longer exits with code 1** — when
  `nexus init` encounters an existing protected file (e.g. `.env.nexus.local`)
  during agent file delivery, it now prints a yellow warning and continues
  instead of calling `anyhow::bail!()`. The workspace is fully initialized;
  only the env file is intentionally skipped. Exit code is now 0 in all cases
  where the workspace itself was set up correctly.

  Path traversal attempts (`..` in `target_path`) remain a hard error — that
  indicates a malformed or malicious server response.

## [0.9.2] - 2026-06-28

### Added

- **Unit tests for `parse_frontmatter()`** — 8 tests covering: valid frontmatter
  extraction, missing frontmatter passthrough, empty values skipped, comments
  ignored, colons in values, unclosed frontmatter, route_alias parsing, leading
  whitespace handling.

- **Unit tests for `normalize()`** — 3 tests covering: creating frontmatter from
  plain markdown (infers slug from filename), preserving existing frontmatter
  fields during normalization, error on nonexistent file.

- **CLI parser tests for new actors subcommands** — 7 tests covering:
  `actors normalize`, `actors validate`, `actors validate --project-id`,
  `actors import`, `actors export` (default target), `actors export --target`,
  `pull --skip-actor-assets`.

Total test count: 149 → 167 (+18 new tests).

## [0.9.1] - 2026-06-28

### Added

- **`nexus actors normalize <path>`** — normalize actor markdown files to
  canonical YAML frontmatter format. Extracts or infers slug, name,
  role, description, and route_alias fields, then rewrites the file with
  consistent frontmatter structure.

- **`nexus actors validate <path>`** — validate actor profile(s) against the
  expected schema. Checks required frontmatter fields (slug, name, role), slug
  format, and route_alias references against the model route catalog.
  Reports errors and warnings.

- **`nexus actors import <path>`** — import validated actor profiles from local
  markdown files (or a directory of .md files) into the Actor Registry via
  `POST /api/mcp/actors` with `actor_import` action.

- **`nexus actors export --target opencode`** — export actor configuration for
  opencode.json format via `POST /api/mcp/actors` with `actor_export` action.
  Outputs the JSON agent block to stdout.

- **`opencode_agents` merge in `nexus pull`** — when the af_export response
  includes an `opencode_agents` field, it is merged into `opencode.json` as the
  `"agents"` top-level key alongside `"mcp"` and `"provider"`.

- **Model route deprecation warnings** — `nexus pull` now checks if any
  assigned actor references a deprecated model route and prints a
  warning with the deprecation message.

- **`nexus pull --skip-actor-assets`** — explicit flag to skip avatar asset
  downloads (complement to `--with-actor-assets`). `--skip-actor-assets` takes
  precedence when both are specified.

- **`ModelRoute` type** — `nexus-core` exports `ModelRoute` with alias,
  provider, model, deprecated flag, and deprecation message fields.

- **Actor import/export API methods** — `import_actors()` and
  `export_actors()` added to NexusClient.

## [0.9.0] - 2026-06-27

### Added

- **Actor profile delivery in `nexus pull`** — when the backend returns actor
  data in the `af_export` response, the CLI now writes:
  - `.nexus/actors/<slug>.md` for each assigned actor (Markdown profile)
  - `.nexus/generated/actors.json` with full actor metadata (JSON export)
  This aligns with the Nexus Actor System.

- **`nexus pull --with-actor-assets`** — new flag to download cached actor
  avatar SVGs from the platform into `.nexus/actors/assets/<slug>.svg`.
  Default: metadata only (no binary assets). Avatar URLs come from the
  `actors[].avatar.url` field in the af_export response.

- **`nexus actors` command group** — new top-level command with subcommands:
  - `nexus actors list` — list actors assigned to the linked project
  - `nexus actors show <slug>` — show full actor profile (role, model
    routing, permissions, profile body)
  - `nexus actors avatar generate <slug>` — trigger avatar regeneration
    via API
  - `nexus actors avatar reset <slug>` — reset avatar to DiceBear default

- **Actor API types** — `nexus-core` now exports `ActorSummary`,
  `ActorProfile`, `ActorAvatar`, `ActorListResponse`, `ActorGetResponse`,
  `ActorAvatarResponse`, and `ExportedActorFile` types.

- **NexusClient actor methods** — `list_actors()`, `get_actor()`,
  `generate_actor_avatar()`, `reset_actor_avatar()`, and
  `download_actor_avatar()` added to the HTTP client.

## [0.8.0] - 2026-06-27

### Added

- **`nexus init`: no-workspace advisory prompt** — when `nexus init` is run
  against a project that has no workspace (devbox fork) configured in the
  backend, the CLI now displays a clear advisory block explaining that this is
  an unusual configuration, and prompts `Understood — continue without
  workspace? [y/N]`. Answering `N` (the default) aborts with `Aborted.` and
  gives actionable recovery instructions:
  1. Add a workspace in the Nexus backend project settings, then
     re-run `nexus init`; **or**
  2. Run `nexus pull --force` after the workspace has been added.
  The prompt is TTY-gated (non-interactive / CI contexts print the advisory
  and continue without prompting). The `--force` / `-y` flag bypasses the
  prompt entirely, consistent with all other advisory prompts in the CLI.
 

### Fixed

- **macOS build: mold linker flag removed from `devbox.json` env** — `mold`
  is a Linux-only linker. Previously `devbox.json` set
  `RUSTFLAGS="-C link-arg=-fuse-ld=mold"` globally, which leaked into macOS
  shell environments on devbox activation and caused all Cargo builds (including
  agent-triggered builds from OpenCode) to fail with
  `clang: error: invalid linker name in argument '-fuse-ld=mold'`.
  `RUSTFLAGS` is removed from `devbox.json`; mold is now configured via
  per-target `[target.*]` entries in `.cargo/config.toml` (Linux targets only).
  macOS uses the system linker. `RUSTC_WRAPPER=sccache` is retained in
  `devbox.json` (sccache is cross-platform).

## [0.7.5] - 2026-06-25

### Fixed

- **`NEXUS_SEC_OPENAI_API_KEY` resolved directly from `.env.nexus.local`**:
  `nexus pull` and `nexus init` now read `NEXUS_SEC_OPENAI_API_KEY` directly
  from `.env.nexus.local` (or `.env.local` as fallback) in the workspace root,
  without requiring the variable to be exported into the shell environment first.
  Resolution order: shell env → `.env.nexus.local` → `.env.local` → `{env:}`
  template fallback. No more `set -a && source .env.nexus.local` required.

## [0.7.4] - 2026-06-25

### Fixed

- **`NEXUS_SEC_OPENAI_API_KEY` environment resolution**: `nexus pull` now
  correctly writes the literal key value into `opencode.json` when the variable
  is present in the environment at pull time. Verified that the `{env:}`
  fallback path is only used when the variable is genuinely absent. No logic
  change — release tracks the confirmed behaviour and aligns the installed
  binary version with the `opencode.json` generation fix shipped in v0.7.3.

## [0.7.3] - 2026-06-25

### Fixed

- **`NEXUS_SEC_OPENAI_API_KEY` resolved at write time**: `nexus pull` and
  `nexus init` now read `NEXUS_SEC_OPENAI_API_KEY` from the current shell
  environment (e.g. sourced from `.env.nexus.local`) and write the **literal
  value** into `opencode.json`. Previously the `{env:}` template was written,
  which OpenCode cannot expand when the variable is not set at startup time.
  Falls back to `{env:NEXUS_SEC_OPENAI_API_KEY}` when the variable is absent.

## [0.7.2] - 2026-06-25

### Added

- **Semantic search support**: `nexus pull` and `nexus init` now write
  `NEXUS_SEC_OPENAI_API_KEY` as an `{env:NEXUS_SEC_OPENAI_API_KEY}` template
  reference into the nexus MCP server environment block in `opencode.json`.
  This enables pgvector-based semantic and hybrid knowledge search via the
  Nexus MCP (`kb_search` with `search_mode=semantic` or `hybrid`). The key
  is resolved at runtime from the shell environment — never stored as a
  literal value.

## [0.7.1] - 2026-06-22

### Added

- **Prerequisites check**: `nexus pull` now checks for required external binaries
  (e.g. `rtk`, `headroom`) after the plugin install step. For each missing
  prerequisite, the CLI prints a clear warning with the tool name, which plugin
  requires it, and an install hint. Pull succeeds regardless — the check is
  informational only.
- **`auth_token` echo**: `nexus pull` now uses the `auth_token` field from the
  `af_export` response (if present) to write the PAT directly into `opencode.json`,
  without a separate read of `~/.config/nexus/credentials.toml`. Falls back to
  the token already in memory when the server does not provide the field (older hub
  versions).
- **`Prerequisite` struct** in `nexus-core` API types — deserialised from the
  `prerequisites` array in `af_export` responses.

## [0.7.0] - 2026-06-15

### Added
- Provider support: `nexus pull` consumes provider configuration from `af_export`
  and writes a `providers` block to `opencode.json` — DGX Spark auto-mapped as
  `dgx-spark` provider with `@ai-sdk/openai-compatible` type
- Init prompt fix: `nexus init` no longer prompts for API URL when the global
  config file (`~/.config/nexus/config.toml`) already exists

### Fixed
- Security: updated `rustls-webpki` to 0.103.13, resolving RUSTSEC-2026-0098,
  RUSTSEC-2026-0099, and RUSTSEC-2026-0100 — `cargo audit` clean
- Suppressed update-check banner after successful `nexus upgrade`

### Changed
- 237 tests passing (10 new provider tests)

## [0.6.13] - 2026-05-30

### Added
- Built-in plugin registry (`resolve_platform_plugins`) mapping platform plugin
  slugs to GitHub raw download URLs for automatic installation
- `nexus init`: auto-downloads platform-selected plugins from `af_export` response
  (`nexus-compaction-plus`, `nexus-cost-control`) into `.opencode/plugins/`
- `nexus pull`: downloads missing platform plugins on every pull; skips existing
  files unless `--force` is set
- Unit tests for `resolve_platform_plugins` (known slugs, unknown slugs, partial
  match, empty input — 227 tests total passing)

### Fixed
- Update-check banner no longer shown after a successful `nexus upgrade` —
  the cache is stamped with the newly installed version so the banner is
  suppressed for the remainder of the process and the next 24 h cache window

## [0.6.12] - 2026-05-27

### Added
- Background update check via GitHub API (24h cache, 3s timeout, never blocks CLI)
- `check_updates` config option to enable/disable update notifications
- Clippy lint checks in pre-commit hook

### Fixed
- 223 tests passing

## [0.6.11] - 2026-05-21

### Added
- Machine registry support (MCP v0.8.8, migration 0094)
- Session metadata display (agent model, toolstack, machine info)

## [0.6.10] - 2026-05-18

### Added
- Git Identity Guard: `nexus git verify|apply` commands
- Per-project git identity storage (user.name, user.email, user.signingkey, commit.gpgsign)
- Auto-apply git identity on `nexus init` and `nexus pull`

## [0.6.9] - 2026-05-15

### Added
- Shadow mode: `nexus shadow on|off|status` manages .git/info/exclude for agentic files

## [0.6.8] - 2026-05-12

### Added
- Smart agent file generation and sync protocol

## [0.6.7] - 2026-05-10

### Fixed
- Workspace pull with PAT-authenticated export

## [0.6.6] - 2026-05-08

### Added
- Workspace 2.0 blueprint + fork architecture

## [0.6.5] - 2026-05-05

### Added
- `nexus import` command for onboarding existing configurations
- Session metadata support

### Changed
- Shadow mode deprecated in favor of automatic .git/info/exclude management (later un-deprecated in 0.6.9)

## [0.6.4] - 2026-05-02

### Added
- Project tasks support
- CLI machine-ID generation and tracking

### Changed
- Security hardening across API communication

## [0.6.3] - 2026-04-28

### Added
- Skill resources support
- Auto-generated frontmatter in exported skills

## [0.6.2] - 2026-04-25

### Changed
- License tier refactoring and per-user licensing support

## [0.6.1] - 2026-04-22

### Added
- PDF export support for ADRs and agent skill files

## [0.6.0] - 2026-04-18

### Added
- Security hardening (TLS, credential management)
- PDF export pipeline
- Classification UX improvements

### Changed
- Performance optimizations across API calls
