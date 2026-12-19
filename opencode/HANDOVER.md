# Handover — desk-dive-opencode

**Status:** fresh session handover. Fork exists, branch created, first minimal upstream patch is committed on `opencode` and tested (`opencode_inference_endpoints_send` passes). Launcher not started yet.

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
- `opencode/HANDOVER.md` added. `opencode/` otherwise empty; no launcher code yet.

## Planned launcher design (not implemented yet)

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

## Next steps

1. Start with the launcher: verify branch/remote state, run `cargo fmt --all --check` and `cargo clippy --locked --all-targets -- -D warnings` if needed. Consider verifying a tiny DeskDive standalone run using a temp config pointing `opencode_desktop` at the Go endpoint with `credential_name` to prove the header patch works end-to-end.
2. Create the `opencode/launcher` egui crate (catalog, config, deskdive helpers, UI), add unit tests for catalog filtering + TOML generation, compile/test on Windows (`cargo test`, `cargo build --release` inside `opencode/launcher`; note first build fetches eframe/egui and takes a while).
3. Run launcher against the real key to verify catalog fetch, config generation, credential storage, and launching `deskdive ui`/`daemon start` with the generated config. Do not print the key.
4. Write `opencode/README.md` (fork purpose, branch model, upstream sync steps, launcher build/run, live-talk matrix/limitations, pricing note that OpenCode realtime/speech/TTS bill Console balance, not Go allowance). Push `opencode` branch; optionally set fork default branch to `opencode` (`gh repo edit zagart/desk-dive-opencode --default-branch opencode`).
5. Follow-up fork patch (separate, after launcher MVP): implement `openai-live` wire adapter for `gpt-live-1.1` OR STT+TTS pipeline for local/external voice; update `deskdive-live.toml` generation once supported.

## Copy-paste prompt for fresh session

> Continue work on `D:\Repositories\desk-dive-opencode` (GitHub fork `zagart/desk-dive-opencode` of `lymvista/DeskDive`). Read `opencode/HANDOVER.md` first; it records the agreed direction, verified OpenCode API facts, and current state. Current branch is `opencode`; the minimal `x-opencode-session`/User-Agent transport patch is already committed and tested. Now build the standalone `opencode/launcher` egui onboarding app described in the handover: screen 1 OpenCode key validation, screen 2 desktop model + explicit live-talk source/model selection (OpenCode live, external Gemini/OpenAI Realtime, local compatible realtime/STT, or none), screen 3 save config + credentials via DeskDive CLI and launch. Keep the fork additive/minimal against upstream, add tests/docs, verify against the real key without printing it, commit and push on `opencode`. Do not carry the older prototype changes from `D:\Repositories\deskdive-app`.
