# Plan: Launcher-managed local live transcription (WhisperLiveKit)

**Status:** Blocks 1–5 and 7–12 completed and verified on 2026-12-19; Block 6 (owner desktop click-through) pending.
**Date:** 2026-12-19

## Outcome, acceptance, and decision rights

**Outcome:** Selecting **Local live transcription (WebSocket)** in the launcher becomes a user-friendly flow. The launcher finds or accepts a WhisperLiveKit (WLK) installation, builds the correct server command, starts and health-checks the server, shows clear status/errors/logs, and stops the process it started when appropriate. The user no longer has to keep a separate terminal open running `wlk serve`.

**Constraints:**
- Fork policy from `opencode/HANDOVER.md`: keep changes additive under `opencode/`; no new upstream DeskDive edits for this feature (the wire fix is already done).
- No new heavy dependencies in the launcher unless unavoidable; reuse `ureq`, `std::process`, and the existing egui background-thread + mpsc pattern.
- Keep secrets out of TOML/state files; keep existing launcher options and tests green.
- Windows is the primary test platform; keep the code cross-platform where practical.

**Acceptance criteria:**
- Step 2 shows a **Local live transcription server** panel when Local live transcription is selected: program path (auto-detected or picked), backend/model/language/port settings, derived endpoint/health URLs, status (`Not configured` / `Stopped` / `Starting` / `Running` / `Failed`), last error/log tail, and Test/Start/Stop actions.
- Settings persist in launcher state (no secrets) and reload on startup.
- `Save & launch` for interactive targets (`ui`, `run`) ensures the server is healthy before launching DeskDive: it reuses an already-healthy external server, otherwise starts a managed WLK process, waits for `/health`, and surfaces failures inline without losing saved config. A server started by the launcher is stopped when the launched DeskDive process exits or the launcher closes.
- `Save only` saves settings without starting the server. `Daemon start` starts/ensures the server and leaves it running after the launcher exits (detached), with a clear note and a Stop button while the launcher is open.
- The launcher always passes `--session-idle-timeout 0` in its generated WLK command (and still allows extra custom args).
- Tests cover settings/arg building, health checking, managed start/stop lifecycle with fakes, and save/launch orchestration; real-WLK ignored test verifies managed start/stop; `cargo test`, `cargo clippy --all-targets -- -D warnings`, and `cargo fmt --all -- --check` pass.
- Docs (`opencode/README.md`, `opencode/HANDOVER.md`, `opencode/LOCAL_SPEECH_INPUT_RESEARCH.md`) describe the new workflow and troubleshooting.

**Decision rights:** Owner answered the pre-plan gate on 2026-12-19:
- **Server control:** Auto-manage the WLK process (start/health-check/stop), not detect-and-guide only, not an OS service.
- **WLK setup:** Auto-detect existing WLK/venv installs plus a path picker and stored command settings; no built-in WLK installer wizard and no whisper.cpp engine in this plan.
- **Where control lives:** Launcher only; no DeskDive runtime/TUI server management.

**Standing directive:** Implement the plan in the next session; owner does the final desktop click-through.
**Owner follow-up (2026-12-19):** Add an optional WhisperLiveKit install bootstrap batch that creates a venv and pip-installs WLK from git main when missing (Block 7); no change to auto-manage control or launcher-only control.
**Owner feedback from Block 6 (2026-12-19):** The live transcription model (`whisper-1`) had to be retyped after saving/reopening; restore saved live source, model, and endpoint selections (and desktop selection when available) on launcher startup (Block 8).
**Owner feedback (2026-12-19):** START_HERE.md must not require typing terminal commands (e.g. `git clone`, `cargo build`); every action must have a web/GitHub click path or a provided batch file, adding missing batch helpers (Block 12).
**Owner follow-up (2026-12-19):** Add a non-technical, self-serve guide for trying the fork from GitHub, with clear usage limitations (Block 11).
**Owner follow-up (2026-12-19):** Add a launcher microphone selector with a live input-level (noise) readout so the user can tell whether the voice input device is working, and pass the selected device to DeskDive (Blocks 9–10). This authorizes one small isolated upstream DeskDive patch in `src/audio/native.rs` to honor the selected input device name via `DESKDIVE_INPUT_DEVICE`; no other upstream edits.

## Summary

12 blocks (5 implementation/docs blocks + 1 owner follow-up WLK install bootstrap block + 1 owner-feedback restore-on-startup fix block + 2 owner-follow-up microphone selector/level blocks (tiny upstream DeskDive input-device env patch + launcher mic panel) + 1 owner-follow-up beginner guide block + 1 owner-feedback no-terminal guide/helper block delegated to subagents + 1 owner acceptance block). Estimated effort: ~3–5 hours of agent work plus owner click-through. No upstream DeskDive files are expected to change except the small isolated `src/audio/native.rs` input-device patch in Block 9.

## Delegation

- **Eligible:** Blocks 1–5 — subagent; the session coordinator verifies and commits each block.
- **Owner-only:** Block 6 — manual desktop click-through and acceptance (ratification).
- **Parallel:** None initially; Blocks 1 → 2 → 3 → 4 → 5 are serial because they share `local_server.rs`, `app.rs`, and `save.rs`.
- **Fallback:** `../assets/delegation.md#tooling-and-fallback` is not present in this global skills install; if subagents are unavailable, the session coordinator executes the blocks directly in order.

## Stopping points

- Before Block 6 — owner must manually click through the launcher on the desktop and accept the UX; tests cannot settle this.

## Decision queue

_Empty._ All material owner choices were resolved before drafting (see Decision rights above). Local implementation choices (e.g., exact candidate search paths, log file location, UI layout) stay with the implementing blocks.

## Coordination log

