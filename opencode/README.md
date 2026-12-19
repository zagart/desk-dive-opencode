# DeskDive + OpenCode fork

> **New here? Start with [START_HERE.md](START_HERE.md)** — a click-only Windows guide to trying this fork from GitHub (no commands to type). Everything below is the detailed technical reference.

This branch (`opencode`) is an additive fork of [`lymvista/DeskDive`](https://github.com/lymvista/DeskDive) that adds a small standalone onboarding launcher for OpenCode users:

- **`opencode/launcher/`**: a Rust + egui/eframe desktop wizard that validates an OpenCode API key, chooses an OpenCode desktop model and an explicit live-talk source/model, selects and test-monitors a microphone, then saves DeskDive config + credentials through the DeskDive CLI and launches DeskDive.
- **Isolated upstream patches**:
  - `src/models/brain/transport.rs`: requests to `https://opencode.ai/inference/...` and `/zen/...` send `x-opencode-session: deskdive-<uuid>` and `User-Agent: deskdive-opencode/<version>`, which OpenCode Go requires for routing/prompt caching. Unit test: `opencode_inference_endpoints_send_a_session_id_and_client_user_agent`.
  - `src/models/wire/realtime.rs`: OpenAI Realtime transcription sessions no longer emit `response.create` when server VAD stops speech. Peers such as WhisperLiveKit reject that event as `unsupported_event` and DeskDive treats the resulting error as fatal. Tests in `tests/realtime_suite.rs`: `standalone_realtime_speech_streams_server_vad_without_creating_a_model_response` (mock peer) and the ignored `real_whisperlivekit_speech_streams_partials_and_final` (real WhisperLiveKit).
  - `src/audio/native.rs` (committed as `cc3f079`): compiled only for `macos`/`windows` (`src/audio/mod.rs`); optional `DESKDIVE_INPUT_DEVICE` environment variable selects an input device by trimmed, exact, case-insensitive name; unset/blank uses the system default; a missing named device returns `Configured input device not found: <name>. Available input devices: ...`. Unit tests cover trimmed/case-insensitive/Unicode matching, missing names, and Xrun/device-loss error handling. Linux uses `src/audio/linux.rs` (external `arecord`/`aplay`) and does not implement `DESKDIVE_INPUT_DEVICE`.

Everything else stays under `opencode/`; upstream root files touched are `src/models/brain/transport.rs`, `src/models/wire/realtime.rs`, `src/audio/native.rs`, and `tests/realtime_suite.rs`.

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

- **Windows 10/11 is the only tested and supported platform for this fork's launcher and `.bat` helpers.** Linux and macOS are untested/unsupported for this fork: there are no `.bat` helpers for them, the launcher build/run has not been verified there, and DeskDive's Linux audio backend uses external `arecord`/`aplay` and ignores `DESKDIVE_INPUT_DEVICE` (see "Microphone selection and live input-level test").
- **A paid OpenCode key is required**: an OpenCode API key on a workspace with an active OpenCode Go subscription or prepaid Console balance. OpenCode's free-tier chat models are restricted to the OpenCode client and return HTTP 403 to other harnesses even with a Console API key; the authenticated Console catalog the launcher uses lists no free models.
- Rust **1.95+** (eframe/egui 0.38.1 requires it; verified with Rust 1.97.1)
- A built DeskDive binary that supports the v1 config format (`deskdive` from this fork or upstream v0.4+); on Windows use `build-deskdive.bat` to build this fork's binary (see below)
- The launcher uses `cpal = "0.18.2"` (same version as DeskDive) for microphone selection and the live level test. On Windows it needs no extra audio packages. The dependency still resolves cpal's platform host on other systems (on Linux, cpal's ALSA host needs ALSA development headers, `alsa.pc`, at build time), but Linux/macOS builds are untested/unsupported for this fork.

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
- creates a Desktop shortcut if missing on each launch (a deleted shortcut is recreated; via `install-desktop-shortcut.ps1`, relative to the script);
- if `DESKDIVE_BIN` is not already set, points it at this fork's built `target\release\deskdive.exe`, then `target\debug\deskdive.exe`, then `%LOCALAPPDATA%\DeskDive\bin\deskdive.exe` if present.

