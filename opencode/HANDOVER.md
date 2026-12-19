# Handover — desk-dive-opencode

**Status:** launcher MVP implemented and verified; local live transcription (WhisperLiveKit) wire fix + launcher option implemented and validated; launcher-managed WLK server (Blocks 1–5 of `opencode/plans/local-live-transcription-ui.md`: lifecycle, discovery, settings persistence, UI panel, save/launch orchestration, ignored real WLK lifecycle test + docs) implemented and verified. Block 6 (owner desktop click-through) is pending. Fork exists, branch `opencode` has the minimal upstream patches (`transport.rs`, `wire/realtime.rs`, `tests/realtime_suite.rs`) plus the standalone `opencode/launcher` egui crate, tests, and `opencode/README.md`.

## Repo and branch model

- Local clone: `D:\Repositories\desk-dive-opencode`
- GitHub fork: `https://github.com/zagart/desk-dive-opencode` (forked from `lymvista/DeskDive`)
- Remotes:
  - `origin` = `https://github.com/zagart/desk-dive-opencode.git`
  - `upstream` = `https://github.com/lymvista/DeskDive.git`
- Current branch: `opencode` (based on `83e58e2`, same as `upstream/main`)
- Branch plan: `main` mirrors `upstream/main` (never add custom commits there); all fork work lives on `opencode`. Sync with `git fetch upstream && git switch main && git merge --ff-only upstream/main && git switch opencode && git rebase main` (or merge `main`). Optional: set fork's default branch to `opencode` after first push.
- Custom code must be **additive** under new top-level directories (e.g. `opencode/launcher/` as an independent Cargo project with `[workspace]`), plus only small isolated upstream patches in `src/` when unavoidable. Do not edit upstream root `Cargo.toml`, docs, or tests for launcher concerns.

## Agreed product direction

- Simple onboarding launcher for DeskDive with OpenCode:
  1. Screen 1: enter OpenCode API key (validate immediately).
  2. Screen 2: choose the OpenCode desktop/agent model; explicitly choose the live-talk model/source (no silent default).
  3. Screen 3: review, save config + credentials, launch DeskDive.
- UI stack: **small standalone Rust + egui/eframe launcher crate** (not Vecting's Rune stack; Vecting's Rune is a pinned custom git dep with Rust 1.99.1 constraints; reuse logic/approach only, e.g. model catalog parsing and OpenCode Go preset ideas).
- Fork policy: **minimal clean fork** — start fresh from upstream; do not carry the earlier OpenCode ACP-uplink prototype in `D:\Repositories\deskdive-app` (those changes remain uncommitted there and are out of scope). Only carry what the launcher needs.
- Live talk: user wants **both** OpenCode-hosted live and external/local sources. OpenCode TTS/realtime is billed from Console balance (not Go allowance) and is expensive; expect external/local sources to be the practical default. Onboarding must let the user explicitly pick the live source and model.

## Verified OpenCode facts (with the user's existing key)

- Key exists in `%USERPROFILE%\.local\share\opencode\auth.json` under `opencode-go.key` (do not print it).
- `GET https://opencode.ai/console/api/v1/models` with `Authorization: Bearer <key>` returns workspace-usable providers/models as `{ providerId: { id, name, models: { modelId: { type, name, modalities, limit, cost, api, recommended_api, ... } } } }`.
  - With the user's key: `opencode-go` currently lists only `deepseek-v4.1-flash` (chat, input text+image, billing source `go-plus` when using the Go endpoint with session header).
  - `opencode` (Console, balance-billed) lists ~18 chat models plus realtime/transcription/speech/image/video/embedding types.
- `GET https://opencode.ai/inference/v1/models` (OpenAI list shape) returns full public catalog; `opencode` provider voice entries in `/console/api/v1/models` include:
  - realtime: `gpt-live-1.1` (full-duplex voice; price $0.05/min active, **Console balance**, not Go)
  - transcription: `gpt-transcribe`, `whisper-large-v3`, `whisper-large-v3-turbo`, `gemini-transcribe-1`, `grok-voice-transcribe-2.0`, `voxtral-*`
  - speech/TTS: `grok-voice-tts-1.0`, `gemini-3.8-flash-tts`, `gemini-3.8-flash-tts-lite`, `kokoro-82m`, `sonic-3`, `voxtral-tts-3`