- Block 1 — subagent — done — commit `feat(launcher): add local WLK server settings and command builder` — Verify `cd opencode/launcher && cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --all -- --check` green (CARGO_TARGET_DIR redirected to C: temp because D: was full)
- Block 2 — subagent — done — commit `feat(launcher): add WLK discovery, health checks, and managed server lifecycle` — Verify green; no leftover test/WLK processes
- Block 3 — subagent — done — commit `feat(launcher): add local live transcription server panel to step 2` — Verify green
- Block 4 — subagent — done — commit `feat(launcher): orchestrate managed WLK server across save and launch` — Verify green
- Block 5 — subagent — done — commit `test(launcher): add real WLK managed lifecycle test and document workflow` — Verify green; ignored `real_wlk_managed_lifecycle` passed against temp WLK venv
- Block 7 — subagent — done — commit `feat(launcher): add optional WLK install bootstrap batch` — Verify green; skip/error paths tested, fresh network install path not exercised
- Block 8 — subagent — done — commit `fix(launcher): restore saved live selections on startup` — Verify green
- Block 9 — subagent — done — commit `feat(audio): honor DESKDIVE_INPUT_DEVICE input selection` — Verify `cargo test --locked --lib audio` and `cargo fmt --all -- --check` green
- Block 10 — subagent — done — commit `feat(launcher): add microphone selector and live input level monitor` — Verify green (cpal 0.18.2 added)
- Block 11 — subagent — done — commit `docs(opencode): add beginner-friendly start-here guide` — Verify `git diff --check` and relative-link/path checks green
- Block 12 — subagent — done — amended into commit `docs(opencode): add beginner-friendly start-here guide` — Verify build-deskdive.bat and click-only guide checks green

## Shape reference

This fork has no `docs/project-shape.md`; the shape reference is the fork policy and product direction in `opencode/HANDOVER.md` plus the launcher contract in `opencode/README.md`.

## Blocks

#### Block 1: Local server settings, state persistence, and WLK command builder

**Status:** completed
**Delegate:** subagent
**Scope:** Add a typed local-server settings model for Local live transcription: program path (wlk executable, or Python + args if the user supplies that form), backend (default `faster-whisper`), backend policy (default `localagreement`), model (default `base`), language (default `en`), host (default `127.0.0.1`), port (default `8000`), optional extra args, optional extra environment variables (e.g. `CUDA_VISIBLE_DEVICES=-1`), derived endpoint (`ws://host:port/v1`) and health URL (`http://host:port/health`). Validate fields. Build the `wlk serve ...` argument vector and always include `--session-idle-timeout 0`. Persist settings in launcher state (`~/.config/deskdive-opencode/onboarding.toml`, additive `[local_server]` table, no secrets) and add load/parse support so the launcher can restore saved settings at startup.
**Process:** none — one-off
**Requires:** nothing
**Blocked by:** none
**Write scope:** `opencode/launcher/src/local_server.rs` (new), `opencode/launcher/src/config.rs`, `opencode/launcher/src/lib.rs`, `opencode/launcher/src/paths.rs` (only if a new path helper is needed)
**Context:** `opencode/HANDOVER.md`; `opencode/README.md` section "Local live transcription with WhisperLiveKit"; `opencode/launcher/src/config.rs` (existing `LiveKind`/`LiveSource`, `desktop_config_toml`, `state_toml`, `write_generated_file`, tests style); `opencode/launcher/src/paths.rs`. Verified WLK invocation: `wlk serve --backend faster-whisper --backend-policy localagreement --model base --lan en --host 127.0.0.1 --port 8000 --session-idle-timeout 0`; endpoint `ws://127.0.0.1:8000/v1`; health `GET http://127.0.0.1:8000/health` returns `{"status":"ok","backend":"faster-whisper","ready":true}`. `state_toml` is currently write-only; add a parse/load path without breaking existing generated files.
**Tasks:**
1. Define settings/validation structs and defaults; derive endpoint/health URLs from host/port.
2. Implement argument builder with mandatory `--session-idle-timeout 0`, backend/model/language/host/port flags, and optional extra args/env.
3. Extend state TOML generation/parsing with the additive local-server table (no secrets) and tests for round-trip.
4. Add unit tests: default args, custom backend/model/port, idle-timeout flag always present, invalid host/port/model rejected, state has no secrets.
**Verify:** `cd opencode/launcher && cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --all -- --check`.
**Shape:** preserves the `opencode/HANDOVER.md` fork policy (additive under `opencode/`, minimal upstream; no upstream files touched).
**Records:** none — this fork has no ADR/PDR/CDR record system; owner choices are recorded in `opencode/HANDOVER.md`.
**Commit:** `feat(launcher): add local WLK server settings and command builder`

#### Block 2: WLK discovery, health check, and managed process lifecycle

