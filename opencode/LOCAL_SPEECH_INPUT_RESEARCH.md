# Local live speech input — research notes

**Date:** 2026-12-19  
**Scope:** Research snapshot (2026-12-19) plus implementation status. Goal: identify practical ways to give DeskDive in this fork local, live microphone speech-to-text input feeding the OpenCode desktop model. Option B (WhisperLiveKit realtime transcription) was chosen and implemented in this session; see §9 for the implementation status and validation results.

**Machine snapshot used for hardware fit:** Windows, NVIDIA GeForce RTX 3060 (12,288 MiB VRAM), 32 GB RAM, Python 3.12.5, `ffmpeg` on PATH, `numpy` + `onnxruntime` installed; `wsl.exe` present; `docker`, `uv`, and `ollama` not on PATH; no local STT server listening; DeskDive config currently has `routing.speech = "disabled"` and launcher state `live_source = "none"`.

---

## 1. Bottom line

1. **Fastest supported path today (no DeskDive code change):** run a local OpenAI-compatible `/v1/audio/transcriptions` server and configure DeskDive's existing `openai-transcribe` speech route (the launcher's **Local compatible STT** option already generates this config).
   - **Ollama** (`/v1/audio/transcriptions`, recent 0.40.x) is the lowest-friction Windows/CUDA option if an audio-capable model is pulled. Its `stream=true` SSE events (`transcript.text.delta` / `transcript.text.done`) match DeskDive's parser exactly.
   - **whisper.cpp server** is the lightest single-binary option (Windows CUDA zips exist), but it must be started with `--inference-path /v1/audio/transcriptions` (default is `/inference`) and configured with model `whisper-1`; it returns one final JSON per uploaded utterance, not SSE partials.
   - Both are **utterance-at-a-time** from the microphone's point of view: DeskDive segments locally on pauses and uploads WAV clips; it is not token-streaming ASR. Partials come from speculative early uploads (`early_asr_ms = 250`) and, if the server supports SSE, from streaming the response to that upload.
2. **Closest thing to true live streaming today:** **WhisperLiveKit (WLK)** exposes an OpenAI Realtime-compatible transcription WebSocket (`/v1/realtime`) designed for streaming partials. DeskDive already has a mock-tested `openai-realtime` speech-only code path, but source reading found what looks like a small incompatibility: on server VAD `speech_stopped`, DeskDive sends `response.create`, which WLK rejects with `unsupported_event`, and DeskDive treats that error as fatal. This needs a small fork patch (or a different server) and a real integration test before it can be recommended as "working".
3. **Fork-owned / zero-external-server STT** (managed sidecar, embedded `whisper-rs`, or `sherpa-onnx` streaming) is viable but larger scope. A managed `whisper.cpp` sidecar keeps the DeskDive binary small; embedded streaming ASR changes dependency/model distribution and deserves its own plan.
4. **Do not use the launcher's "Local compatible realtime" option for a transcription-only server.** That option writes `deskdive-live.toml` with `routing.speech = "passthrough"` and `routing.brain = "live"`, expecting a full-duplex realtime *brain* (like a realtime speech-to-speech model). A transcription-only server such as WLK/Voxtral cannot answer as the brain. Speech-only local input belongs on the desktop config's `speech` route.

---

## 2. Current integration surfaces in this fork

### 2.1 HTTP transcription route (`openai-transcribe`) — supported, used by launcher Local STT

- Adapter binding: `src/models/speech/mod.rs:76-95` (`openai-transcribe`, `openai-transcription`, `openai-stt`).
- Launcher config generation: `opencode/launcher/src/config.rs:404-446` writes `[providers.speech] kind = "openai-transcribe"` + `routing.speech = "speech"` into `deskdive.toml`; UI fields at `opencode/launcher/src/app.rs:857-887`.
- Example template already in upstream docs: `deskdive.example.toml:71-76`; site note `site/local-first/index.html:140-165`.

**What DeskDive sends** (`src/models/speech/openai.rs`):

- `POST {endpoint}/audio/transcriptions` with multipart `model`, optional `stream=true`, and `file` = mono 16 kHz PCM16 WAV (`:422-453`).
- `stream=true` is sent when `model != "whisper-1"`. If the server rejects streaming with HTTP 400/422/501, DeskDive retries without `stream` and remembers that for the session (`:71-75`, `:77-127`).
- Streaming responses must be SSE `data:` records shaped like OpenAI's:
  - `{"type":"transcript.text.delta","delta":"..."}`
  - `{"type":"transcript.text.done","text":"..."}`
  - or a single JSON response containing `{"text":"..."}` (`src/models/brain/transport.rs:466-604`).