- Endpoints:
  - Go chat: `https://opencode.ai/inference/go/openai/v1/chat/completions` (also `https://opencode.ai/zen/go/v1`). **Requires `x-opencode-session` header**; without it returns HTTP 400 `MissingSessionID`. With header, requests bill `go-plus` allowance. Docs also ask for a custom User-Agent.
  - Console chat: `https://opencode.ai/inference/openai/v1/chat/completions` works with the same key **without** the session header and bills Console `balance`.
  - Console catalog entry `api` usually contains only the model's native protocol (`chat-completions`, `responses`, `messages`, `generate-content`). For MVP, restrict desktop-model picker to chat models whose API includes `chat-completions` (or `recommended_api == "chat-completions"`); Console translates other text APIs but that is unverified in DeskDive.
  - Go model `deepseek-v4.1-flash` supports image input (vision) and tool calls; vision request against Go endpoint succeeded with header + custom UA.
- **Live talk constraint:** `gpt-live-1.1` uses OpenAI's newer **Live API** (`wss://…/v1/live/sessions`, `session.start` → `session.started`, WebRTC/WebSocket/SIP), **not** OpenAI Realtime (`/v1/realtime`). DeskDive v0.4's `openai-realtime` wire is not compatible. Using OpenCode live talk needs either a new wire adapter (`openai-live`, with `https://opencode.ai/inference/openai/v1` base + model `gpt-live-1.1`) or an STT+TTS pipeline. Upstream DeskDive has STT (`openai-transcribe`) for voice input to chat brains but **no TTS output role** for chat models.
- Upstream DeskDive already supports these live routes via `deskdive.toml`:
  - `kind = "gemini-live"` (default model `gemini-4-live`, default endpoint `wss://generativelanguage.googleapis.com`, `routing.speech = "passthrough"`, `routing.brain = <provider>`)
  - `kind = "openai-realtime"` (explicit model required, default endpoint `wss://api.openai.com/v1/realtime`, custom ws endpoint supported, `routing.speech = "passthrough"`, `routing.brain = <provider>`)
  - `kind = "openai-transcribe"` for local/remote STT (e.g. endpoint `http://127.0.0.1:8080/v1`, model `whisper-1`) with desktop chat brain as `brain`
  - `qwen-omni-realtime` also exists but needs region/workspace/endpoint handling.

## Work already done in the fork

- Created fork and local clone, added `upstream` remote, created `opencode` branch from `83e58e2`.
- Patch to `src/models/brain/transport.rs` (committed on `opencode`):
  - For `opencode.ai` endpoints whose path starts with `/inference/` or `/zen/`, `Transport::new` now adds `x-opencode-session: deskdive-<uuid>` and `User-Agent: deskdive-opencode/<version>` headers.
  - Added unit test `opencode_inference_endpoints_send_a_session_id_and_client_user_agent` in `transport.rs`; verified passing (`cargo test --locked --lib opencode_inference_endpoints_send`).
- `opencode/HANDOVER.md` added.

## Launcher MVP implemented

- `opencode/launcher/` standalone Cargo project (`[workspace]`, Rust 1.95+ for eframe 0.38.1): `catalog.rs` (OpenCode Console catalog fetch/filter, auth.json load, key validation), `config.rs` (DeskDive v1 TOML generation, launcher state, validators, atomic writes/backups), `deskdive.rs` (binary lookup, `credential set --stdin`, UI/run/daemon launch), `save.rs` (save orchestrator), `app.rs` + `main.rs` (3-step egui wizard), `paths.rs`.
- Screen 1 validates the OpenCode key against `/console/api/v1/models` (debounced auto-validation + button/Enter; optional load from `~/.local/share/opencode/auth.json`; key never displayed in errors or written to config).
- Screen 2 filters desktop candidates (`chat`, image input, `chat-completions`, providers `opencode-go`/`opencode`, recommends `opencode-go/deepseek-v4.1-flash`, shows Go allowance vs Console balance) and requires an **explicit** live source choice: None, OpenCode live (`gpt-live-1.1`), external Gemini Live, external OpenAI Realtime, local compatible realtime, local compatible STT. Model fields are explicit; external keys are collected; local key optional.
- Screen 3 reviews selections/paths/credential names/binary, stores credentials via `deskdive credential set <name> --stdin`, writes `deskdive.toml`, `deskdive-live.toml` (when realtime source selected), and `~/.config/deskdive-opencode/onboarding.toml` (no secrets) with backups + atomic writes, then launches `ui`, `run`, or `daemon start` (new console on Windows for interactive targets).
- OpenCode live config is saved with intended `kind = "openai-live"` + endpoint/model + credential reference; live launch is disabled with explicit UI note until the `openai-live` wire adapter exists. Local STT goes into desktop config (`[providers.speech] kind = "openai-transcribe"` + `routing.speech = "speech"`).
- Tests: 20 unit tests + ignored real-env tests (`real_key_catalog_smoke`, `deskdive_compat`, `real_key_smoke`, `isolated_full_flow`). Verified in an isolated HOME/USERPROFILE with the real key (never printed): catalog fetch, generated configs accepted by DeskDive (`config show`), credential storage/list via CLI, daemon start/status/stop via launcher helper, and real Go/Console inference calls (Go with session header + UA bills `go-plus`; Console reports `balance`). `isolated_full_flow` was stopped after proving `daemon start`; on Windows existing daemon must be stopped temporarily because IPC pipe is per-user, not per-HOME.
- `/opencode/README.md` documents fork/branch model, launcher build/run, files written, credential names, live-talk matrix/limitations, pricing notes, and tests.