**Status:** completed
**Delegate:** subagent
**Scope:** Implement the runtime part of `local_server`: discover candidate WLK installations (env overrides such as `WLK_BIN`/`WLK_PYTHON`, `wlk` on PATH, common venv locations, plus saved path) and validate them; perform a bounded HTTP health check against the health URL using `ureq`; spawn WLK with stdout/stderr captured to a log file under `~/.config/deskdive-opencode/logs/`; wait for health with a timeout while detecting early child exit; track ownership; stop a managed child (including child tree on Windows) and never stop an externally started healthy server. Support optional extra env vars (e.g. `CUDA_VISIBLE_DEVICES=-1`). Expose a status/state API suitable for the UI and save orchestrator, with a `Drop`/explicit stop path so the launcher does not leave orphans.
**Process:** none — one-off
**Requires:** Block 1
**Blocked by:** none
**Write scope:** `opencode/launcher/src/local_server.rs`, `opencode/launcher/tests/` (new test file if needed), `opencode/launcher/Cargo.toml` only if a dependency is unavoidable (prefer existing `ureq`)
**Context:** Block 1 `local_server` API and settings; `opencode/launcher/src/deskdive.rs` process-spawn patterns (`CREATE_NO_WINDOW`, `CREATE_NEW_CONSOLE`, output summarization); `opencode/README.md` WLK section; verified WLK behavior (health JSON, `--session-idle-timeout 0` requirement, CPU-only `CUDA_VISIBLE_DEVICES=-1` workaround). Existing WLK install for manual verification: `%LOCALAPPDATA%\Temp\opencode\wlk-venv\Scripts\wlk.exe` with sample audio in the same temp folder.
**Tasks:**
1. Implement candidate discovery and path validation; keep it deterministic and testable with temp files.
2. Implement health check with short timeout and JSON status/ready parsing.
3. Implement managed spawn with log capture, readiness polling/timeout, early-exit error reporting, and stop/kill-tree behavior.
4. Add tests using fake health servers and fake child scripts/processes: healthy external reuse, successful start/stop, startup failure (missing binary, early exit, timeout), no orphan child left after stop.
**Verify:** `cd opencode/launcher && cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --all -- --check`; confirm tests leave no child processes behind.
**Shape:** preserves the `opencode/HANDOVER.md` fork policy (additive under `opencode/`, no upstream edits).
**Records:** none — fork has no record system; operational details go in `opencode/README.md` in Block 5.
**Commit:** `feat(launcher): add WLK discovery, health checks, and managed server lifecycle`

#### Block 3: Launcher UI for the local live transcription server

**Status:** completed
**Delegate:** subagent
**Scope:** Add the server panel to step 2 when **Local live transcription (WebSocket)** is selected: editable WLK program path with **Auto-detect** action, backend/model/language/port fields with defaults, derived endpoint/health display, optional extra args/env fields, status indicator (`Not configured` / `Stopped` / `Starting` / `Running` / `Failed` with last error), command preview, log tail, and **Test** / **Start** / **Stop** buttons. Run health/start/stop on background threads using the existing mpsc channel pattern so the UI stays responsive. Restore saved local-server settings at startup. Keep step 2 validation gating Review on valid settings; an in-progress server start should show progress without freezing.
**Process:** none — one-off
**Requires:** Blocks 1, 2
**Blocked by:** none
**Write scope:** `opencode/launcher/src/app.rs` (and `opencode/launcher/src/local_server.rs` only for small UI-facing helpers)
**Context:** `opencode/launcher/src/app.rs` (`App` fields, `poll_workers`, `maybe_auto_validate`, background worker pattern in `spawn_validation`/`start_save`, `render_live_fields`, `build_live_source`, `render_review`, `live_kind_is_launchable`); `opencode/launcher/src/local_server.rs` (Blocks 1–2); `opencode/launcher/src/config.rs` state load/save.
**Tasks:**
1. Add app state fields for local-server settings, worker channels, status, last error, and log tail.
2. Implement auto-detect and field editing; derive endpoint/health and keep them in sync with host/port.
3. Implement Test/Start/Stop actions and status updates via background messages; refresh log tail on demand/periodically while running.
4. Wire settings into launcher state persistence (with Block 1/4) and keep existing live-source UI unchanged for other options.
5. Add tests for extracted UI-state transition logic if practical.
**Verify:** `cd opencode/launcher && cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --all -- --check`.
**Shape:** preserves the `opencode/HANDOVER.md` fork policy (launcher-only UI change).
**Records:** none — no durable decision record needed.
**Commit:** `feat(launcher): add local live transcription server panel to step 2`

#### Block 4: Save & launch integration with managed server lifecycle

**Status:** completed
**Delegate:** subagent
**Scope:** Integrate local-server orchestration into save/launch. When Local live transcription is selected:
- `Save only`: save config/state/settings; do not start the server.
- `Console UI` / `Agent session`: ensure a healthy server at the endpoint first (reuse an externally started healthy server; otherwise start managed WLK with saved settings); on server failure show the error inline and do not silently launch with broken speech; record server outcome in the save report. Stop a managed server when the launched DeskDive interactive process exits or the launcher closes.
- `Daemon start`: ensure the server is running, start the daemon, and leave a managed WLK process running after the launcher exits (detached) with a clear UI note; Stop button still works while the launcher is open.
Update the review screen/save report to show the server plan/status and log location; keep existing `LiveTalk`/other source behavior unchanged. Ensure `save_and_maybe_launch` remains testable with injected process/server operations where practical.
**Process:** none — one-off
**Requires:** Blocks 1–3
**Blocked by:** none
**Write scope:** `opencode/launcher/src/save.rs`, `opencode/launcher/src/deskdive.rs`, `opencode/launcher/src/app.rs`, `opencode/launcher/tests/` (orchestration tests)
**Context:** `opencode/launcher/src/save.rs` (`SavePlan`, `SaveReport`, `save_and_maybe_launch`, existing tests); `opencode/launcher/src/deskdive.rs` (`LaunchTarget`, `launch`, interactive vs non-interactive spawn behavior, Windows creation flags); `opencode/launcher/src/app.rs` (start_save, render_review, render_save_report); Block 2/3 APIs; `opencode/README.md` live-talk matrix and daemon notes.
**Tasks:**
1. Define server ownership/lifecycle rules per launch target and implement them in the save/launch path.
2. Surface server start/health failures clearly in the save report/UI; keep saved files intact.
3. Monitor interactive DeskDive child exit and stop the managed server; handle launcher exit cleanup; detach for daemon start.
4. Update review/save report rendering.
5. Add tests with fake server/child operations: reuse external healthy server, start+stop managed server, failure path, Save-only no-start, daemon detach behavior.
**Verify:** `cd opencode/launcher && cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --all -- --check`.
**Shape:** preserves the `opencode/HANDOVER.md` fork policy (launcher-only orchestration).
**Records:** none — no durable decision record needed; ownership rules documented in `opencode/README.md` in Block 5.
**Commit:** `feat(launcher): orchestrate managed WLK server across save and launch`