On Windows, build this fork's DeskDive release binary by double-clicking **`opencode\launcher\build-deskdive.bat`** (or run it from `cmd`). It resolves the repo root relative to its own folder (`opencode\launcher\..\..`), checks `cargo` (printing a clear message and <https://rustup.rs> when missing), runs `cargo build --release --locked --bin deskdive` from the repo root, verifies `target\release\deskdive.exe`, prints the next step (double-click `launch.bat`), and exits non-zero with a clear message on failure (preserving Cargo's exit code when the build fails). It pauses at the end for double-click/`cmd /c` use unless `--no-pause` is passed; when invoked from an already-open `cmd` window it exits without pausing. `--help` prints usage, and unknown arguments exit `1`. Build it before `launch.bat` so the launcher picks the fork-built `target\release\deskdive.exe` ahead of any installed upstream binary. The fork has no GitHub Releases yet; upstream DeskDive v0.4.0 release assets exist, but they do not contain this fork's OpenCode transport, realtime-transcription, or assistant microphone-selection patches, so the fork-built `target\release\deskdive.exe` is the correct binary.

Set `DESKDIVE_BIN` before running the `.bat` (or the GUI) to override the DeskDive binary. If the release build needs a different drive, set `CARGO_TARGET_DIR` first (for example `set CARGO_TARGET_DIR=D:\build\launcher-target`), then run `launch.bat`.

To create a Desktop shortcut without hardcoding paths, run `powershell -ExecutionPolicy Bypass -File opencode\launcher\install-desktop-shortcut.ps1`; it resolves `opencode\launcher\launch.bat` relative to the script.

On Windows, the optional WLK bootstrap `opencode\launcher\install-wlk.bat` installs WhisperLiveKit from git main into the auto-detected default venv when missing; see "One-time WLK install" below.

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
2. **Desktop model + explicit live talk** — pick a desktop model from the catalog; then choose one live-talk source. Saved selections (desktop provider/model and live source/model/endpoint) are restored from launcher state on startup and applied when the catalog validates; API keys are never stored, so key fields stay empty. On a fresh profile nothing is preselected and the screen will not continue until you pick one, including *None*.
   - **None** — speech disabled; text/desktop only.
   - **OpenCode live** — pick a hosted realtime model from the catalog (`gpt-live-1.1`). Billed from **Console balance**, not the Go allowance.
   - **External Gemini Live** — model is required (hint `gemini-4-live`), endpoint defaults to `wss://generativelanguage.googleapis.com`, requires a Gemini API key.
   - **External OpenAI Realtime** — model is required (hint `gpt-realtime`), endpoint defaults to `wss://api.openai.com/v1/realtime`, requires an OpenAI API key.
   - **Local compatible realtime** — required model + ws/wss endpoint (hint `ws://127.0.0.1:8000/v1/realtime`), optional API key.
   - **Local compatible STT** — required model + http/https endpoint (hint `http://127.0.0.1:8080/v1`, `whisper-1` style), optional API key. Voice input feeds the OpenCode desktop model; there are no spoken replies upstream.
   - **Local live transcription (WebSocket)** — speech-only OpenAI Realtime-compatible transcription server (for example WhisperLiveKit). Required model + ws/wss endpoint (hint `ws://127.0.0.1:8000/v1`), optional API key. Streaming partials feed the OpenCode desktop model through the desktop speech route; there are no spoken replies upstream. The **Local WhisperLiveKit server** panel below it can auto-detect, test, start, and stop a WLK process for that endpoint; see "Local live transcription with WhisperLiveKit".
   - **Microphone** — shown whenever a live source other than **None** is selected (including Local STT and Local live transcription). Pick **System default** (shows the resolved default input device name when available) or a named input device (with **Refresh**), optionally **Start test** / **Stop test** for a live RMS/peak dBFS level meter and status, and see device/stream errors inline. A named choice is persisted as `[audio] input_device` in launcher state (no secrets) and passed to DeskDive launches via `DESKDIVE_INPUT_DEVICE`; see "Microphone selection and live input-level test". DeskDive honors `DESKDIVE_INPUT_DEVICE` only in its native Windows/macOS audio backend; the Linux `arecord`/`aplay` backend ignores it.