## Planned launcher design (original notes, implemented)

Create `opencode/launcher/` as its own Cargo project with `[workspace]`; package/binary e.g. `deskdive-opencode` / `deskdive-opencode-launcher`. Suggested deps: `eframe`/`egui` (currently 0.38.1), `ureq` 2.x or `reqwest` blocking (rustls), `serde`, `serde_json`, `toml` (confirm latest versions via cargo). Add `opencode/launcher/.gitignore` for `/target`.

Suggested modules:
- `catalog.rs`: fetch/parse `/console/api/v1/models`; build candidate lists:
  - desktop candidates: `type == "chat"`, input includes image (`image` or `image/*`), provider `opencode-go` or `opencode`, available via `chat-completions` API; show billing source (Go allowance vs Console balance), recommend `opencode-go/deepseek-v4.1-flash` if present.
  - live candidates for OpenCode source: `type == "realtime"` (currently `gpt-live-1.1`); optionally later transcription/speech models.
- `config.rs`: generate DeskDive v1 TOML.
  - `~/.config/deskdive/deskdive.toml` for desktop brain:
    - `[providers.opencode_desktop] kind = "openai-compat"`, `endpoint` = Go base (`https://opencode.ai/inference/go/openai/v1`) for Go models, Console base (`https://opencode.ai/inference/openai/v1`) for Console models, `model`, `credential_name = "opencode_api_key"`; `[routing] brain = "opencode_desktop"`, decide local, motor direct, verify os, speech disabled (or local STT if chosen).
  - `~/.config/deskdive/deskdive-live.toml` for realtime live talk (separate config because DeskDive has a single `brain` route; realtime live model is itself the brain):
    - Gemini Live / OpenAI Realtime / local compatible realtime: `[providers.live]` + `routing.speech = "passthrough"`, `routing.brain = "live"`.
    - Local STT option belongs in desktop config: `[providers.speech] kind = "openai-transcribe" ...`, `routing.speech = "speech"`, `routing.brain = "opencode_desktop"` (voice input, text reply; no upstream TTS).
    - OpenCode live (`gpt-live-1.1`): save intended `[providers.live] kind = "openai-live" endpoint = "https://opencode.ai/inference/openai/v1" model = "gpt-live-1.1" credential_name = "opencode_api_key"` plus routing, but disable live launch with an explicit UI note until the fork adds the `openai-live` wire adapter. Store launcher state in `~/.config/deskdive-opencode/onboarding.toml` (no secrets).
  - Back up existing `deskdive.toml` before writing; write atomically.
- `deskdive.rs`: locate `deskdive.exe` (`DESKDIVE_BIN`, sibling of launcher, then PATH). Store credentials by invoking `deskdive credential set <name> --stdin` with secret on stdin (names e.g. `opencode_api_key`, `gemini_api_key`, `openai_realtime_api_key`, `speech_api_key`). Upstream credentials file is `~/.config/deskdive/env` with strict owner-only ACL, so do not hand-write it on Windows. Launch: `deskdive --config <toml> ui` / `run` (new console on Windows) / `daemon start`.
- `app.rs` + `main.rs` (egui): 3-step wizard with background thread + mpsc channel for key validation/fetch; password field; error display; explicit live source/model picker (OpenCode live, Gemini Live, OpenAI Realtime/custom endpoint, Local compatible realtime, Local STT, None); review screen with Save/Launch buttons.

## Transcription fix + local live transcription implemented (2026-12-19)