#### Block 5: Real WLK smoke test and documentation

**Status:** completed
**Delegate:** subagent
**Scope:** Add an ignored launcher integration test (e.g. `real_wlk_managed_lifecycle`) that uses the `local_server` module to start WLK from `WLK_BIN` (or auto-detected path), waits for health, asserts Running, stops it, and verifies the process/port is gone. Update `opencode/README.md` with the user workflow: one-time WLK install/path configuration, auto-detect and path picker, Start/Stop/Test/status/logs, no manual server terminal needed, `--session-idle-timeout 0` handled automatically, daemon-detach behavior, log location, troubleshooting (CUDA DLLs, WLK install from git main). Update `opencode/HANDOVER.md` status/next steps and add a note in `opencode/LOCAL_SPEECH_INPUT_RESEARCH.md` §9. If the existing temp WLK venv is still available, run the ignored test against it and record the result.
**Process:** none — one-off
**Requires:** Blocks 1–4
**Blocked by:** none
**Write scope:** `opencode/launcher/tests/` (new ignored test), `opencode/README.md`, `opencode/HANDOVER.md`, `opencode/LOCAL_SPEECH_INPUT_RESEARCH.md`
**Context:** `opencode/README.md` "Local live transcription with WhisperLiveKit" and "Tests and verification"; `opencode/HANDOVER.md` current status/next steps; verified WLK command/health/idle-timeout behavior; existing temp WLK venv path `%LOCALAPPDATA%\Temp\opencode\wlk-venv` (may be recreated with `pip install "git+https://github.com/QuentinFuxa/WhisperLiveKit.git"`).
**Tasks:**
1. Add the ignored managed-lifecycle test and document how to run it.
2. Update README/HANDOVER/research notes for the new launcher-managed workflow and troubleshooting.
3. Run `cargo test`, clippy, fmt; run the ignored lifecycle test if WLK is available (and keep the root real WLK speech test passing).
**Verify:** `cd opencode/launcher && cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --all -- --check`; ignored real WLK lifecycle test passes when WLK is available.
**Shape:** preserves the `opencode/HANDOVER.md` fork policy; docs remain under `opencode/`.
**Records:** none — fork has no record system; the workflow lives in `opencode/README.md`.
**Commit:** `test(launcher): add real WLK managed lifecycle test and document workflow`

#### Block 6: Owner desktop acceptance

**Status:** pending
**Delegate:** owner — manual desktop click-through and acceptance (ratification).
**Scope:** Rebuild the release launcher, run it on Windows, select Local live transcription, verify auto-detect/path picker, Test/Start/Stop/status/log tail, Save & launch with WLK managed automatically (no manual terminal), and confirm the UX meets expectations. Report any fixes needed.
**Process:** none — one-off
**Requires:** Blocks 1–5
**Blocked by:** none
**Write scope:** none — feedback only; follow-up fixes reopen/add blocks.
**Context:** updated `opencode/README.md` workflow; rebuilt `opencode/launcher/target/release/deskdive-opencode-launcher.exe`; `opencode/HANDOVER.md`.
**Tasks:**
1. Rebuild the release launcher (use a target dir with free disk space if `D:` is still tight).
2. Run the click-through and report acceptance or issues.
**Verify:** manual desktop click-through; owner acceptance.
**Shape:** preserves the `opencode/HANDOVER.md` fork policy.
**Records:** none — acceptance is recorded in the session summary/HANDOVER update, not a record file.
**Commit:** none — owner acceptance/report-only block.

#### Block 7: Optional WLK install bootstrap batch (owner follow-up)

**Status:** completed
**Delegate:** subagent
**Scope:** Add a tracked optional batch bootstrap `opencode/launcher/install-wlk.bat` that installs WhisperLiveKit from git main when missing: detect an existing `WLK_BIN` or existing default venv (`~/.local/share/whisperlivekit`) `wlk` executable and skip install when present; otherwise locate Python (`py -3`, `python`, `python3`), create the venv (default `~/.local/share/whisperlivekit`, overridable via `WLK_VENV_DIR`), install/upgrade pip and `git+https://github.com/QuentinFuxa/WhisperLiveKit.git`, verify the `wlk(.exe)` executable exists, and print clear errors/troubleshooting with non-zero exit codes on failure. Keep repo paths relative; use the existing auto-detected home venv location so launcher **Auto-detect** finds it with no extra config. Update `opencode/README.md` and `opencode/HANDOVER.md`.
**Process:** none — one-off
**Requires:** Blocks 1–5
**Blocked by:** none
**Write scope:** `opencode/launcher/install-wlk.bat` (new), `opencode/README.md`, `opencode/HANDOVER.md`
**Context:** `opencode/launcher/src/local_server.rs` discovery roots (`~/.local/share/whisperlivekit`, `Scripts/wlk.exe` on Windows / `bin/wlk` on Unix); `opencode/README.md` "One-time WLK install", "Launcher-managed workflow", "Troubleshooting"; `opencode/HANDOVER.md`; existing `opencode/launcher/launch.bat` and `install-desktop-shortcut.ps1` for relative-path style; verified WLK install requires git main (`pip install "git+https://github.com/QuentinFuxa/WhisperLiveKit.git"`, PyPI 0.2.28 predates the realtime endpoint); existing temp WLK venv at `%LOCALAPPDATA%\Temp\opencode\wlk-venv` for testing the "already installed" skip path.
**Tasks:**
1. Implement `install-wlk.bat`: idempotent existing-install check, Python detection, venv creation, pip install from git main, verification, clear messages, non-zero exit codes on failure, no automatic install unless run.
2. Update README (one-time WLK install batch usage, Auto-detect afterwards, troubleshooting) and HANDOVER.
3. Verify the skip path with existing temp venv via `WLK_VENV_DIR`, check error paths/messages where testable, and ensure existing launcher tests still pass.
**Verify:** run `opencode\launcher\install-wlk.bat` with `WLK_VENV_DIR=%LOCALAPPDATA%\Temp\opencode\wlk-venv` (existing wlk -> skip, exit 0), exercise error/syntax paths; `cd opencode/launcher && cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --all -- --check` (unchanged green).
**Shape:** preserves the `opencode/HANDOVER.md` fork policy (additive under `opencode/`; optional bootstrap, no upstream edits).
**Records:** none — fork has no record system; usage lives in `opencode/README.md`.
**Commit:** `feat(launcher): add optional WLK install bootstrap batch`