- Local endpoint loopback skips API keys by default (`src/models/routing.rs:150-184` and `src/models/speech/openai.rs:63-70`).

**Microphone/VAD behavior** (`src/models/speech/openai.rs:142-418`, defaults in `src/config/mod.rs:207-211`):

- DeskDive does its own VAD: 20 ms blocks, 80 ms pre-roll, noise-floor tracking, 30 s clip cap, 2 s default silence when uncontrolled.
- Controlled live session defaults: `early_asr_ms = 250`, `min_silence_ms = 600`, `min_speech_ms = 100`.
- At 250 ms of quiet after speech, it starts a speculative upload of the full utterance so far. If the speaker resumes, the speculative HTTP request is dropped/retracted. At 600 ms quiet, it commits the utterance and emits the final transcript.
- Consequence: tokens can only be emitted after a ≥250 ms pause, and slow servers may have their speculative request cancelled before returning. This is "live enough" for push-to-talk style commands but not continuous live subtitles/streaming ASR.

**Wake-word constraint:** when `control.wake_enabled = true`, PCM is routed only to a local recognizer. "Local" here means **loopback host only** (`127.0.0.1`, `::1`, `localhost`) — a LAN endpoint is rejected with "Wake words require local transcription" (`src/models/speech/mod.rs:33-62`, `:98-147`; `src/models/speech/openai.rs:63-70`, `:345-360`).

### 2.2 Realtime speech-only route (`openai-realtime` in `routing.speech`) — exists, mock-tested, not end-to-end verified

- `speech::bind` supports kind `openai-realtime` as a speech source (`src/models/speech/mod.rs:82-90`).
- For speech it connects `ws://.../v1/realtime?intent=transcription`, sends `session.update` with `session.type = "transcription"`, `audio.input.format = audio/pcm @ 24000 Hz`, `audio.input.transcription.model`, `turn_detection = server_vad`, and streams mic PCM as `input_audio_buffer.append`, committing when the input stream ends (`src/models/wire/realtime.rs:98-180`, `src/models/exchange/interactive.rs:550-562`, `:974-984`).
- It decodes `conversation.item.input_audio_transcription.delta` → partials and `.completed` with `transcript` → final (`src/models/wire/realtime.rs:187-242`, `:309-385`; `src/models/exchange/interactive.rs:1168-1203`).
- The only existing test is a mock WebSocket test: `tests/realtime_suite.rs:715-769`. Real-server interoperability gaps found by code reading are in §5.
- Upstream routes speech and brain to passthrough only if speech and brain use the *same* realtime adapter/route (`src/models/routing.rs:605-628`); using a normal `openai-compat` desktop brain avoids that and binds speech to the realtime transcription client.

### 2.3 Fork launcher "Local compatible realtime" is a different thing

- `LiveSource::LocalRealtime` writes `deskdive-live.toml` with `kind = "openai-realtime"`, `routing.speech = "passthrough"`, `routing.brain = "live"` (`opencode/launcher/src/config.rs:455-504`; `opencode/README.md:104-111`).
- That expects the realtime model itself to be the brain (full-duplex audio/text model). A transcription-only server (Whisper, WLK, Voxtral Realtime, Qwen3-ASR streaming) does not satisfy that role.

---

## 3. Local server/engine options (December 2026 snapshot)