- Upstream patch `src/models/wire/realtime.rs`: `OpenAiRealtime::encode` now returns empty frames for `Outbound::Respond` when `transcription.is_some()`. Server VAD `speech_stopped` no longer sends `response.create` in transcription sessions; WhisperLiveKit rejects that event with `unsupported_event`, which DeskDive treated as fatal.
- Tests in `tests/realtime_suite.rs`: `standalone_realtime_speech_streams_server_vad_without_creating_a_model_response` (mock peer asserts no frame after `speech_stopped`, checks partials/final/close) and ignored `real_whisperlivekit_speech_streams_partials_and_final` (real WLK via `WLK_PCM`, `WLK_ENDPOINT` default `ws://127.0.0.1:8000/v1`, exact generated speech-route config shape).
- Launcher: new `LiveKind::LocalLiveTranscription` / `LiveSource::LocalLiveTranscription` option ("Local live transcription (WebSocket)") writes `[providers.speech] kind = "openai-realtime"`, ws/wss endpoint (default hint `ws://127.0.0.1:8000/v1`), required model (e.g. `whisper-1`), optional key stored as `speech_api_key`, into `deskdive.toml` with `routing.speech = "speech"`, `routing.brain = "opencode_desktop"`. No separate `deskdive-live.toml`. Tests added in `config.rs` and `tests/deskdive_compat.rs` (both keyless/keyed configs accepted by `deskdive config show`).
- Real WLK validation (2026-12-19): installed WLK from `git+https://github.com/QuentinFuxa/WhisperLiveKit.git` (main commit `22e14b3`; OpenAI Realtime `/v1/realtime` endpoint is not in PyPI 0.2.28) into a temp venv; ran `wlk serve --backend faster-whisper --backend-policy localagreement --model base --lan en --host 127.0.0.1 --port 8000 --session-idle-timeout 0` with `CUDA_VISIBLE_DEVICES=-1` (ctranslate2 auto-selected CUDA and failed on missing `cublas64_12.dll`; CPU used, GPU latency not benchmarked). Fed a 9.7 s SAPI TTS sample (16 kHz mono PCM) through DeskDive's real speech client; received `SpeechStarted, Partial, Final, SpeechEnded` for three utterances (e.g. `Partial("Hello world.")`, `Final("Hello world.")`), test passed in ~17 s.
- Idle timeout check: WLK's default 60 s (tested with 3 s) idle timeout counts client events, not WebSocket pings; it sent `error` (`session_idle_timeout`) and closed 1001 at 3.0 s despite pings. With `--session-idle-timeout 0` the session stayed open (6 s probe). Documented in `opencode/README.md` and in the launcher UI note; make sure WLK is started with `--session-idle-timeout 0`.
- `opencode/LOCAL_SPEECH_INPUT_RESEARCH.md` §9 records the implementation status and validation results.

## Launcher-managed local WhisperLiveKit server implemented (2026-12-19)