#### Block 8: Restore saved launcher selections on startup (owner feedback)

**Status:** completed
**Delegate:** subagent
**Scope:** On launcher startup, restore the saved launcher state selections: `live_source` (preselect the saved live-talk source), `live_model` and `live_endpoint` into the matching per-source form fields (e.g. `local_live_model` / `local_live_endpoint` for Local live transcription, so `whisper-1` is not required to be retyped), and saved `desktop_provider` / `desktop_model` selection once the validated catalog is available (fall back to the existing recommended choice if absent). Do not restore secrets/API keys (keep key fields empty; no secrets in state). Keep the existing `[local_server]` restore and endpoint sync working; legacy/absent state files must keep current defaults; unknown keys are ignored safely. Add unit tests for state parsing and restore mapping.
**Process:** none — one-off
**Requires:** Blocks 1, 3, 4
**Blocked by:** none
**Write scope:** `opencode/launcher/src/config.rs`, `opencode/launcher/src/app.rs`, `opencode/README.md`
**Context:** `opencode/launcher/src/config.rs` (`LauncherState` serialized fields `desktop_provider`, `desktop_model`, `live_source`, `live_model`, `live_endpoint`, `live_credential_name`; `state_toml` / `state_toml_with_local_server`; `LiveSource`, `LiveKind::key()`, validation helpers); `opencode/launcher/src/app.rs` (`App` fields `live_kind`, `opencode_live_model`, `gemini_model/endpoint`, `openai_model/endpoint`, `local_realtime_model/endpoint`, `local_stt_model/endpoint`, `local_live_model/endpoint`, `desktop_selected`; `App::new()` startup restore of `load_local_server_settings`; catalog validation in `spawn_validation`/`poll_workers` where `desktop_selected` picks recommended; tests style); current saved state file `C:\Users\Zagart\.config\deskdive-opencode\onboarding.toml` shows `live_source = "local_live_transcription"`, `live_model = "whisper-1"`, `live_endpoint = "ws://127.0.0.1:8000/v1"`; `opencode/README.md` launcher state section. No secrets are stored (keys never restored).
**Tasks:**
1. Add a parse/load helper for saved launcher state selections (non-secret fields only): desktop provider/model, live source key, live model, live endpoint. Handle missing/legacy/invalid values gracefully without failing app startup.
2. Restore saved values in `App::new()` before any UI: prefill live source selection and the matching model/endpoint fields; remember saved desktop provider/model and apply it when the catalog validates if the candidate exists (otherwise keep recommended).
3. Add unit tests: parsing state with Local live transcription restores `live_kind`, `local_live_model = "whisper-1"`, endpoint; other live sources' fields map correctly; migrated/legacy/absent state keeps defaults; desktop selection restored when present and falls back when missing; no secret/key fields restored.
4. Update `opencode/README.md` briefly that saved live source/model/endpoint and desktop selection are restored on startup (keys are not stored).
**Verify:** `cd opencode/launcher && cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --all -- --check` (use `$env:CARGO_TARGET_DIR='C:\Users\Zagart\AppData\Local\Temp\opencode\deskdive-launcher-target'` if cached target dir desired; D: has space). Report exact commands/results.
**Shape:** preserves the `opencode/HANDOVER.md` fork policy (launcher-only change; no upstream edits; no secrets in state).
**Records:** none — fork has no record system.
**Commit:** `fix(launcher): restore saved live selections on startup`

#### Block 9: DeskDive input-device override via `DESKDIVE_INPUT_DEVICE` (owner follow-up)