3. **Review, save and launch** — shows the exact selection, endpoints, config/state paths, credential names (never values), input device, and launch target:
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
- `~/.config/deskdive-opencode/onboarding.toml` — launcher state (saved desktop selection, live source/model/endpoint, endpoints, paths, launch-supported flag, optional `[local_server]` WLK settings, and optional `[audio] input_device = "<name>"`); **no secrets**. Saved selections and a named microphone are restored when the launcher starts (API keys are not stored). With System default selected the `[audio]` table is omitted. Managed WLK logs go to `~/.config/deskdive-opencode/logs/wlk.log`.
- Credentials (via DeskDive CLI, stored in DeskDive's owner-only `~/.config/deskdive/env`):
  - `opencode_api_key`
  - `gemini_api_key`
  - `openai_realtime_api_key`
  - `live_api_key` (optional local realtime key)
  - `speech_api_key` (optional local STT key)

Existing files are backed up as `<file>.bak-<epoch-millis>` before a differing write, and config writes use a temp file + atomic rename. When **None**, **Local STT**, or **Local live transcription** is selected, a stale `deskdive-live.toml` previously generated by the launcher (identified by its generated header) is backed up and removed; a non-launcher live config is left untouched and reported. Environment overrides (`OPENCODE_API_KEY`, `GEMINI_API_KEY`, `OPENAI_API_KEY`) take precedence over stored credentials, matching DeskDive's normal resolution order.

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

- **OpenCode's free-tier chat models cannot be used with DeskDive or the launcher:** they are restricted to the OpenCode client and other harnesses receive HTTP 403 even with a Console API key (per OpenCode Console harness docs); the authenticated Console catalog (`/console/api/v1/models`) lists only paid Go/Console models, with no free/zero-price entries. A paid OpenCode Go subscription (e.g. $10/month) or prepaid Console balance is required.
- OpenCode **Go** (`opencode-go`) currently exposes only `deepseek-v4.1-flash` (chat, text+image input). Go endpoint `https://opencode.ai/inference/go/openai/v1` requires `x-opencode-session` and asks clients to send a custom User-Agent; the fork's transport patch adds both. Requests bill the Go allowance (`go-plus`).
- OpenCode **Console** (`opencode`) models use `https://opencode.ai/inference/openai/v1` and bill the **Console balance**. The same session header/User-Agent is sent there by the patch; verified responses still report `billing_source = "balance"` (session header only adds routing/caching affinity).
- OpenCode-hosted **realtime, transcription, speech/TTS, image, video, and embedding** models are billed from **Console balance**, not the Go allowance. OpenCode live is expected to be expensive compared with external/local voice; local STT is the simplest supported voice-input path today.
- Desktop picker restricts to chat models with image input and `chat-completions` support (native protocol or `recommended_api`). Console's translation of other APIs (`messages`, `responses`, `generate-content`) is not enabled for the desktop model in this MVP.

### Microphone selection and live input-level test

The launcher's Step 2 **Microphone** section appears whenever a live source other than **None** is selected. It lets you choose the input device used by DeskDive and verify that voice input is actually reaching the microphone.

**Platform note:** the launcher and `.bat` helpers are tested/supported on Windows 10/11 only; Linux/macOS are untested/unsupported for this fork. `DESKDIVE_INPUT_DEVICE` is implemented only in DeskDive's native audio backend (`src/audio/native.rs`, compiled for `macos`/`windows`; see `src/audio/mod.rs`). On Linux, `LinuxAudio` (`src/audio/linux.rs`) captures and plays through external `arecord`/`aplay` processes and does not read `DESKDIVE_INPUT_DEVICE`, so a named device chosen in the launcher has no effect on Linux DeskDive launches.

#### Selector and persisted device

- The first entry is **System default**; when the OS default input device resolves, it is shown as `System default — <resolved device name>`.
- Remaining entries are cpal input devices using the exact trimmed `Device::description().name()` string — the same name-based identifier DeskDive matches for `DESKDIVE_INPUT_DEVICE`. Duplicate names (case-insensitive, trimmed) are collapsed to one entry.
- **Refresh** re-enumerates devices in a background thread; an inline warning flags a saved/selected named device that is no longer in the list.
- Only a named device is persisted, as the additive table in `~/.config/deskdive-opencode/onboarding.toml`:

  ```toml
  [audio]
  input_device = "USB Headset"
  ```

  The table is written by both **Save configuration** (Save only) and **Save & launch**, contains no secrets, and is parsed/restored on the next startup. **System default** is represented by no saved device (the `[audio]` table is omitted); legacy state without `[audio]` also means System default.
- At launch time:
  - named device → `DESKDIVE_INPUT_DEVICE=<name>` is set for interactive launches (`ui`, `run`, live talk) and `daemon start`;
  - System default → `DESKDIVE_INPUT_DEVICE` is removed (`env_remove`), even if the parent environment had it set;
  - **Save only** never launches and only persists the selection.

  DeskDive's native Windows/macOS audio backend is the only implementation that reads `DESKDIVE_INPUT_DEVICE`; the Linux `arecord`/`aplay` backend ignores it. DeskDive trims and matches the value case-insensitively against device names. A missing device fails with `Configured input device not found: <name>. Available input devices: ...` (inline on launch).
- **Daemon start:** the environment variable is passed to a newly started daemon. An already-running daemon keeps its previous input device until it is restarted (stop/restart the daemon, or restart via the launcher).

#### Live input-level test

- **Start test** opens the selected input stream on a background monitor worker (owned by the launcher, communicating over mpsc) so the UI stays responsive; **Stop test** toggles it off. The stream is also stopped when you change the device, leave Step 2 (including choosing None), or close the launcher.
- Captured PCM buffers are mixed down to mono by averaging channels (no resampling). RMS is `20 * log10(max(rms, 1e-6))`, floored at `-120 dBFS`; peak is also converted to dBFS. All common cpal PCM sample formats are handled (`f32`, `f64`, `i8`, `i16`, `i24`, `i32`, `i64`, `u8`, `u16`, `u24`, `u32`, `u64`); DSD formats report an unsupported-format error inline. Transient xruns are ignored; other device/stream errors are shown inline.
- The readout shows RMS and peak in dBFS, a visual bar mapping RMS from `-60..=0 dBFS`, and a status label using these thresholds:

  | Status | Condition | Meaning |
  | --- | --- | --- |
  | **No signal** | peak < -60 dBFS | Muted input, wrong device, or no signal reaching the microphone. |
  | **Quiet** | peak >= -60 dBFS and RMS < -35 dBFS (not clipping) | Signal is present but low; raise OS input level/gain or move closer. |
  | **Good** | RMS >= -35 dBFS (not clipping) | Healthy speaking level at normal distance. |
  | **Clipping** | peak >= -1 dBFS | Input is near full scale; lower OS input level/gain or move back. |

  Thresholds are checked in the order No signal, Clipping, Good, else Quiet.
- Speak normally while testing: RMS should rise into roughly `-35..-10 dBFS` with peaks below `-1 dBFS` and a `Good` status. The test is a quick sanity check, not a calibrated SPL meter.

#### Troubleshooting

- **No devices listed / "Could not enumerate input devices":** confirm the microphone or headset is connected and enabled, allow microphone access (Windows Settings → Privacy & security → Microphone), then press **Refresh**. Windows 10/11 is the only tested/supported platform for this fork; Linux/macOS are untested/unsupported (on Linux, cpal uses the ALSA host and DeskDive's `arecord`/`aplay` backend ignores `DESKDIVE_INPUT_DEVICE`; on macOS the native backend reads it, but the fork is unverified there).
- **Selected device not in the list / launch reports "Configured input device not found":** the named device was unplugged, disabled, or renamed. Choose an available device or **System default** and save again.
- **Test fails to open/start the stream:** the error is shown inline (device busy, permission denied, disconnected, or unsupported sample format). Close other apps using the device exclusively, reconnect it, press **Refresh**, and retry.
- **Status stays `No signal`:** check the hardware mute switch/button, the OS input level, and that the selected device is the one you are speaking into. If using **System default**, changing the OS default device requires **Refresh** to update the resolved name.
- **Status `Quiet` / `Clipping`:** adjust the OS microphone level/gain or speaking distance (target `Good` without clipping).

### Local live transcription with WhisperLiveKit

#### Why WhisperLiveKit and alternatives considered

WhisperLiveKit was chosen because its speech-only OpenAI Realtime-compatible `/v1/realtime` transcription endpoint matches DeskDive's `openai-realtime` speech route (after the `response.create` patch) and streams true partials from a local server. Do not use the launcher's **Local compatible realtime** option for a transcription-only server: that option writes `deskdive-live.toml` with `speech = "passthrough"` and `brain = "live"`, expecting a full-duplex realtime model to act as the brain. Speech-only local input belongs on the desktop config's `speech` route (**Local live transcription (WebSocket)** or **Local compatible STT**).

Other local options evaluated but not wired as defaults:

- **Local compatible STT (`openai-transcribe`)** with **Ollama** or **whisper.cpp server**: simplest, already launcher-supported voice input, but utterance-at-a-time rather than token-streaming. DeskDive's VAD uploads clips after speech pauses (a speculative upload starts at ~250 ms quiet; the final commit is at ~600 ms quiet), so partials appear only if an upload returns before the speaker resumes. whisper.cpp returns one JSON per WAV (no SSE), ignores the model field, and needs `--inference-path /v1/audio/transcriptions` plus `model = "whisper-1"` (which makes DeskDive skip `stream=true`); Ollama needs a recent 0.40.x+ build and an audio-capable model, and can stream SSE per uploaded clip. Fine for command-style input, not continuous captions.
- **Speaches, LocalAI, vLLM**: offer HTTP SSE or realtime transcription, but add Docker/uv/WSL-style setup or use a different Realtime dialect. For example, vLLM emits `transcription.delta`/`.done` without `session.updated`, which DeskDive's realtime wire does not accept.
- **Fork-owned embedded STT (`sherpa-onnx`/ONNX, `whisper-rs`) or a managed sidecar**: viable zero-external-server paths later, but larger scope (FFI/heavy dependencies, model download and licensing, binary size, or process lifecycle).
- **Windows Voice Typing**: types into the focused app only; no DeskDive speech events or agent-session integration.

Model/hardware notes for the 12 GB RTX 3060 research machine: Whisper large-v3-turbo (~1.6–2.2 GB weights, ~99 languages) and Qwen3-ASR 0.6B/1.7B fit comfortably; Voxtral Mini 4B Realtime BF16 asks for ≥16 GB GPU, so it is not a good fit. Vendor latency/accuracy claims were not independently benchmarked on this machine; compare locally before relying on sub-second partials. If wake-word gating is enabled, the local STT endpoint must be loopback (`127.0.0.1`, `::1`, or `localhost`); LAN endpoints are rejected. The launcher's local server panel manages a configured WLK/Python command only; it does not install WLK or manage whisper.cpp/Ollama servers.

#### One-time WLK install

Verified on 2026-12-19 against WhisperLiveKit `main` (commit `22e14b3`): the OpenAI Realtime-compatible `/v1/realtime` transcription endpoint was added after PyPI 0.2.28, so install from git main until a newer release ships it:

```sh
pip install "git+https://github.com/QuentinFuxa/WhisperLiveKit.git"
```

On Windows, an optional bootstrap batch script wraps the isolated venv install:

```bat
opencode\launcher\install-wlk.bat
```

It is additive and only runs when invoked; the launcher GUI itself still does not install WLK. It:

- skips the install (prints the path, exits `0`) when `WLK_BIN` points to an existing file or when the target venv already has `Scripts\wlk.exe`; the target is `WLK_VENV_DIR` when set, otherwise `%USERPROFILE%\.local\share\whisperlivekit`, which the launcher's **Auto-detect** already searches;
- otherwise checks that `git` is available, finds Python 3 (`py -3`, then `python`, then `python3`), creates the venv, upgrades pip, runs `pip install --upgrade "git+https://github.com/QuentinFuxa/WhisperLiveKit.git"`, and verifies `Scripts\wlk.exe` exists;
- prints the installed path and next steps (use **Auto-detect** in the launcher panel, then **Test** / save and launch) or a clear error with troubleshooting and a non-zero exit code: `1` usage, `2` invalid `WLK_BIN`, `3` git missing, `4` Python 3 missing, `5` venv creation failed, `6` pip upgrade failed, `7` WLK install failed, `8` `wlk.exe` missing after install.

Set `WLK_VENV_DIR` to install into another folder (for example `set "WLK_VENV_DIR=%TEMP%\opencode\wlk-venv"`). If `WLK_BIN` is set to a non-existent file or a directory the script fails with exit code `2` instead of silently installing elsewhere, matching the launcher's invalid-override behavior (unset `WLK_BIN` or fix the path). Pass `--force` or set `WLK_FORCE_INSTALL=1` to reinstall into the venv from git main even when `wlk.exe` exists (a valid `WLK_BIN` install is still skipped). The script works from `cmd`, PowerShell, or double-click; run it from a terminal to read the output because a double-clicked window closes on exit.

A dedicated virtualenv keeps the install isolated and is auto-detected (manual Windows example below; Linux/macOS equivalents are untested/unsupported for this fork):

```powershell
python -m venv "$env:TEMP\opencode\wlk-venv"
& "$env:TEMP\opencode\wlk-venv\Scripts\pip" install "git+https://github.com/QuentinFuxa/WhisperLiveKit.git"
```

The launcher UI does not install WLK itself. Point it at an existing install with **Auto-detect** or enter the executable path manually (for example the venv's `Scripts\wlk.exe` on Windows), or choose program type **Python program** with prefix arguments `-m whisperlivekit`. After the default `install-wlk.bat` install (`%USERPROFILE%\.local\share\whisperlivekit`), **Auto-detect** finds it with no extra config; for a custom `WLK_VENV_DIR`, use the path manually or set `WLK_BIN` unless that folder is one of the discovery roots below. Discovery order for Auto-detect: `WLK_BIN` → `WLK_PYTHON` → saved path (`onboarding.toml`) → `wlk` on `PATH` → `VIRTUAL_ENV` → common venv roots (`%TEMP%\opencode\wlk-venv`, `~/.local/share/whisperlivekit`, `~/.venv`, `~/venv`, `~/.local/venvs/whisperlivekit`, and `.venv`/`venv` in the working directory). An invalid explicit `WLK_BIN`/`WLK_PYTHON` override is reported instead of being silently ignored.

#### Launcher-managed workflow

In launcher step 2 choose **Local live transcription (WebSocket)**:

- Model `whisper-1` (any label; WLK ignores it and uses its configured backend), endpoint auto-filled from the local server host/port (`ws://127.0.0.1:8000/v1` by default; it must match the local server endpoint), no API key unless you pass `--api-token`.
- The **Local WhisperLiveKit server** panel controls the server; no separate server terminal is needed. Configure:
  - program type **WLK executable** or **Python program** (with prefix args such as `-m whisperlivekit`) and path; **Auto-detect** fills the program from the discovery order above;
  - defaults: backend `faster-whisper`, backend policy `localagreement`, model `base`, language `en`, host `127.0.0.1`, port `8000`;
  - optional extra arguments and environment overrides (`KEY=VALUE` per line). Managed flags (`--backend`, `--backend-policy`, `--model`, `--lan`, `--host`, `--port`, `--session-idle-timeout`) cannot be overridden through extra arguments, and secret-looking environment names (`*KEY*`, `*TOKEN*`, `*SECRET*`, …) are rejected because launcher state stores no secrets.
- The panel shows derived endpoint/health URLs, command preview, status (`Not configured` / `Stopped` / `Starting` / `Running` / `Failed`), last error, and a live log tail, with **Test** (health probe), **Start**, **Stop**, **Auto-detect**, and **Refresh log** buttons. Saved `[local_server]` settings in `~/.config/deskdive-opencode/onboarding.toml` are restored when the launcher starts; **Save only** persists settings without starting the server.
- **`--session-idle-timeout 0` is added automatically** as the last argument of every managed start. WLK otherwise closes a session after 60 s without a *client event*, sending `error` (`session_idle_timeout`) and close 1001; DeskDive's 20 s WebSocket protocol ping does not reset that timer, and DeskDive treats the error as fatal. Verified with a 3 s timeout: WLK closed at 3.0 s despite pings; with `0` the session stayed open.
- Launch behavior when Local live transcription is selected:
  - **Save only** writes config + state and does not start the server.
  - **Console UI** and **Agent session** ensure a healthy server before launching: a healthy server already running at the configured health URL is reused and never stopped; otherwise the launcher starts managed WLK, waits for health (startup timeout 120 s), and launches DeskDive. Managed WLK stops when the launched DeskDive process exits or when the launcher closes. If the server fails to start, DeskDive launch is skipped with an inline error while saved config/state remain; an unhealthy non-WLK response at the health URL refuses to start another server. An externally started server is never stopped.
  - **Daemon start** ensures a healthy server, starts the daemon, and leaves launcher-managed WLK **detached** after the launcher exits (the daemon keeps using it). While the launcher is still open, **Stop** in the panel still stops that managed server. If daemon start fails, the managed server is not detached (it stops when the launcher closes). An externally started server is never stopped or detached.
- Managed WLK stdout/stderr go to `~/.config/deskdive-opencode/logs/wlk.log` (Windows: `%USERPROFILE%\.config\deskdive-opencode\logs\wlk.log`), truncated on each managed start; the log tail is shown in the panel and on step 3.
- The same command can still be run manually for debugging/testing:

```sh
wlk serve --backend faster-whisper --backend-policy localagreement --model base --lan en --host 127.0.0.1 --port 8000 --session-idle-timeout 0
```

- `--backend-policy localagreement` is needed to use faster-whisper directly; WLK's default `simulstreaming` policy uses its bundled Whisper/PyTorch backend.
- The fork patch suppresses `response.create` on server VAD stop for transcription sessions; WLK rejects any event other than append/commit/clear/session.update with `unsupported_event`. Server VAD boundaries arrive as `SpeechStarted` / `Partial` / `Final` / `SpeechEnded` events in DeskDive.

#### Troubleshooting

- **CUDA/cuBLAS errors (`cublas64_12.dll` missing, ctranslate2 CUDA failure):** ctranslate2 may auto-select CUDA even without the CUDA runtime DLLs. Add an environment override `CUDA_VISIBLE_DEVICES=-1` in the local server panel (or prefix manual starts with it) to force CPU. The protocol verification and lifecycle test ran CPU-only; GPU latency was not benchmarked.
- **WLK missing the realtime endpoint (`404` / `unsupported_event` on `/v1/realtime`):** PyPI 0.2.28 predates the OpenAI Realtime endpoint. Reinstall from git main (`pip install --force-reinstall "git+https://github.com/QuentinFuxa/WhisperLiveKit.git"`, or on Windows rerun `opencode\launcher\install-wlk.bat --force` / with `WLK_FORCE_INSTALL=1` for a venv install), then use **Auto-detect** or point the path at that install's `wlk`.
- **`install-wlk.bat` fails:** the script prints the failing step and exits non-zero (`2` invalid `WLK_BIN`, `3` git missing from `PATH`, `4` Python 3 not found, `5`–`8` venv/pip/install/verify failures). Run it from `cmd` or PowerShell to see the output; for `WLK_BIN` errors fix the path or unset `WLK_BIN` before retrying.
- **`session_idle_timeout` / error after a quiet pause:** the server was started without `--session-idle-timeout 0`. Launcher-managed starts always add it; add it to manual commands or use the panel **Start**.
- **Port already in use / wrong server:** if a healthy server already answers the health URL, the launcher reuses it as external and will not stop or detach it; if something answers but is unhealthy, the launcher refuses to start WLK on that URL. Choose another host/port in the panel (the endpoint follows), stop the other process, or use **Test** to inspect `/health`.
- **Start fails:** check **Last error**, the panel **Server log tail**, and `~/.config/deskdive-opencode/logs/wlk.log`; an early exit or timeout includes the log tail in the error.

### Tests and verification

Unit tests cover catalog parsing/filtering and recommendation order, TOML generation for every source, credential redaction, launcher state (no secrets, including `[audio] input_device` round-trip/absence), atomic writes/backups, DeskDive CLI argument construction, `DESKDIVE_INPUT_DEVICE` env application, microphone level/status math (mono mix, RMS/peak dBFS, thresholds, meter bar), device-name dedupe/matching, microphone UI state transitions, and fake-runtime input-device propagation. No test requires a real microphone.

```sh
cd opencode/launcher
cargo test
```

Ignored tests that use the real environment (run from `opencode/launcher`):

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

# Launcher-managed WLK lifecycle: discovers WLK (WLK_BIN or auto-detect), starts
# it on a free loopback port with CUDA_VISIBLE_DEVICES=-1, waits for health,
# asserts Running (managed), stops it, and verifies process/port are gone.
# Skips cleanly if the chosen port already has a listener. Set WLK_ALLOW_CUDA=1
# to keep the default GPU selection instead of forcing CPU.
WLK_BIN=/path/to/wlk cargo test --test real_wlk_managed_lifecycle -- --ignored --nocapture
```

Root-crate real WhisperLiveKit streaming test (run from the repository root, not `opencode/launcher`; requires a running WLK server and a 16 kHz mono signed 16-bit PCM sample):

```sh
WLK_PCM=/path/to/sample-16k.pcm cargo test --locked --test realtime_suite real_whisperlivekit -- --ignored --nocapture
```

`isolated_full_flow` refuses to run unless `paths::home_dir()` equals `DESKDIVE_VERIFY_HOME`, so it cannot overwrite a real profile. On Windows it also requires that no other DeskDive daemon is holding the per-user IPC pipe. Verified during development against the real OpenCode key in an isolated profile using the fork's built binary (catalog fetch, Go desktop config, credential storage via `deskdive credential set --stdin`, `config show`, `daemon start`/status/stop, and real Go/Console inference calls reporting `go-plus` / `balance`).

`real_wlk_managed_lifecycle` verified on 2026-12-19 against `%LOCALAPPDATA%\Temp\opencode\wlk-venv\Scripts\wlk.exe`: passed in ~13 s (managed start with `CUDA_VISIBLE_DEVICES=-1`, health `HTTP 200 status=ok ready=true backend=faster-whisper`, `Running (managed)`, stop, PID/port gone), and also passed with auto-discovery (no `WLK_BIN`). The root real WLK speech test `real_whisperlivekit_speech_streams_partials_and_final` was re-verified the same day against WLK started on `127.0.0.1:8000` with `CUDA_VISIBLE_DEVICES=-1` and `--session-idle-timeout 0` using `WLK_PCM=%LOCALAPPDATA%\Temp\opencode\wlk-sample-16k.pcm`: passed in ~17 s with `Partial`/`Final` events for three utterances.

`install-wlk.bat` was verified on 2026-12-19 without a fresh network install: the skip path against `%LOCALAPPDATA%\Temp\opencode\wlk-venv` and against a fake default `%USERPROFILE%\.local\share\whisperlivekit` returned exit `0`; missing/directory `WLK_BIN` returned exit `2`; missing git returned exit `3`; missing Python 3 returned exit `4`; `--force`/`WLK_FORCE_INSTALL=1` bypassed the existing-venv skip and failed safely at Python detection. The fresh venv creation + pip install path was not re-executed by the batch test (WLK was already installed from git main).

`build-deskdive.bat` was verified on 2026-12-19: `opencode\launcher\build-deskdive.bat --no-pause` from the repo root built `target\release\deskdive.exe` and exited `0` (release build 6m 41s from a cold release target); running it from `%TEMP%` by absolute path resolved the repo root relative to the script, rebuilt `deskdive.exe`, and exited `0`; with a restricted `PATH` containing only `C:\Windows\System32` it exited `1` with the missing-Cargo message and <https://rustup.rs>; `--help` exited `0`; an unknown argument exited `1`; a copy outside a repo root without `Cargo.toml` exited `1`. The pause helper was exercised separately: a `cmd /c` invocation without `--no-pause` paused, an interactive-type `cmd.exe` (no `/c`) exited without pausing, and `--no-pause` suppressed the pause. `opencode\START_HERE.md` contains no fenced code blocks and no forbidden terminal strings (`git clone`, `cargo build`, `set `, `pip install`, `wlk serve`, `PowerShell`, `Command Prompt`, `paste commands`).

## Follow-ups

- Optional: broaden local-engine support (launcher-managed whisper.cpp/Ollama, or embedded `sherpa-onnx`/`whisper-rs`) and run GPU latency/quality benchmarking on the RTX 3060.
- Add an **`openai-live` wire adapter** for OpenCode live (`gpt-live-1.1`; `https://opencode.ai/inference/openai/v1`, Live API session protocol) or an explicit STT+TTS pipeline, then mark OpenCode live launch supported in the launcher and update `deskdive-live.toml` generation/tests.
- Consider additional voice sources (e.g. OpenCode-hosted STT models via `openai-transcribe`) once tested against DeskDive's transcription client.
- Optional: make transcription sessions resilient to a peer's application-level idle timeout (e.g. send an allowed no-op event on heartbeat) so WhisperLiveKit works without `--session-idle-timeout 0`.
- Keep upstream changes additive and minimal; upstream files touched are `src/models/brain/transport.rs`, `src/models/wire/realtime.rs`, `src/audio/native.rs`, and `tests/realtime_suite.rs`.