| Option | Protocol DeskDive can use | True streaming partials? | Windows + RTX 3060 fit | Effort / caveats |
| --- | --- | --- | --- | --- |
| **Ollama** (`/v1/audio/transcriptions`) | `openai-transcribe` HTTP | Yes over `stream=true` SSE (one event stream per uploaded clip; server chunks long audio internally) | Strong: native Windows CUDA; shares runtime with local LLMs | Requires recent Ollama (0.40.x; transcription handler present in v0.40.13) and an audio-capable model. Not installed on the workstation yet. Verify model quality/license for the chosen community tag. |
| **whisper.cpp server** | `openai-transcribe` HTTP | No (one JSON per uploaded WAV); early speculative uploads still give DeskDive "partial" behavior | Strong: single binary + CUDA zips (`whisper-bin-win-cuda-*-x64.zip`), ~GB model | Must pass `--inference-path /v1/audio/transcriptions` (default `/inference`); use model `whisper-1`; server serializes inference behind a mutex; README warns about `--convert`/ffmpeg upload risk (not needed for WAV). |
| **WhisperLiveKit (WLK)** | `openai-realtime` speech WS `/v1/realtime` (GA transcription sessions) or REST `/v1/audio/transcriptions` (non-streaming) | **Yes** on WebSocket (SimulStreaming/LocalAgreement, Qwen3-ASR causal streaming, etc.) | Good for faster-whisper / Qwen3-ASR 0.6B; Python/CUDA stack; ffmpeg present | Best true-live candidate, but DeskDive needs the compatibility patch in §5 and an idle-timeout check. REST endpoint does not document `stream=true`; use model `whisper-1` if testing REST (model is ignored, returns JSON). |
| **Speaches** (formerly faster-whisper-server) | `openai-transcribe` HTTP with `stream=true` SSE; Realtime API transcription-only mode exists | Yes on REST SSE and Realtime API | Moderate: Docker/CUDA images or `uv` Python from source; CUDA DLL setup on native Windows can be fiddly | Mature faster-whisper wrapper, model auto-load/offload. Verify SSE event names against DeskDive and verify its Realtime transcription handshake (URL model param behavior differs from DeskDive's query shape). |
| **LocalAI** | `openai-transcribe` HTTP with streaming (`transcript.text.delta` / `.done`) | Yes per docs | Moderate/heavy; container-oriented | Good if already running LocalAI; otherwise heavier than whisper.cpp/Ollama for one mic. |
| **vLLM + Qwen3-ASR / Voxtral Realtime** | vLLM `/v1/audio/transcriptions` (OpenAI-compatible) or vLLM Realtime WS dialect | Yes (vLLM Realtime) | GPU: Qwen3-ASR 0.6B/1.7B fits 12 GB; **Voxtral Mini 4B Realtime BF16 model card asks for ≥16 GB** | vLLM native Windows is not the normal target (WSL2/Docker); vLLM Realtime dialect (`session.update` top-level model → `transcription.delta`/`.done`) does **not** match DeskDive's OpenAI Realtime wire today. High effort for this fork now. |
| **sherpa-onnx / ONNX Runtime** (Parakeet TDT, Nemotron streaming, Moonshine, Zipformer) | Nothing built in — would be embedded in DeskDive or wrapped by a local shim | Depends on model (Nemotron/Moonshine streaming; Parakeet TDT offline in sherpa-onnx) | Strong: CPU/GPU ONNX, small runtime, Windows binaries; RTX 3060 CUDA or CPU | Best path if the fork wants **fork-owned zero-server** STT later (Rust bindings/FFI + model downloader + license handling + binary size growth). |
| **OS dictation (Windows Voice Typing)** | Not connected to DeskDive | N/A | Built in | Only types into the focused app; no DeskDive speech events/HUD/agent session integration, and offline availability depends on Windows speech settings. Out of scope for the DeskDive speech role. |

### Notes on the leading servers

- **Ollama:** OpenAI-compatibility docs document `POST /v1/audio/transcriptions` with `file` (WAV), `model`, `stream` (SSE `transcript.text.delta` + `transcript.text.done`), `language`, `prompt`, `response_format`. Audio-capable model tags seen in the catalog include `lfm3-audio:2b` (library), `ibm/granite4.1-speech`, and community-packaged Qwen3-ASR (`frozenlab/qwen3-asr:0.6b` / `:1.7b`). Because models can move/rename, resolve the exact tag in `ollama` at setup time. Long audio is split server-side at pauses (~30 s chunks for current models) and streamed piece by piece.
- **whisper.cpp server:** reading `examples/server/server.cpp` confirms only one POST handler at `--inference-path` (default `/inference`), returning JSON `{"text": ...}` for `response_format=json`; there is no SSE output. It supports cancelling inference when the HTTP client disconnects, which pairs well with DeskDive dropping speculative uploads. Use `-l auto` (default is `en`) for multilingual audio. DeskDive's multipart `model` field is ignored by whisper.cpp.
- **WhisperLiveKit:** Apache-2.0, `pip install whisperlivekit` / `wlk`, Python 3.11–3.13; supports faster-whisper, Qwen3-ASR streaming (`qwen3-streaming` HF and `qwen3-vllm` CUDA), Voxtral (HF/MLX), Canary, Cohere, SenseVoice, etc. Its OpenAI Realtime-compatible transcription endpoint accepts GA (`session.update` with `session.type="transcription"`), beta, and vLLM dialects; emits `session.created`, `session.updated`, `input_audio_buffer.speech_started/stopped`, `conversation.item.input_audio_transcription.delta/completed`. The default VAC/turn detection uses 500 ms silence endpoints. Its default `--session-idle-timeout` is 60 s without a client event.
- **Speaches:** MIT, faster-whisper based; docs list SSE streaming for `/v1/audio/transcriptions` and a Realtime API with `intent=transcription` where URL `model` is the transcription model. DeskDive's speech realtime client does **not** put `model` in the query string (it puts it in `session.update`), so confirm Speaches' behavior before relying on it.
- **vLLM:** current speech-to-text docs expose `/v1/audio/transcriptions` and a Realtime API at `ws://host/v1/realtime` with a simplified dialect: client sends `session.update` with top-level `model`/`language`/`prompt`; server sends `session.created`, `transcription.delta`, `transcription.done` (no `session.updated`, no conversation-item events). Audio must be 16 kHz PCM16 for vLLM Realtime; DeskDive's OpenAI realtime wire sends 24 kHz and expects OpenAI conversation events. Voxtral Realtime wants a ≥16 GB GPU in BF16; quantized/FP8 routes are not a good fit for an Ampere 12 GB card.

---

## 4. Model shortlist (Dec 2026) relevant to RTX 3060 12 GB

| Model | Size | Languages / license | Notes |
| --- | --- | --- | --- |
| **Whisper large-v3-turbo** | ~809M params, ~1.6–2.2 GB weights | ~99 languages; MIT weights/code | Most mature ecosystem; supported by whisper.cpp (GGUF), faster-whisper/Speaches/WLK, Ollama-adjacent stacks. Strong default for broad language coverage and low integration risk. |
| **Qwen3-ASR 0.6B / 1.7B** | 0.6B / 1.7B, Apache-2.0 | 30 languages + 22 Chinese dialects (52 total), language ID | Released Jan 2026; top open accuracy claims (1.7B), unified streaming/offline inference; streaming supported via vLLM backend / qwen-asr streaming demo, and WLK causal streaming for 0.6B (English-only causal tower currently). Fits 12 GB comfortably; packaging varies (HF/vLLM/Ollama community tags). |
| **NVIDIA Parakeet TDT 0.6B v3** | ~0.6B, CC-BY-4.0 | 25 European languages (strong English) | Very fast/accurate; sherpa-onnx ONNX int8 ~640 MB; offline/non-streaming in sherpa-onnx. Good candidate for embedded/ONNX path or batch utterance latency. |
| **Voxtral Mini 4B Realtime 2602** | ~4B (3.4B LM + 970M causal audio encoder), Apache-2.0 | 13 languages | Native streaming, configurable 80 ms–2.4 s delay, recommended 480 ms; BF16 model card requirement is ≥16 GB GPU — exceeds RTX 3060 12 GB. vLLM-only primary runtime (Transformers support exists; community C/Rust ports untested). |
| **IBM Granite Speech 4.1 / LFM3-Audio 2B (via Ollama)** | 2B-ish, varies | varies; check model cards | Convenient via Ollama if already using Ollama; verify accuracy/latency and license per tag. |
| **Whisper small / base / distil variants** | 39M–769M | varies (distil mostly English) | Useful CPU/VRAM-light fallbacks; lower accuracy. |

Quality/latency figures in vendor blogs were not independently benchmarked on this RTX 3060; treat them as leads for a local bake-off (short English + multilingual clips, measure first-token/partial latency and WER by ear).

---

## 5. Compatibility gaps found in DeskDive source (important for "live")

These are source-reading findings from the research snapshot. Status as of 2026-12-19: finding 1 is fixed in this fork (`src/models/wire/realtime.rs`); finding 5 is resolved by the launcher `LocalLiveTranscription` option; finding 3 is confirmed and handled by starting WLK with `--session-idle-timeout 0`, which launcher-managed starts always add automatically (Blocks 1–5 of `opencode/plans/local-live-transcription-ui.md`; see §9). Findings 2, 4, and 6 remain as noted; see §9 for details.

1. **Realtime speech sends `response.create` on server VAD stop.**
   - `src/models/exchange/interactive.rs:1129-1136`: on `Event::SpeechStopped`, if `audio_pending`, DeskDive dispatches `Outbound::Respond` and sets `awaiting_turn = true`.
   - `src/models/wire/realtime.rs:173-181` only remaps `Outbound::Commit` to `input_audio_buffer.commit` when in transcription mode; `Outbound::Respond` falls through to `encode(other, true)` at `:260-295`, which appends `{"type":"response.create"}`.
   - WLK's OpenAI Realtime transcription session explicitly rejects any event other than append/commit/clear/session.update (`unsupported_event`); it returns an `error` event. DeskDive's `receive_live` treats any `error` event as fatal (`src/models/brain/transport.rs:417-434`). Result: first VAD utterance stop would likely kill the speech stream.
   - Same `response.create` issue could affect Speaches/OpenAI transcription sessions; upstream only has a mock test that never sends `speech_stopped` (`tests/realtime_suite.rs:715-769`).
   - Implemented in this fork (2026-12-19): in `OpenAiRealtime::encode`, when `self.transcription.is_some()`, `Outbound::Respond` emits no frames; covered by mock and real-WLK tests in `tests/realtime_suite.rs` (see §9).
2. **Realtime speech commits only when the input audio stream ends.**
   - `src/models/exchange/interactive.rs:550-562`: with `AudioPolicy::Buffered` (used by `OpenAiRealtime`, `src/models/wire/realtime.rs:169-171`), `Outbound::Commit` is dispatched only when the PCM input stream ends. In a live mic session the stream stays open, so utterance boundaries rely on server VAD events + `conversation.item.input_audio_transcription.completed`. That matches WLK/Speaches transcription sessions only if the response.create bug is fixed; otherwise an utterance cannot complete cleanly.
3. **Idle timeout/heartbeat mismatch risk with WLK.**
   - DeskDive sends a WebSocket protocol `Ping` every 20 s (`src/models/exchange/interactive.rs:339-343`, `:579` → `transport::ping` at `src/models/brain/transport.rs:401-406`).
   - WLK closes a Realtime session after `--session-idle-timeout` seconds with no client *event* (default 60 s) with error `session_idle_timeout` and close 1001. Confirmed on 2026-12-19: a protocol Ping does not reset that timer (3 s timeout closed at 3.0 s despite pings; `--session-idle-timeout 0` stayed open). Handled by requiring `--session-idle-timeout 0` when starting WLK; the launcher-managed server plan will add it automatically.
4. **vLLM Realtime dialect is not OpenAI GA shape.**
   - DeskDive requires `session.created`, `session.updated` (session payload `type = "transcription"`), and `conversation.item.input_audio_transcription.delta/completed` (`src/models/wire/realtime.rs:51-88`, `:139-166`, `:187-242`, `:309-385`).
   - vLLM documents `session.created` (no `session.updated`), `session.update` with top-level `model`, then `transcription.delta`/`transcription.done`. Not a drop-in match.
5. **Launcher Local STT only models the HTTP path.**
   - Resolved in this fork (2026-12-19): added `LiveKind::LocalLiveTranscription` / `LiveSource::LocalLiveTranscription` ("Local live transcription (WebSocket)"), writing `[providers.speech] kind = "openai-realtime"` with `routing.speech = "speech"` and `routing.brain = "opencode_desktop"` into `deskdive.toml` (not `deskdive-live.toml`), plus tests.
6. **Wake words need loopback.**
   - If wake-word gating is wanted, the local STT endpoint must be on `127.0.0.1`/`::1`/`localhost`; a WSL/LAN address will be rejected.

---

## 6. Recommended configurations to evaluate

### Option A — Working today with the existing launcher and `openai-transcribe`

**A1. Ollama speech-to-text (simplest Windows/CUDA if Ollama is adopted):**

```toml
# deskdive.toml (launcher Local compatible STT can generate this)
[providers.speech]
kind = "openai-transcribe"
endpoint = "http://127.0.0.1:11434/v1"
model = "<audio-capable Ollama model tag>"

[routing]
speech = "speech"
# existing opencode_desktop brain / decide / motor / verify stay as-is
```

- No key needed for loopback.
- DeskDive will send `stream=true` (model is not `whisper-1`) and expects SSE delta/done, which Ollama documents.
- Launcher: step 2 → **Local compatible STT**, model = audio model tag, endpoint `http://127.0.0.1:11434/v1`, optional key empty. Launcher writes the desktop config and can launch `ui` / `run` with it.
- Verify tag + Ollama version first, and watch VRAM if an LLM is also resident on the 3060.

**A2. whisper.cpp server (single binary, no Python):**

```powershell
whisper-server.exe -m models\ggml-large-v3-turbo-q5_0.bin `
  --host 127.0.0.1 --port 8080 `
  --inference-path /v1/audio/transcriptions `
  -l auto
```

```toml
[providers.speech]
kind = "openai-transcribe"
endpoint = "http://127.0.0.1:8080/v1"
model = "whisper-1"   # makes DeskDive skip stream=true; whisper.cpp ignores model anyway

[routing]
speech = "speech"
```

- Remember `--inference-path /v1/audio/transcriptions`; otherwise DeskDive's POST gets 404 at `/v1/audio/transcriptions` because default is `/inference`.
- No partial SSE; partials appear only when the early speculative upload finishes before the speaker resumes (250 ms quiet window) — fine for command-style input, not for live captioning.

**Quick smoke test before wiring DeskDive:**

```powershell
# Any short 16 kHz mono WAV; check JSON vs SSE and latency
curl.exe -s http://127.0.0.1:11434/v1/audio/transcriptions -F "model=<tag>" -F "file=@sample.wav"
curl.exe -sN http://127.0.0.1:11434/v1/audio/transcriptions -F "model=<tag>" -F "stream=true" -F "file=@sample.wav"
# whisper.cpp:
curl.exe -s http://127.0.0.1:8080/v1/audio/transcriptions -F "model=whisper-1" -F "file=@sample.wav"
```

Then `deskdive config show --json`, `deskdive doctor --all-routes`, and a live `deskdive ui` / `deskdive run` mic test.

### Option B — True live streaming via WhisperLiveKit realtime transcription

Target shape (manual config, not yet generated by launcher):

```toml
# deskdive.toml — speech-only realtime transcription, normal desktop brain
[providers.speech]
kind = "openai-realtime"
endpoint = "ws://127.0.0.1:8000/v1"   # DeskDive normalizes to /v1/realtime?intent=transcription
model = "whisper-1"                   # or any label; WLK uses its configured backend model

[routing]
speech = "speech"
brain = "opencode_desktop"            # must NOT be the same openai-realtime route
```

Work items before this works end-to-end:

1. Fork patch: suppress `response.create` for transcription sessions (`src/models/wire/realtime.rs`), verify `SpeechStopped`/finalization flow in `src/models/exchange/interactive.rs`; add a real-WLK-shaped test to `tests/realtime_suite.rs` (server sends `speech_started`/`speech_stopped`/delta/completed and rejects unexpected events).
2. Start WLK with a backend that fits 12 GB (e.g. faster-whisper large-v3-turbo or `qwen3-streaming`/causal 0.6B) and an idle timeout compatible with DeskDive's heartbeat; confirm 24 kHz PCM input resampling and session.updated ack.
3. Launcher: add a local-live-transcription choice (or extend Local STT with a "live WebSocket" sub-mode) writing the desktop `openai-realtime` speech provider; enable the matching launch option.
4. Measure partial latency on this machine; tune WLK turn detection (`silence_duration_ms` around DeskDive's 600 ms commit window) and compare perceived latency with Option A.

### Option C — Fork-owned local STT (no external server)

- **Managed sidecar (smallest fork surface):** launcher or DeskDive spawns/supervises `whisper-server` (or the Rust `whisper-rs` wrapper over whisper.cpp) and keeps the existing `openai-transcribe` surface. Benefits: preserves the upstream small binary, reuses tested speech client; cost: process lifecycle, model download/size, firewall/port handling, Windows/Linux/macOS packaging.
- **Embedded streaming engine:** implement a new `Speech` adapter over `whisper-rs` or `sherpa-onnx` (Parakeet/Nemotron/Moonshine/Zipformer, ONNX Runtime). Benefits: no HTTP/WS server, direct true streaming events into `SpeechEvent::{Partial,Final}`; cost: new heavy dependencies/FFI, cross-platform build matrix, model/license distribution, binary size far beyond the 14–18 MB selling point, and duplicated VAD/segmentation logic unless replacing it.
- **Undecided until the next session:**
  - Is a local server process acceptable, or must it be self-contained in the app?
  - English-only or multilingual?
  - Is the target interactive voice sessions (`deskdive ui`/`run` with mic) or also wake-word gating?
  - Is a ~0.6–1 s end-of-turn latency acceptable, or does "live" require sub-500 ms streaming partials?
  - Should the launcher own setup/health checks for whichever local engine is chosen?

---

## 7. Validation checklist for the implementation session

- [ ] Record which option was chosen (A/B/C) and whether an external process is allowed.
- [ ] For HTTP path: curl smoke test (JSON + SSE as applicable), then launcher-generated `deskdive.toml`, `deskdive config show --json`, `deskdive doctor --all-routes`.
- [ ] Confirm DeskDive does not send an API key to loopback and wake words work only with loopback host.
- [ ] Live mic test: short utterance, pause >600 ms, verify partial then final; test long utterance >30 s rollover; verify wake word behavior if enabled.
- [ ] For realtime path: test against actual WLK after patch; assert no `response.create` is sent in transcription mode, no fatal `error` event on `speech_stopped`, idle silence >60 s keeps session alive, reconnect after server restart works.
- [ ] Measure cold start, first partial latency, final latency, VRAM usage alongside OpenCode desktop brain; record results in this folder.
- [ ] Add launcher/unit tests for any new config generation or wire behavior; keep upstream edits minimal per `opencode/HANDOVER.md`.

---

## 8. Sources (checked 2026-12-19)

Local code references are inline in the sections above. External sources:

- WhisperLiveKit repository, API docs, and OpenAI Realtime adapter source: `https://github.com/QuentinFuxa/WhisperLiveKit`, `docs/API.md`, `whisperlivekit/openai_realtime.py`
- Speaches repository, installation, speech-to-text and realtime API docs: `https://github.com/speaches-ai/speaches`, `https://speaches.ai/installation/`, `https://speaches.ai/usage/speech-to-text/`, `https://speaches.ai/usage/realtime-api/`, `src/speaches/routers/stt.py`
- whisper.cpp server README/source and releases: `https://github.com/ggml-org/whisper.cpp`, `examples/server/README.md`, `examples/server/server.cpp`, releases page (`whisper-bin-win-cuda-12.4.0-x64.zip`)
- Ollama OpenAI compatibility (including `/v1/audio/transcriptions` streaming) and speech docs: `https://docs.ollama.com/openai`, `https://docs.ollama.com/capabilities/speech.md`, `https://github.com/ollama/ollama/blob/v0.40.13/server/transcription.go`; community audio models `https://ollama.com/frozenlab/qwen3-asr`, `https://ollama.com/library/lfm3-audio`, `https://ollama.com/ibm/granite4.1-speech`
- LocalAI audio-to-text (streaming SSE): `https://localai.io/docs/features/audio-to-text/`
- vLLM speech-to-text and Realtime API docs: `https://docs.vllm.ai/en/latest/serving/online_serving/speech_to_text`
- Qwen3-ASR repository/model card: `https://github.com/QwenLM/Qwen3-ASR` (released 2026-01-29, Apache-2.0, 52 languages/dialects, streaming via vLLM backend)
- Voxtral Mini 4B Realtime 2602 model card: `https://huggingface.co/mistralai/Voxtral-Mini-4B-Realtime-2602` (Apache-2.0, BF16 ≥16 GB GPU per card, 480 ms recommended delay, vLLM primary runtime)
- Parakeet TDT 0.6B v3 / sherpa-onnx notes: `https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3`, `https://k2-fsa.github.io/sherpa/onnx/pretrained_models/offline-transducer/nemo-transducer-models.html`
- WhisperStreaming/SimulStreaming background: `https://github.com/ufal/whisper_streaming`, `https://github.com/ufal/SimulStreaming`

## 9. Implementation status (2026-12-19)

**Chosen direction: Option B (WhisperLiveKit realtime transcription)** — implemented and validated in this session.

- **Fork patch:** `src/models/wire/realtime.rs` suppresses `Outbound::Respond` frames for transcription sessions (no `response.create` on server VAD `speech_stopped`). Mock test: `tests/realtime_suite.rs::standalone_realtime_speech_streams_server_vad_without_creating_a_model_response`. Real test: `tests/realtime_suite.rs::real_whisperlivekit_speech_streams_partials_and_final` (ignored; env `WLK_PCM`, optional `WLK_ENDPOINT`, default `ws://127.0.0.1:8000/v1`).
- **Launcher:** added **Local live transcription (WebSocket)** (`LiveSource::LocalLiveTranscription`) writing `[providers.speech] kind = "openai-realtime"` into `deskdive.toml` with `routing.speech = "speech"`, `routing.brain = "opencode_desktop"`; optional key stored as `speech_api_key`; no `deskdive-live.toml`. Config unit tests and `tests/deskdive_compat.rs` cover keyless/keyed configs.
- **WLK setup verified:** WLK `main` commit `22e14b3` (OpenAI Realtime `/v1/realtime` endpoint was added 2026-12-07 after PyPI 0.2.28, so `pip install "git+https://github.com/QuentinFuxa/WhisperLiveKit.git"`). Ran `wlk serve --backend faster-whisper --backend-policy localagreement --model base --lan en --host 127.0.0.1 --port 8000 --session-idle-timeout 0` with `CUDA_VISIBLE_DEVICES=-1` (ctranslate2 auto-selected CUDA and failed on missing `cublas64_12.dll`; CPU-only run, no GPU latency benchmark).
- **Result:** DeskDive's real speech client against WLK produced `SpeechStarted, Partial, Final, SpeechEnded` for each server-VAD utterance from a 9.7 s 16 kHz SAPI TTS sample, e.g. `Partial("Hello world.")` → `Final("Hello world.")`, `Partial("Please open the browser and search for")` → `Final(...)`. Test passed (~17 s).
- **Idle timeout finding confirmed:** with `--session-idle-timeout 3`, WLK sent `error` (`session_idle_timeout`) and closed 1001 at 3.0 s even while the client sent WebSocket pings; with `--session-idle-timeout 0` the session stayed open past 6 s. Documented requirement: start WLK with `--session-idle-timeout 0` (or a timeout longer than any expected silent pause). Launcher UI and `opencode/README.md` note this.
- **Launcher-managed WLK server (Blocks 1–5 of `opencode/plans/local-live-transcription-ui.md`, 2026-12-19):** implemented in `opencode/launcher` — validated `LocalServerSettings` with additive `[local_server]` state in `~/.config/deskdive-opencode/onboarding.toml` (no secrets); discovery order `WLK_BIN` → `WLK_PYTHON` → saved path → `wlk` on `PATH` → `VIRTUAL_ENV` → common venv roots (including `%TEMP%\opencode\wlk-venv`); step 2 **Local WhisperLiveKit server** panel with Auto-detect, program type/path, backend/policy/model/language/host/port, extra args, env overrides, derived endpoint/health URLs, status/last error/command preview/log tail and Test/Start/Stop/Refresh log; every managed start appends `--session-idle-timeout 0` automatically and rejects overrides of managed flags; Save only persists settings without starting; Console UI/Agent session reuse a healthy external server or start managed WLK and stop it when DeskDive exits or the launcher closes (launch is skipped with an inline error on server failure); Daemon start ensures the server and leaves managed WLK detached after launcher exit (Stop still works while the launcher is open); external servers are never stopped or detached; logs at `~/.config/deskdive-opencode/logs/wlk.log` (truncated per managed start).
- **Lifecycle test:** ignored `opencode/launcher/tests/real_wlk_managed_lifecycle.rs::real_wlk_managed_lifecycle` (`WLK_BIN=... cargo test --test real_wlk_managed_lifecycle -- --ignored --nocapture`) passed on 2026-12-19 against `%LOCALAPPDATA%\Temp\opencode\wlk-venv\Scripts\wlk.exe`: free loopback port, CPU (`CUDA_VISIBLE_DEVICES=-1`), started in ~11 s, healthy `HTTP 200 status=ok ready=true backend=faster-whisper`, `Running (managed)`, stop, PID/health/port gone; also passed via auto-discovery without `WLK_BIN` (~17 s startup). `cargo test`, `cargo clippy --all-targets -- -D warnings`, and `cargo fmt --all -- --check` passed. The root real WLK speech test `real_whisperlivekit_speech_streams_partials_and_final` was re-verified the same day with the same WLK install (passed in ~17 s, three utterances with `Partial`/`Final`).
- **Remaining (not done):** making DeskDive send an allowed client event to reset peer idle timers; GPU/CUDA runtime setup and latency/quality benchmarking on the RTX 3060; owner desktop click-through (Block 6) of the new launcher UI; launcher does not install WLK or manage whisper.cpp/Ollama (control covers the configured WLK/Python command only).