- `opencode/launcher/src/local_server.rs`: validated `LocalServerSettings` with defaults (`faster-whisper`, `localagreement`, `base`, `en`, `127.0.0.1`, `8000`), `LocalServerProgram` (`wlk` executable or Python `-m whisperlivekit`), derived endpoint (`ws://host:port/v1`) and health URL (`http://host:port/health`), managed args always ending with `--session-idle-timeout 0` (extra args cannot override managed flags; secret-looking env names rejected), additive `[local_server]` state in `~/.config/deskdive-opencode/onboarding.toml` (no secrets), discovery order `WLK_BIN` → `WLK_PYTHON` → saved path → `wlk` on `PATH` → `VIRTUAL_ENV` → common venv roots (incl. `%TEMP%\opencode\wlk-venv`), bounded health probe, and `LocalServerManager` managed/external lifecycle (`start` reuses a healthy external server and never stops it; `stop`/`Drop` stop only the managed process tree; cancellation token for shutdown; logs at `~/.config/deskdive-opencode/logs/wlk.log`, truncated on each managed start).
- `opencode/launcher/src/app.rs`: step 2 **Local WhisperLiveKit server** panel — program type/path, Python prefix args, **Auto-detect**, backend/policy/model/language/host/port, extra args, env overrides, derived URLs, status (`Not configured`/`Stopped`/`Starting`/`Running`/`Failed`), last error, command preview, log tail, **Test**/**Start**/**Stop**/**Refresh log**; saved settings restore at startup; the endpoint field follows server host/port and must match the derived server endpoint.
- `opencode/launcher/src/save.rs` (+ `config.rs` state serialization): **Save only** persists without starting; **Console UI** / **Agent session** ensure a healthy server (external reuse or managed start), skip launch with inline error on failure, monitor the interactive DeskDive child and stop managed WLK when it exits; **Daemon start** ensures the server, starts the daemon, and leaves managed WLK detached after launcher exit (Stop still works while the launcher is open; failed daemon launch does not detach); external servers are never stopped/detached.
- Ignored integration test `opencode/launcher/tests/real_wlk_managed_lifecycle.rs` (`real_wlk_managed_lifecycle`): discovers WLK (`WLK_BIN` or auto-detect), picks a free loopback port (skips cleanly if already in use), starts managed WLK with `CUDA_VISIBLE_DEVICES=-1` unless `WLK_ALLOW_CUDA=1`, asserts health/`Running (managed)`/log path, stops it, and verifies PID, health endpoint, and port are gone. Uses a temp log directory so the real log is untouched.
- Verification (2026-12-19) from `opencode/launcher` with `CARGO_TARGET_DIR` on C: `cargo test` passed (64 unit tests, 1 ignored; integration tests compile with real-env tests ignored), `cargo clippy --all-targets -- -D warnings` clean, `cargo fmt --all -- --check` clean. Ignored lifecycle test against `%LOCALAPPDATA%\Temp\opencode\wlk-venv\Scripts\wlk.exe` passed in ~13 s (~11 s startup on CPU, healthy `HTTP 200 status=ok ready=true backend=faster-whisper`, stop, process/port gone), and also passed via auto-discovery without `WLK_BIN`. Root real WLK speech test `real_whisperlivekit_speech_streams_partials_and_final` re-verified the same day against WLK started manually on `127.0.0.1:8000` (`CUDA_VISIBLE_DEVICES=-1`, `--session-idle-timeout 0`, `WLK_PCM=%LOCALAPPDATA%\Temp\opencode\wlk-sample-16k.pcm`): passed in ~17 s; WLK stopped afterwards.
- Docs: `opencode/README.md` documents one-time WLK install from git main, auto-detect/path entry, the launcher panel workflow, automatic `--session-idle-timeout 0`, Save/launch and daemon-detach behavior, log location, troubleshooting (CUDA DLLs, git-main install, port conflicts), and how to run the ignored lifecycle test; `opencode/LOCAL_SPEECH_INPUT_RESEARCH.md` §9 updated.
- Not done: Block 6 owner desktop click-through; GPU latency/quality benchmarking; launcher does not install WLK and does not manage whisper.cpp/Ollama (only the configured WLK/Python command).

## Next steps

1. **Block 6 (owner desktop click-through) for `opencode/plans/local-live-transcription-ui.md`:** Blocks 1–5 are implemented and verified; the owner still needs to click through the new launcher UI on the desktop (auto-detect/path entry, Test/Start/Stop, status/logs, Save & launch and daemon-detach behavior) before the plan can be finalized. Owner pre-plan answers (resolved): auto-manage WLK process; auto-detect + path picker, no built-in installer or whisper.cpp; launcher-only control.
2. Follow-up fork patch (separate): implement `openai-live` wire adapter for `gpt-live-1.1` OR STT+TTS pipeline for local/external voice; update `deskdive-live.toml` generation and enable OpenCode live launch once supported.
3. Optional UX: the full GUI has still not been clicked through interactively in a headless session; launch logic is verified through the shared `save`/`deskdive::launch` code path (daemon start/status/stop), the ignored real WLK lifecycle test, and unit tests. Block 6 covers click-through of the new managed local server UI and the rest of the launcher.
4. Optional: consider OpenCode-hosted STT (`openai-transcribe` models) as an additional source if tested with DeskDive's transcription client. Remember OpenCode realtime/speech/TTS bill Console balance, not Go allowance.
5. Optional: make transcription sessions resilient to peer application-level idle timeouts (send an allowed no-op event on heartbeat) so WLK works without `--session-idle-timeout 0`. Research notes: `opencode/LOCAL_SPEECH_INPUT_RESEARCH.md`.

## Copy-paste prompt for fresh session

> Continue work on `D:\Repositories\desk-dive-opencode` (GitHub fork `zagart/desk-dive-opencode` of `lymvista/DeskDive`). Read `opencode/HANDOVER.md` first; it records the agreed direction, verified OpenCode API facts, and current state. Current branch is `opencode`; launcher MVP, the local live transcription (WhisperLiveKit) wire fix + launcher option, and the launcher-managed WLK server (Blocks 1–5 of `opencode/plans/local-live-transcription-ui.md`) are implemented and verified (see `opencode/README.md` for WLK setup, launcher workflow, troubleshooting, and tests). **Next: Block 6 owner desktop click-through of the new launcher UI** (auto-detect/path entry, Test/Start/Stop, status/logs, Save & launch and daemon-detach behavior), then finalize the plan; optional follow-ups are listed in `opencode/HANDOVER.md`. Keep the fork additive/minimal against upstream (upstream files touched: `src/models/brain/transport.rs`, `src/models/wire/realtime.rs`, `tests/realtime_suite.rs`), commit and push on `opencode`. Do not carry the older prototype changes from `D:\Repositories\deskdive-app`.