**Status:** completed
**Delegate:** subagent
**Scope:** Make DeskDive honor a selected microphone device name via the `DESKDIVE_INPUT_DEVICE` environment variable: in `src/audio/native.rs`, when the variable is unset or blank keep the current `default_input_device()` behavior; when set, pick the input device whose name matches the trimmed requested name case-insensitively (exact name match), and if none matches return a clear `AudioError` (e.g. `AudioError::Capture("Configured input device not found: ...")`). Keep a tiny isolated upstream patch; no config/TOML schema changes; add a pure helper for name matching with unit tests (case-insensitive/trim/exact match/missing).
**Process:** none — one-off
**Requires:** nothing
**Blocked by:** none
**Write scope:** `src/audio/native.rs`
**Context:** `src/audio/native.rs` (`microphone()` currently uses `cpal::default_host().default_input_device()`, `build_stream!` macro, `input` builder; `AudioError` from `src/audio/mod.rs`: `Unavailable(String)`, `Capture(String)`, `Playback(String)`); `Cargo.toml` (`cpal = "0.18.2"`); `opencode/HANDOVER.md` fork policy (small isolated upstream patches allowed when unavoidable); the launcher (Block 10) will set `DESKDIVE_INPUT_DEVICE` on DeskDive launches. Device names come from `cpal::Device::name()`.
**Tasks:**
1. Add `DESKDIVE_INPUT_DEVICE` handling in `microphone()`: trim var; unset/blank -> default input device as before; set -> enumerate host input devices, match name case-insensitively/trimmed; missing/unavailable -> clear error (`AudioError::Capture` or `Unavailable`, message names the requested device) instead of silently using another mic.
2. Extract a pure, unit-testable name-matching helper (e.g. matching requested name against device names) and add unit tests in `src/audio/native.rs` (`#[cfg(test)] mod tests`) for trim/case/exact/missing.
3. Keep formatting/clippy clean.
**Verify:** run from repo root `cargo test --locked --lib audio` (builds the lib tests and runs audio tests; if the filter matches zero tests adjust to the correct audio test module/filter and report) and `cargo fmt --all -- --check`. Report exact commands/results. Do not modify `Cargo.toml`/`Cargo.lock`.
**Shape:** minimal isolated upstream patch allowed by the fork policy; no schema/interface changes beyond the env var.
**Records:** none — fork has no record system.
**Commit:** `feat(audio): honor DESKDIVE_INPUT_DEVICE input selection`

#### Block 10: Launcher microphone selector and live input-level monitor (owner follow-up)

**Status:** completed
**Delegate:** subagent
**Scope:** Add a **Microphone** section to launcher Step 2 (visible whenever a live source other than None is selected, including Local live transcription and Local STT): an input-device selector with a first **System default** entry (showing the resolved default device name when available) plus enumerated cpal input devices and a **Refresh** action; persist a named device selection in launcher state (additive `[audio] input_device = "..."`, no secrets, restored at startup); and a live input-level test (Start/Stop test button) showing the current RMS (and peak) in dBFS, a visual meter bar, and a qualitative status (e.g. `No signal` / `Quiet` / `Good` / `Clipping`) updated by a background audio thread over mpsc so the UI stays responsive; stop the stream on toggle, selection change, and launcher close; surface device/stream errors inline. Pass the selected device to DeskDive launches via `DESKDIVE_INPUT_DEVICE=<name>` for interactive and daemon targets (`env_remove` when System default is selected); Save only does not launch; daemon start note that an already-running daemon keeps its previous device until restarted. Add `cpal = "0.18.2"` to the launcher crate (same version already used by DeskDive root Cargo.toml; copy dependency features as needed). Update `opencode/README.md` and `opencode/HANDOVER.md`.
**Process:** none — one-off
**Requires:** Block 9
**Blocked by:** none
**Write scope:** `opencode/launcher/Cargo.toml`, `opencode/launcher/Cargo.lock`, `opencode/launcher/src/audio_input.rs` (new), `opencode/launcher/src/lib.rs`, `opencode/launcher/src/config.rs`, `opencode/launcher/src/save.rs`, `opencode/launcher/src/deskdive.rs`, `opencode/launcher/src/app.rs`, `opencode/README.md`, `opencode/HANDOVER.md`
**Context:** `opencode/launcher/src/app.rs` (`App`, `Step::Models` / `render_live_fields`, `render_local_server_panel` as the background worker + mpsc pattern to mirror, `LocalServerPanel`, `poll_workers`/`logic`, startup restore added in Block 8, `start_save` building `SaveOptions`/`SavePlan`); `opencode/launcher/src/config.rs` (`LauncherState`, `state_toml_with_local_server`, `SavedLauncherState`/`parse_saved_launcher_state`/`load_saved_launcher_state` from Block 8, state tests); `opencode/launcher/src/save.rs` (`SaveOptions`, `SavePlan`, `SaveRuntime` trait `launch`/`launch_monitored`, `DeskDiveRuntime`); `opencode/launcher/src/deskdive.rs` (`launch`, `spawn_interactive`, `LaunchTarget`, tests with temp binaries); `opencode/launcher/Cargo.toml`; `opencode/README.md`; `opencode/HANDOVER.md`; `src/audio/native.rs` (Block 9 env var contract `DESKDIVE_INPUT_DEVICE`; DeskDive uses `cpal::default_host().default_input_device()` unless env var set). Device identifier is the device name string; handle duplicate names by deduping display names or first matching. Level math: mono mix of channels; RMS dBFS = 20*log10(max(rms, 1e-6)) with floor around -120 dBFS; silence -> -120 dBFS; status thresholds e.g. No signal < -60 dBFS, Quiet < -35, Good < -1 (peak < -0.5), Clipping above; choose reasonable thresholds, document meaning in README. Tests must not require a real microphone (pure level/status/parse/state/env tests or injected fake source).
**Tasks:**
1. Add `src/audio_input.rs` with device enumeration (`list_input_devices` returning default device name + unique input device names), pure level computation/status, and a background monitor worker (cpal input stream -> mono f32 RMS/peak updates -> mpsc) with clean Start/Stop and Drop/close handling. Add `cpal = "0.18.2"` dependency + lock update.
2. Add launcher state support for `[audio] input_device` (read at startup, write via save path when a named device is selected; omit table for System default; preserve old state/back-compat; no secrets) and unit tests for round-trip/parse/absence.
3. Wire device selection into DeskDive launch: `SaveOptions` carries selected device; `SaveRuntime::launch`/`launch_monitored` or equivalent pass it; `deskdive::launch`/`spawn_interactive` set `DESKDIVE_INPUT_DEVICE` when named and remove it for System default; test propagation via fake runtime and a pure env-application helper.
4. Add the Microphone UI section in Step 2 (shown for non-None live kinds): device selector/System default + Refresh, Test microphone Start/Stop, bar + dBFS readout (RMS and peak) + status label, inline errors; background polling updates UI; stop stream on selection change/app close; restore saved device on startup. Add tests for extracted UI-state/level mapping if practical.
5. Update README (Microphone section, thresholds, System default vs named device, `DESKDIVE_INPUT_DEVICE`, daemon restart note, troubleshooting no device/silent) and HANDOVER (status, upstream files touched now includes `src/audio/native.rs`).
**Verify:** `cd opencode/launcher && cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --all -- --check` (use `$env:CARGO_TARGET_DIR='C:\Users\Zagart\AppData\Local\Temp\opencode\deskdive-launcher-target'` if cached; note Cargo.lock changes when cpal is added). Report exact commands/results.
**Shape:** preserves the `opencode/HANDOVER.md` fork policy; launcher feature integrates with the Block 9 env contract.
**Records:** none — fork has no record system; usage/thresholds documented in `opencode/README.md`.
**Commit:** `feat(launcher): add microphone selector and live input level monitor`

