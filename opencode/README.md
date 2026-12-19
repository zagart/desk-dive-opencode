# DeskDive + OpenCode fork

This branch (`opencode`) is an additive fork of [`lymvista/DeskDive`](https://github.com/lymvista/DeskDive) that adds a small standalone onboarding launcher for OpenCode users:

- **`opencode/launcher/`**: a Rust + egui/eframe desktop wizard that validates an OpenCode API key, chooses an OpenCode desktop model and an explicit live-talk source/model, then saves DeskDive config + credentials through the DeskDive CLI and launches DeskDive.
- **Isolated upstream patches**:
  - `src/models/brain/transport.rs`: requests to `https://opencode.ai/inference/...` and `/zen/...` send `x-opencode-session: deskdive-<uuid>` and `User-Agent: deskdive-opencode/<version>`, which OpenCode Go requires for routing/prompt caching. Unit test: `opencode_inference_endpoints_send_a_session_id_and_client_user_agent`.
  - `src/models/wire/realtime.rs`: OpenAI Realtime transcription sessions no longer emit `response.create` when server VAD stops speech. Peers such as WhisperLiveKit reject that event as `unsupported_event` and DeskDive treats the resulting error as fatal. Tests in `tests/realtime_suite.rs`: `standalone_realtime_speech_streams_server_vad_without_creating_a_model_response` (mock peer) and the ignored `real_whisperlivekit_speech_streams_partials_and_final` (real WhisperLiveKit).

Everything else stays under `opencode/`; upstream root files touched are `src/models/brain/transport.rs`, `src/models/wire/realtime.rs`, and `tests/realtime_suite.rs`.

## Branch model and upstream sync

- `main` mirrors `upstream/main`; never commit fork work there.
- `opencode` contains the fork work.
- Remotes: `origin` = `https://github.com/zagart/desk-dive-opencode.git`, `upstream` = `https://github.com/lymvista/DeskDive.git`.

Sync with upstream:

```sh
git fetch upstream
git switch main
git merge --ff-only upstream/main
git switch opencode
git rebase main
```

The launcher is its own Cargo project (`[workspace]` in `opencode/launcher/Cargo.toml`) so it does not change the upstream workspace or lockfile.

## Launcher

### Requirements and build

- Rust **1.95+** (eframe/egui 0.38.1 requires it; verified with Rust 1.97.1)
- Windows, Linux, or macOS desktop with a windowing environment
- A built DeskDive binary that supports the v1 config format (`deskdive` from this fork or upstream v0.4+)

```sh
cd opencode/launcher
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all -- --check
cargo build --release --locked
```

The binary is `opencode/launcher/target/release/deskdive-opencode-launcher` (`.exe` on Windows). In release on Windows it uses the GUI subsystem (no extra console window).

On Windows you can also double-click **`opencode\launcher\launch.bat`** (or run it from `cmd`). It:

- uses `CARGO_TARGET_DIR` when set, otherwise `opencode\launcher\target`;
- builds the release launcher automatically on first run (with `--locked`) and opens the GUI;
- if `DESKDIVE_BIN` is not already set, points it at this fork's built `target\release\deskdive.exe`, then `target\debug\deskdive.exe`, then `%LOCALAPPDATA%\DeskDive\bin\deskdive.exe` if present.

Set `DESKDIVE_BIN` before running the `.bat` (or the GUI) to override the DeskDive binary. If the release build needs a different drive, set `CARGO_TARGET_DIR` first (for example `set CARGO_TARGET_DIR=D:\build\launcher-target`), then run `launch.bat`.

DeskDive lookup order in the GUI itself:

1. `DESKDIVE_BIN` environment variable (must point to a file)
2. `deskdive(.exe)` next to the launcher executable
3. `deskdive(.exe)` on `PATH`

The screen 3 review shows the detected binary and has a **Re-scan binary** button.

### Wizard steps

1. **OpenCode API key** — password field (optionally load from `~/.local/share/opencode/auth.json`, which is where the OpenCode CLI stores its login key). The key is validated against `https://opencode.ai/console/api/v1/models`; validation starts automatically after a short pause or via **Validate key** / Enter. The key is never written into TOML and errors never echo it.
   - The catalog is parsed into two filters:
     - **Desktop candidates**: `type == "chat"`, image input, `chat-completions` API (or `recommended_api == "chat-completions"`), provider `opencode-go` or `opencode`. `opencode-go/deepseek-v4.1-flash` is recommended when present.
     - **OpenCode live candidates**: `type == "realtime"` (`gpt-live-1.1` currently).
2. **Desktop model + explicit live talk** — pick a desktop model from the catalog; then choose one live-talk source. **No live source is preselected**; the screen will not continue until you pick one, including *None*.
   - **None** — speech disabled; text/desktop only.
   - **OpenCode live** — pick a hosted realtime model from the catalog (`gpt-live-1.1`). Billed from **Console balance**, not the Go allowance.
   - **External Gemini Live** — model is required (hint `gemini-4-live`), endpoint defaults to `wss://generativelanguage.googleapis.com`, requires a Gemini API key.
   - **External OpenAI Realtime** — model is required (hint `gpt-realtime`), endpoint defaults to `wss://api.openai.com/v1/realtime`, requires an OpenAI API key.
   - **Local compatible realtime** — required model + ws/wss endpoint (hint `ws://127.0.0.1:8000/v1/realtime`), optional API key.
   - **Local compatible STT** — required model + http/https endpoint (hint `http://127.0.0.1:8080/v1`, `whisper-1` style), optional API key. Voice input feeds the OpenCode desktop model; there are no spoken replies upstream.
   - **Local live transcription (WebSocket)** — speech-only OpenAI Realtime-compatible transcription server (for example WhisperLiveKit). Required model + ws/wss endpoint (hint `ws://127.0.0.1:8000/v1`), optional API key. Streaming partials feed the OpenCode desktop model through the desktop speech route; there are no spoken replies upstream.
3. **Review, save and launch** — shows the exact selection, endpoints, config/state paths, credential names (never values), and launch target:
   - Open DeskDive console (`ui`) with the desktop config
   - Start agent session (`run`) with the desktop config (uses local STT if selected)
   - Start live talk session (`run`) with the live config (enabled only for Gemini Live, OpenAI Realtime, local compatible realtime)
   - Start resident daemon (`daemon start`) with the desktop config
   - Save only

   **Save & launch** (or **Save configuration** for Save only) stores credentials via `deskdive credential set <name> --stdin`, writes configs/state atomically, and launches in a background thread. Saves are idempotent: unchanged files are not backed up/rewritten.

### Files and credentials written

- `~/.config/deskdive/deskdive.toml` — desktop config:
  - `[providers.opencode_desktop]` `kind = "openai-compat"`, endpoint `https://opencode.ai/inference/go/openai/v1` for `opencode-go` models or `https://opencode.ai/inference/openai/v1` for `opencode` Console models, explicit model, `credential_name = "opencode_api_key"`, `api_key_env = "OPENCODE_API_KEY"`.
  - `[routing]` `brain = "opencode_desktop"`, `decide = "local"`, `motor = "direct"`, `verify = "os"`, and `speech = "disabled"`, `speech = "speech"` for local STT (`[providers.speech]` `kind = "openai-transcribe"` with explicit model/endpoint and optional `credential_name = "speech_api_key"`), or `speech = "speech"` for local live transcription (`[providers.speech]` `kind = "openai-realtime"` with ws/wss endpoint, explicit model, and optional `credential_name = "speech_api_key"`).
- `~/.config/deskdive/deskdive-live.toml` — separate realtime config for Gemini Live / OpenAI Realtime / local compatible realtime (`[providers.live]`, `routing.speech = "passthrough"`, `routing.brain = "live"`). For OpenCode live it saves the intended `kind = "openai-live"`, endpoint `https://opencode.ai/inference/openai/v1`, model, and `credential_name = "opencode_api_key"`; see limitations below.
- `~/.config/deskdive-opencode/onboarding.toml` — launcher state (choices, endpoints, paths, launch-supported flag); **no secrets**.
- Credentials (via DeskDive CLI, stored in DeskDive's owner-only `~/.config/deskdive/env`):
  - `opencode_api_key`
  - `gemini_api_key`
  - `openai_realtime_api_key`
  - `live_api_key` (optional local realtime key)
  - `speech_api_key` (optional local STT key)

Existing files are backed up as `<file>.bak-<epoch-millis>` before a differing write, and config writes use a temp file + atomic rename. When **None** or **Local STT** is selected, a stale `deskdive-live.toml` previously generated by the launcher (identified by its generated header) is backed up and removed; a non-launcher live config is left untouched and reported. Environment overrides (`OPENCODE_API_KEY`, `GEMINI_API_KEY`, `OPENAI_API_KEY`) take precedence over stored credentials, matching DeskDive's normal resolution order.

Exit codes from `deskdive` are shown inline; failures never print secret values (captured CLI output is redacted before display).

### Live-talk matrix and limitations

| Live-talk choice | Config written | DeskDive routing | Live launch | Notes |
| --- | --- | --- | --- | --- |
| None | `deskdive.toml` | `speech = "disabled"` | n/a | Text/desktop only |
| OpenCode live | `deskdive-live.toml` `kind = "openai-live"` | `speech = "passthrough"`, `brain = "live"` | **Disabled** until the fork adds an `openai-live` wire adapter | `gpt-live-1.1` uses OpenAI's newer **Live API** (`/v1/live/sessions`), not OpenAI Realtime (`/v1/realtime`). Saved config is forward-looking. Billed from **Console balance** (`$0.05/min` active at time of research), not Go allowance. |
| External Gemini Live | `deskdive-live.toml` `kind = "gemini-live"` | `speech = "passthrough"`, `brain = "live"` | Yes (`run`) | Default endpoint `wss://generativelanguage.googleapis.com`; explicit model (hint `gemini-4-live`). Billed by Google. |
| External OpenAI Realtime | `deskdive-live.toml` `kind = "openai-realtime"` | `speech = "passthrough"`, `brain = "live"` | Yes (`run`) | Default endpoint `wss://api.openai.com/v1/realtime`; explicit model required. Billed by OpenAI. |
| Local compatible realtime | `deskdive-live.toml` `kind = "openai-realtime"` | `speech = "passthrough"`, `brain = "live"` | Yes (`run`) | Custom ws/wss endpoint + explicit model; optional key. |
| Local compatible STT | `deskdive.toml` `[providers.speech] kind = "openai-transcribe"` | `speech = "speech"`, `brain = "opencode_desktop"` | n/a; use `run`/`ui` with desktop config | Voice input only; upstream DeskDive has no TTS output role for chat models, so replies are text/desktop actions. |
| Local live transcription (WebSocket) | `deskdive.toml` `[providers.speech] kind = "openai-realtime"` | `speech = "speech"`, `brain = "opencode_desktop"` | n/a; use `run`/`ui` with desktop config | Streaming partials from a speech-only OpenAI Realtime-compatible transcription server (e.g. WhisperLiveKit). Voice input only; no TTS replies. |

Pricing/billing notes:

- OpenCode **Go** (`opencode-go`) currently exposes only `deepseek-v4.1-flash` (chat, text+image input). Go endpoint `https://opencode.ai/inference/go/openai/v1` requires `x-opencode-session` and asks clients to send a custom User-Agent; the fork's transport patch adds both. Requests bill the Go allowance (`go-plus`).
- OpenCode **Console** (`opencode`) models use `https://opencode.ai/inference/openai/v1` and bill the **Console balance**. The same session header/User-Agent is sent there by the patch; verified responses still report `billing_source = "balance"` (session header only adds routing/caching affinity).
- OpenCode-hosted **realtime, transcription, speech/TTS, image, video, and embedding** models are billed from **Console balance**, not the Go allowance. OpenCode live is expected to be expensive compared with external/local voice; local STT is the simplest supported voice-input path today.
- Desktop picker restricts to chat models with image input and `chat-completions` support (native protocol or `recommended_api`). Console's translation of other APIs (`messages`, `responses`, `generate-content`) is not enabled for the desktop model in this MVP.

### Local live transcription with WhisperLiveKit

Verified on 2026-12-19 against WhisperLiveKit `main` (commit `22e14b3`): the OpenAI Realtime-compatible `/v1/realtime` transcription endpoint was added after PyPI 0.2.28, so install from git main until a newer release ships it:

```sh
pip install "git+https://github.com/QuentinFuxa/WhisperLiveKit.git"
wlk serve --backend faster-whisper --backend-policy localagreement --model base --lan en --host 127.0.0.1 --port 8000 --session-idle-timeout 0
```

- In the launcher choose **Local live transcription (WebSocket)**, model `whisper-1` (any label; WLK ignores it and uses its configured backend), endpoint `ws://127.0.0.1:8000/v1`, no API key unless you pass `--api-token`.
- **Always pass `--session-idle-timeout 0`** (or a value longer than any silent pause). WLK closes a session after 60 s without a *client event* by default, sending `error` (`session_idle_timeout`) and close 1001; DeskDive's 20 s WebSocket protocol ping does not reset that timer, and DeskDive treats the error as fatal. Verified with a 3 s timeout: WLK closed at 3.0 s despite pings; with `0` the session stayed open.
- `--backend-policy localagreement` is needed to use faster-whisper directly; WLK's default `simulstreaming` policy uses its bundled Whisper/PyTorch backend. On a machine without CUDA runtime DLLs, ctranslate2 may auto-select CUDA and fail on `cublas64_12.dll`; set `CUDA_VISIBLE_DEVICES=-1` to force CPU (used for the protocol verification; GPU latency was not benchmarked).
- The fork patch suppresses `response.create` on server VAD stop for transcription sessions; WLK rejects any event other than append/commit/clear/session.update with `unsupported_event`. Server VAD boundaries arrive as `SpeechStarted` / `Partial` / `Final` / `SpeechEnded` events in DeskDive.

### Tests and verification

Unit tests cover catalog parsing/filtering and recommendation order, TOML generation for every source, credential redaction, launcher state (no secrets), atomic writes/backups, and DeskDive CLI argument construction:

```sh
cd opencode/launcher
cargo test
```

Real WhisperLiveKit streaming test (requires a running WLK server and a 16 kHz mono signed 16-bit PCM sample):

```sh
WLK_PCM=/path/to/sample-16k.pcm cargo test --locked --test realtime_suite real_whisperlivekit -- --ignored --nocapture
```

Ignored tests that use the real environment:

```sh
# Real OpenCode key from ~/.local/share/opencode/auth.json; no key is printed
cargo test real_key_catalog_smoke -- --ignored

# Requires DESKDIVE_BIN pointing to a built deskdive executable
DESKDIVE_BIN=/path/to/deskdive cargo test --test deskdive_compat -- --ignored
DESKDIVE_BIN=/path/to/deskdive cargo test --test real_key_smoke -- --ignored

# End-to-end in an isolated HOME/USERPROFILE (copy auth.json there first, set
# DESKDIVE_VERIFY_HOME to that directory and DESKDIVE_BIN): saves config +
# credential via the DeskDive CLI, validates config show/credential list,
# launches daemon start, checks status, stops it
DESKDIVE_BIN=/path/to/deskdive cargo test --test isolated_full_flow -- --ignored
```

`isolated_full_flow` refuses to run unless `paths::home_dir()` equals `DESKDIVE_VERIFY_HOME`, so it cannot overwrite a real profile. On Windows it also requires that no other DeskDive daemon is holding the per-user IPC pipe. Verified during development against the real OpenCode key in an isolated profile using the fork's built binary (catalog fetch, Go desktop config, credential storage via `deskdive credential set --stdin`, `config show`, `daemon start`/status/stop, and real Go/Console inference calls reporting `go-plus` / `balance`).

## Follow-ups

- **Next session plan:** [plans/local-live-transcription-ui.md](plans/local-live-transcription-ui.md) — make WhisperLiveKit server management part of the launcher UI (auto-manage process start/health/stop, auto-detect + path picker, status/logs, launcher-only).
- Local live speech input research notes: [LOCAL_SPEECH_INPUT_RESEARCH.md](LOCAL_SPEECH_INPUT_RESEARCH.md) (local STT options, hardware fit, integration gaps). Option B (WhisperLiveKit realtime transcription) is implemented and validated; see "Local live transcription with WhisperLiveKit" above.
- Add an **`openai-live` wire adapter** for OpenCode live (`gpt-live-1.1`; `https://opencode.ai/inference/openai/v1`, Live API session protocol) or an explicit STT+TTS pipeline, then mark OpenCode live launch supported in the launcher and update `deskdive-live.toml` generation/tests.
- Consider additional voice sources (e.g. OpenCode-hosted STT models via `openai-transcribe`) once tested against DeskDive's transcription client.
- Optional: make transcription sessions resilient to a peer's application-level idle timeout (e.g. send an allowed no-op event on heartbeat) so WhisperLiveKit works without `--session-idle-timeout 0`; and consider a launcher-managed local server/health check.
- Keep upstream changes additive and minimal; upstream files touched are `src/models/brain/transport.rs`, `src/models/wire/realtime.rs`, and `tests/realtime_suite.rs`.