#### Block 11: Beginner-friendly GitHub user guide (owner follow-up)

**Status:** completed
**Delegate:** subagent
**Scope:** Create a plain-language self-serve guide `opencode/START_HERE.md` for a non-technical person to try this fork from GitHub: what it is, what they need, how to download the `opencode` branch (the fork's work is on branch `opencode`, not default `main`), first-run launch (Windows `opencode\launcher\launch.bat`, auto-build via Rust/rustup if needed, DeskDive binary requirement), wizard walkthrough (OpenCode key, desktop model, live source, Local live transcription, WLK Auto-detect / optional `install-wlk.bat`, CPU env override `CUDA_VISIBLE_DEVICES=-1`, Microphone selector + live level test, Test/Start/Stop, Save only / Save & launch Agent session / Daemon start), what to expect and limitations (no packaged installer/release yet; OpenCode live `gpt-live-1.1` disabled pending `openai-live`; local live transcription is STT input only with text replies, no TTS; WLK install needs Python 3 + Git + network from git main; Windows primary; daemon keeps old mic until restarted; CPU latency vs GPU unverified; what is never stored — API keys/credentials stay in DeskDive store; no secrets in launcher state), troubleshooting in plain language, and where to get help/report issues. Link it from the top of `opencode/README.md` and mention it in `opencode/HANDOVER.md`.
**Process:** none — one-off
**Requires:** Blocks 1–5, 7–10
**Blocked by:** none
**Write scope:** `opencode/START_HERE.md` (new), `opencode/README.md`, `opencode/HANDOVER.md`
**Context:** `opencode/README.md`, `opencode/HANDOVER.md`, `opencode/plans/local-live-transcription-ui.md`; repo facts: fork is `github.com/zagart/desk-dive-opencode`, default branch is `main` (upstream mirror) while fork work/commits live on branch `opencode`, `gh release list` shows no GitHub Releases (so no prebuilt installer/download yet), `opencode/launcher/launch.bat` builds the launcher if missing (needs Rust 1.95+ and disk space) and opens the GUI, DeskDive lookup order (`DESKDIVE_BIN`, sibling, PATH; launch.bat defaults to installed `%LOCALAPPDATA%\DeskDive\bin\deskdive.exe` if present), `opencode/launcher/install-wlk.bat` optional WLK venv bootstrap, `opencode/launcher/install-desktop-shortcut.ps1`, microphone selector/level thresholds and `DESKDIVE_INPUT_DEVICE`, live-talk limitations/matrix, pricing note (OpenCode Console balance vs Go allowance), tests/verification summary.
**Tasks:**
1. Write `opencode/START_HERE.md` in friendly, non-technical language: short "Is this for me?" intro, "What you need", numbered "Try it in 10 minutes" steps with copy-paste commands (Windows-first, brief note for Linux/macOS), "What you should see", "What works and what doesn't yet" limitations table/bullets, privacy/secrets note, troubleshooting (no mic signal, WLK missing, CUDA error -> `CUDA_VISIBLE_DEVICES=-1`, port in use, Whisper said something wrong / ignored chatter, slow first start / CPU latency), "Where to ask/get help" (GitHub issues on fork). Use relative links to `README.md` and `launch.bat` etc.; never hardcode `D:\Repositories\...` or personal `C:\Users\Zagart` paths (use placeholders like `<repo>`, `%USERPROFILE%`).
2. Add a clear link at the top of `opencode/README.md` and a mention in `opencode/HANDOVER.md`.
3. Verify: check the markdown renders sensibly, relative links resolve, no secrets/personal absolute paths; run `git diff --check`.
**Verify:** `git diff --check`; confirm no absolute personal paths (`Zagart`, `D:\Repositories`) in the new/edited docs; report exact checks.
**Shape:** preserves the `opencode/HANDOVER.md` fork policy (docs under `opencode/` only; no upstream root docs changes).
**Records:** none — fork has no record system; the guide is living documentation.
**Commit:** `docs(opencode): add beginner-friendly start-here guide`

#### Block 12: No-terminal START_HERE rewrite and DeskDive build helper (owner feedback)

**Status:** completed
**Delegate:** subagent
**Scope:** Rewrite `opencode/START_HERE.md` as a Windows-only click guide with no terminal commands or copy-paste command blocks: every action uses either a provided batch/helper or a web/GitHub click path (GitHub branch `opencode` -> Code -> Download ZIP or direct archive URL; rustup.rs installer; provided `build-deskdive.bat` + `launch.bat`; `install-wlk.bat`; browser installers for Python 3 from python.org and Git from git-scm.com). Add `opencode/launcher/build-deskdive.bat` (new) that builds the fork's DeskDive release binary with a double-click: resolves repo root relative to `%~dp0`, checks `cargo` with a clear message + https://rustup.rs link when missing, runs `cargo build --release --locked --bin deskdive` from repo root, verifies `target\release\deskdive.exe`, prints next step (double-click `launch.bat`), keeps the window open for double-click use via `pause` unless `--no-pause` is passed, non-zero exit codes on failure. **Correct platform claims honestly:** Windows 10/11 is the only tested/supported platform for this fork's launcher and helpers; remove claims that Linux/macOS work, remove the Linux/macOS how-to and shell blocks, and state that Linux/macOS are untested/unsupported for this fork (no .bat helpers; launcher build unverified there; `DESKDIVE_INPUT_DEVICE` microphone selection is only implemented in DeskDive's Windows/macOS native audio backend, not Linux's `arecord`/`aplay` backend). Update `opencode/README.md` and `opencode/HANDOVER.md` for the new helper, no-terminal guide, and corrected platform claims. Owner directive: these changes will be amended into the previous guide commit by the coordinator (executor still does not commit).
**Process:** none — one-off
**Requires:** Block 11
**Blocked by:** none
**Write scope:** `opencode/START_HERE.md`, `opencode/launcher/build-deskdive.bat` (new), `opencode/README.md`, `opencode/HANDOVER.md`
**Context:** `opencode/START_HERE.md` (current guide contains forbidden command blocks: `git clone`, `git switch`, `cargo build`, `set DESKDIVE_BIN`, `set CARGO_TARGET_DIR`, `powershell -File ...`, `opencode\launcher\install-wlk.bat` typed in console, Linux/macOS shell blocks, manual pip/wlk commands, `deskdive credential set` syntax); `opencode/launcher/launch.bat` (builds launcher if missing, sets DESKDIVE_BIN precedence target\release then target\debug then `%LOCALAPPDATA%\DeskDive\bin\deskdive.exe`, auto-creates Desktop shortcut if missing); `opencode/launcher/install-wlk.bat` (optional WLK bootstrap; needs Python 3 + Git + network; can be double-clicked but output closes — consider guide wording); `opencode/README.md` (line ~38 claims Windows/Linux/macOS desktop support; line ~40 mentions Linux ALSA; microphone/troubleshooting mentions Linux); `opencode/HANDOVER.md`; `src/audio/mod.rs` (`native` module cfg is `macos`/`windows` only; Linux uses `linux.rs`); `src/audio/linux.rs` (`LinuxAudio` uses external `arecord`/`aplay`, ignores `DESKDIVE_INPUT_DEVICE`); `src/audio/native.rs` (Block 9 `DESKDIVE_INPUT_DEVICE` patch only applies to macOS/Windows); upstream DeskDive has GitHub Release v0.4.0 assets (`deskdive-x86_64-pc-windows-msvc.zip`), but the fork's patches for OpenCode transport and realtime transcription live in this repo's `src/`, so a fork-built `target\release\deskdive.exe` is the correct binary (launch.bat prefers it over an installed upstream binary). Repo facts: work is on branch `opencode` (default branch `main` is upstream mirror), direct ZIP URL `https://github.com/zagart/desk-dive-opencode/archive/refs/heads/opencode.zip` works in a browser; no fork GitHub Releases exist yet; this fork's launcher/helpers were only built and tested on Windows.
**Tasks:**
1. Add `opencode/launcher/build-deskdive.bat`: ASCII-safe, relative paths only, runs from double-click or cmd; checks cargo; builds `cargo build --release --locked --bin deskdive` from repo root; verifies `target\release\deskdive.exe`; prints friendly success/next steps and clear failures; `pause` only when interactive unless `--no-pause`; exit codes.
2. Rewrite `opencode/START_HERE.md` to be click-only for Windows: browser download steps for branch `opencode` ZIP (URL + GitHub UI path), rustup.rs installer, double-click `build-deskdive.bat`, double-click `launch.bat` (auto builds launcher + creates Desktop shortcut), browser installers for Python/Git if using `install-wlk.bat`, UI-only wizard instructions (no code/shell command blocks or terminal prompts at all; settings like `CUDA_VISIBLE_DEVICES=-1` described as text to type into the panel field, not a terminal command), limitations, privacy, troubleshooting with click paths/README links, help links. Remove Linux/macOS how-to and all shell/PowerShell/bat blocks; state plainly that this fork's launcher/helpers are Windows-only and Linux/macOS are untested/unsupported.
3. Update README/HANDOVER pointers for `build-deskdive.bat` and the click-only guide; correct README platform requirement and Linux microphone notes to say Windows is the tested/supported platform, Linux/macOS untested/unsupported, and `DESKDIVE_INPUT_DEVICE` is not implemented by DeskDive's Linux `arecord`/`aplay` audio backend.
**Verify:** test `build-deskdive.bat --no-pause` (build may take several minutes; verify `target\release\deskdive.exe` appears) and its no-cargo/missing-cargo error path if testable; check `START_HERE.md` has zero fenced command blocks (no ```bat/sh/powershell blocks; no `git clone`, `cargo build`, `set `, `pip install`, `wlk serve` terminal instructions); personal-path check (`Zagart`, `D:\Repositories`, `C:\Users\Zagart` except repo URL) and `git diff --check`. Report exact commands/results.
**Shape:** preserves the `opencode/HANDOVER.md` fork policy (docs under `opencode/`, additive batch helper under `opencode/launcher/`; no upstream edits).
**Records:** none — fork has no record system; the guide is living documentation.
**Commit:** `docs(opencode): add beginner-friendly start-here guide` (amended per owner directive)
