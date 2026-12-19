# Start here: try DeskDive + OpenCode

**Short version:** this fork adds a friendly setup wizard (a small desktop app called the **launcher**) that connects DeskDive to OpenCode and, optionally, lets you talk to it with your microphone. Everything on this page is done with your mouse in a browser, File Explorer, or by double-clicking the helper files included in the download — there are no commands to type or copy.

> **Honest heads-up: there is no one-click installer or prebuilt download yet, and this fork's launcher and helpers are Windows-only.** The fork has no GitHub Releases yet. Trying it today means downloading the `opencode` branch as a ZIP from GitHub, installing Rust with its normal installer, and double-clicking two helper files that build this fork's DeskDive and the launcher. That is free, but it is not a single click yet. If that sounds like too much, wait for a packaged build or open an issue and ask.

## Is this for me?

This guide is for you if:

- You want to try DeskDive with your OpenCode account, and maybe use your voice as input.
- You are on **Windows 10 or 11** and can download a ZIP, double-click files, and run normal desktop app installers.
- You do **not** need to type commands: every action here is a browser click, a double-click on a helper file, or a button in the wizard.

It may **not** be for you yet if you need a finished double-click installer, fully hands-free spoken conversation (spoken replies), or OpenCode's own hosted live voice (`gpt-live-1.1`), which the wizard can save but cannot launch yet (see [What works and what doesn't yet](#what-works-and-what-doesnt-yet)).

> **Windows only:** Windows 10/11 is the only tested and supported platform for this fork's launcher and helper files. Linux and macOS are **untested and unsupported** for this fork: there are no `.bat` helpers for them, the launcher build has not been verified there, and DeskDive's Linux audio backend uses external `arecord`/`aplay` tools that do **not** implement the `DESKDIVE_INPUT_DEVICE` microphone selector used by the launcher (that selector exists only in DeskDive's native Windows/macOS audio backend). Advanced readers can find technical platform notes in [README.md](README.md#launcher).

> **Important: use the `opencode` branch, not `main`.**
> On GitHub, the fork's default branch `main` is just a mirror of upstream DeskDive. All fork work — the launcher and patches — lives on the **`opencode`** branch: <https://github.com/zagart/desk-dive-opencode>.

### What this fork is

- **DeskDive** (<https://github.com/lymvista/DeskDive>) is a desktop assistant/agent. This fork (<https://github.com/zagart/desk-dive-opencode>) adds:
  - An onboarding **launcher** (`opencode/launcher/`) that walks you through: OpenCode API key → desktop model → voice source → microphone check → save and launch.
  - Two double-click Windows helpers in `opencode\launcher`: `build-deskdive.bat` builds this fork's DeskDive binary, and `launch.bat` builds/opens the launcher and creates a Desktop shortcut.
  - Small patches so DeskDive can talk to OpenCode endpoints, accept local live transcription from WhisperLiveKit (WLK), and honor a microphone you pick in the launcher.
- Technical details, file paths, and test notes live in [README.md](README.md). This page is the plain-language click guide.

## What you need

- [ ] A **Windows 10/11 PC** (Linux and macOS are untested/unsupported for this fork; see above).
- [ ] An internet connection.
- [ ] A **paid OpenCode API key**: an OpenCode account/workspace with an active **OpenCode Go subscription** or **prepaid Console balance**. OpenCode's free-tier chat models only work inside the OpenCode app — other tools receive HTTP 403 — so DeskDive and the launcher need a paid OpenCode key for the desktop model (Go is about $10/month; Console is pay-as-you-go from prepaid balance). Only if you choose External Gemini Live or External OpenAI Realtime do you also need that provider's key.
- [ ] **Rust 1.95 or newer**, installed from <https://rustup.rs> with its standard Windows installer — needed to build this fork's DeskDive binary and the launcher.
- [ ] **Several GB of free disk space** for the Rust builds. The first release builds can take several minutes.
- [ ] Optional, for voice input: a **microphone or headset**.
- [ ] Optional, for local live transcription: **Python 3** (installer from <https://www.python.org/downloads/windows/>) and **Git** (installer from <https://git-scm.com/download/win>), plus internet access for a one-time WhisperLiveKit install.

## Try it in 15 minutes

Once the one-time tools are installed, going through the wizard takes about 10 minutes. The first time, allow extra time for downloads, Rust builds, and (if you want local voice) the WhisperLiveKit install.

### 1. Download the fork (branch `opencode`)

Everything is downloaded in your browser — no Git needed for this step:

- **Direct ZIP link:** open <https://github.com/zagart/desk-dive-opencode/archive/refs/heads/opencode.zip> in your browser.
- **Or use GitHub's page:** open <https://github.com/zagart/desk-dive-opencode>, change the branch dropdown from `main` to **`opencode`**, click **Code → Download ZIP**, and save the file.

Then extract it in File Explorer: right-click the downloaded ZIP → **Extract All…** → choose a permanent folder (for example your Documents folder) → **Extract**. Open the extracted folder and find the `opencode\launcher` folder inside — the helper files live there. Keep the folder; the Desktop shortcut and helpers refer to it later.

> **Why build DeskDive ourselves?** The fork has no GitHub Releases yet. Upstream DeskDive does publish a v0.4.0 release, but that binary does not contain this fork's patches for OpenCode transport, WhisperLiveKit realtime transcription, or the launcher's microphone selection. Step 4 builds the correct fork binary from the ZIP you just downloaded.

### 2. Install Rust (one-time)

1. Open <https://rustup.rs> in your browser.
2. Download and run the Windows installer (`rustup-init.exe`). When it asks, accept the default option to proceed with the standard installation.
3. Wait for it to finish and close the installer window.
4. If a helper later says Rust/Cargo was not found, sign out and back in (or restart Windows) so new windows pick it up, then try the helper again.

Rust 1.95 or newer is required; the current installer from rustup.rs provides it.

### 3. Optional: install Python 3 and Git (only for local live transcription)

You can skip this step now and come back before using **Local live transcription (WebSocket)**. Both are ordinary Windows installers downloaded in your browser:

1. **Python 3:** open <https://www.python.org/downloads/windows/>, download the latest Python 3 Windows installer, and run it. On the first screen, tick **Add python.exe to PATH**, then click **Install Now** and finish.
2. **Git:** open <https://git-scm.com/download/win>, download the 64-bit Git for Windows Setup installer, run it, and accept the default options.
3. If the optional WhisperLiveKit helper later says Python 3 or Git is missing even though you just installed them, restart Windows and try it again.

### 4. Build this fork's DeskDive — double-click `build-deskdive.bat`

In File Explorer, open the unzipped folder → `opencode` → `launcher`. Double-click **`build-deskdive.bat`** ([launcher/build-deskdive.bat](launcher/build-deskdive.bat)).

- A window opens and builds this fork's DeskDive in release mode from the folder you downloaded. The first build downloads crates and compiles; it can take **several minutes** and needs several GB of free disk space. Do not close the window while it is working.
- When it succeeds, it shows the built binary path, `target\release\deskdive.exe`, and tells you the next step is to double-click `launch.bat`. The window stays open so you can read the result; press a key to close it.
- If Rust/Cargo is not found, the message points you to <https://rustup.rs>. Install Rust (step 2), restart Windows, and double-click `build-deskdive.bat` again.
- If the build fails, the window stays open with the Cargo error and common causes (disk space, Rust older than 1.95, network/proxy problems). Fix the cause and double-click it again. See [Troubleshooting](#troubleshooting) if you get stuck.

This helper produces the fork-patched `deskdive.exe` that the launcher prefers automatically, ahead of any installed upstream DeskDive.

### 5. Start the launcher — double-click `launch.bat`

In the same `opencode\launcher` folder, double-click **`launch.bat`** ([launcher/launch.bat](launcher/launch.bat)).

- The first run of `launch.bat` builds the launcher itself (this also takes a few minutes); every run opens the wizard window and creates the Desktop shortcut **DeskDive OpenCode** if it is missing (a deleted shortcut is recreated). Later you can double-click that Desktop shortcut or `launch.bat` again.
- It picks which DeskDive binary to use: the fork-built `target\release\deskdive.exe` from step 4 first, then `target\debug\deskdive.exe`, then an already-installed DeskDive at `%LOCALAPPDATA%\DeskDive\bin\deskdive.exe`. Running step 4 first ensures you get the fork-patched binary.
- If your system drive is short on space during builds, see the disk-space tip in [README.md](README.md#launcher) (advanced readers; not needed for a normal install).

### 6. Wizard screen 1: OpenCode API key

1. Type or paste your **OpenCode API key** into the key field. It must belong to a workspace with an OpenCode Go subscription or Console balance — free-tier OpenCode models do not work with DeskDive.
   - If you are signed in with the OpenCode CLI on this computer, the optional load button can read the key from `%USERPROFILE%\.local\share\opencode\auth.json`.
2. Wait a moment, or press **Validate key** / Enter. The wizard checks the key with OpenCode and loads the model catalog. Validation also starts automatically after a short pause.
3. External Gemini/OpenAI keys, if you choose those live sources, are entered on screen 2.

Your key is never shown in error messages and is never written into the config or launcher state files. See [Privacy and your API keys](#privacy-and-your-api-keys).

### 7. Wizard screen 2: desktop model, voice source, and microphone

**Desktop model.** Pick the model that will write replies and drive the desktop. `opencode-go/deepseek-v4.1-flash` is recommended when available: it uses your OpenCode **Go** allowance. Strictly OpenCode **Console** models bill your Console balance instead.

**Live source (voice).** You must choose one explicitly — on a fresh profile nothing is silently pre-picked.

| Choice | What it does | Launchable today? |
| --- | --- | --- |
| **None** | Text/desktop only, no voice | Yes |
| **Local live transcription (WebSocket)** | Recommended for trying voice input. Local speech-to-text via WhisperLiveKit (WLK); what you say becomes text for the desktop model. **Replies are text only — no spoken replies (no TTS).** | Yes (needs WLK, see below) |
| **Local compatible STT** | Voice input only via your own HTTP STT server; text replies | Yes (you run the server) |
| **External Gemini Live** | Full realtime voice conversation with your Gemini key (billed by Google) | Yes |
| **External OpenAI Realtime** | Full realtime voice conversation with your OpenAI key (billed by OpenAI) | Yes |
| **Local compatible realtime** | Full realtime voice with your own ws/wss OpenAI-Realtime-compatible server | Yes (you run the server) |
| **OpenCode live (`gpt-live-1.1`)** | Hosted OpenCode live voice, billed from Console balance (not the Go allowance) | **No — can be saved, but session launch is disabled** until the fork adds an `openai-live` adapter |

**If you choose Local live transcription (WebSocket):**

- Keep model `whisper-1` (WLK ignores the label) and the endpoint that auto-fills (default `ws://127.0.0.1:8000/v1`). No API key is needed unless you started WLK with a token.
- **Install WhisperLiveKit (one-time, optional helper).** The launcher finds WLK but does not install it. In File Explorer, open `opencode\launcher` and double-click **`install-wlk.bat`** ([launcher/install-wlk.bat](launcher/install-wlk.bat)). It needs **Python 3**, **Git**, and internet access (step 3). The helper installs WhisperLiveKit from the project's `main` branch (the older PyPI release is too old for the realtime endpoint) into `%USERPROFILE%\.local\share\whisperlivekit`. The first download can be large. A double-clicked helper window closes automatically when it finishes; if it disappears immediately and **Auto-detect** still finds nothing, confirm Python 3 and Git are installed (step 3), restart Windows, delete any partial `%USERPROFILE%\.local\share\whisperlivekit` folder in File Explorer, and double-click `install-wlk.bat` again. If an existing install is found it is left alone. Technical troubleshooting and manual details are in [README.md](README.md#local-live-transcription-with-whisperlivekit).
- In the **Local WhisperLiveKit server** panel:
  1. Click **Auto-detect** to find WLK. If it finds nothing, point the program path at `wlk.exe` (or choose **Python program** with prefix args `-m whisperlivekit` and the Python path).
  2. Defaults are backend `faster-whisper`, policy `localagreement`, model `base`, language `en`, host `127.0.0.1`, port `8000`. Change **language** if you are not speaking English. You can try a larger model (for example `small`) later if your computer is fast enough.
  3. **If Test/Start reports a CUDA or `cublas64_12.dll` error on a machine without a working CUDA setup**, type `CUDA_VISIBLE_DEVICES=-1` on its own line in the panel's **environment overrides** box (one `KEY=VALUE` per line) to force CPU.

  4. Click **Test** to check health, then **Start** to run the server. Watch the status (`Not configured` → `Stopped` → `Starting` → `Running`, or `Failed` with an error) and the log tail. **Stop** stops a server the launcher started. The log file is `%USERPROFILE%\.config\deskdive-opencode\logs\wlk.log`.

  You do not need to open any other window: the launcher starts and stops WLK for you and automatically adds the setting that keeps WLK from dropping a quiet session after about a minute.

**Microphone (shown whenever a live source other than None is selected):**

1. Choose **System default** (the resolved default device name appears when available) or pick your microphone/headset. Click **Refresh** after plugging something in.
2. Click **Start test**, speak normally, and watch the level readout and meter. Aim for **Good**.

   | Status | Plain meaning |
   | --- | --- |
   | **No signal** | Almost nothing is reaching the mic (muted, wrong device, or not connected). |
   | **Quiet** | Sound is there, but low — raise the OS input level/gain or move closer. |
   | **Good** | Healthy speaking level at normal distance (RMS -35 dBFS or higher, not clipping). |
   | **Clipping** | Too loud / near maximum (peak -1 dBFS or higher) — lower gain or move back. |

3. Click **Stop test** when done. A named microphone is remembered in launcher state (no secrets) and passed to DeskDive as `DESKDIVE_INPUT_DEVICE` when you launch on Windows. Choosing **System default** clears that override. (This selector is implemented in DeskDive's native Windows/macOS audio backend; it is not implemented by Linux's `arecord`/`aplay` backend, and Linux/macOS are unsupported for this fork.)

### 8. Wizard screen 3: review, save, and launch

Check the review screen: your choices, endpoints, file paths, credential names (never secret values), microphone, and the DeskDive binary (use **Re-scan binary** if needed). Then pick one:

- **Save only** — saves config, settings, and credentials without starting anything. The safest first click.
- **Save & launch → Console UI** — opens the DeskDive desktop console with the desktop config.
- **Save & launch → Agent session** — starts a DeskDive agent session with the desktop config. With local live transcription, the launcher makes sure WLK is healthy first and stops the WLK it started when DeskDive exits or the launcher closes.
- **Save & launch → Daemon start** — starts DeskDive's resident background daemon. With local live transcription, the launcher starts WLK and leaves it running after the launcher closes so the daemon can keep using it. **A daemon that is already running keeps its old microphone until you stop/restart it** (or restart it via the launcher).
- **Start live talk session** — only enabled for External Gemini Live, External OpenAI Realtime, and Local compatible realtime (disabled for OpenCode live and for the STT/transcription sources).

Click **Save & launch** (or **Save configuration** for Save only). Existing files that change are backed up first as `<file>.bak-<timestamp>`. If something fails, the error and DeskDive exit code appear inline.

## What you should see

- `build-deskdive.bat` reports **DeskDive was built successfully** with the path to `target\release\deskdive.exe`, and suggests double-clicking `launch.bat`.
- A small **3-step wizard window**: API key → desktop model + live source (+ microphone and local server panel when relevant) → review and launch.
- When local live transcription is configured: the server panel status moves from `Stopped` to `Starting` to `Running`, the **Test** button checks `/health`, and the log tail shows server output.
- A **Desktop shortcut** named **DeskDive OpenCode** is created on first Windows launch if it was missing.
- After saving, these files exist (`%USERPROFILE%` is your Windows home folder):

  | What | Where |
  | --- | --- |
  | DeskDive desktop config | `%USERPROFILE%\.config\deskdive\deskdive.toml` |
  | DeskDive live config (only for realtime live sources, or forward-looking OpenCode live) | `%USERPROFILE%\.config\deskdive\deskdive-live.toml` |
  | Launcher state (no secrets) | `%USERPROFILE%\.config\deskdive-opencode\onboarding.toml` |
  | WLK log | `%USERPROFILE%\.config\deskdive-opencode\logs\wlk.log` |
  | Stored credentials (managed by DeskDive, owner-only permissions) | `%USERPROFILE%\.config\deskdive\env` |

- When you reopen the launcher, your saved desktop model, live source/model/endpoint, WLK settings, and named microphone are restored. API key fields stay empty because keys are not stored in launcher state.
- With **Local live transcription**, what you say appears as transcribed text for the desktop model, and replies are **text** (or desktop actions) — there is no spoken reply.

## What works and what doesn't yet

| Area | What to expect today |
| --- | --- |
| **Installing** | No packaged installer or fork GitHub Release yet. Download the `opencode` branch ZIP in a browser, install Rust from rustup.rs, double-click `build-deskdive.bat`, then double-click `launch.bat` (which builds the launcher on first run). Upstream v0.4.0 release binaries do not include this fork's patches. |
| **OpenCode desktop model** | Pick from the validated catalog (chat models with image input and `chat-completions`). `opencode-go/deepseek-v4.1-flash` is recommended when available and bills the **Go allowance**; OpenCode **Console** models bill the **Console balance**. A paid OpenCode plan/balance is required. |
| **Free OpenCode tier** | **Not usable with DeskDive/launcher.** OpenCode's free-tier chat models only work inside the OpenCode app; other tools receive HTTP 403 even with a Console API key, and the launcher's Console catalog lists no free models. Use an OpenCode Go subscription or prepaid Console balance. |
| **Local live transcription (recommended voice path)** | Works with WhisperLiveKit (WLK) installed from git `main`. The launcher auto-detects, starts, health-checks, stops, and logs WLK for you. It is **STT voice input only**: your speech becomes text for the desktop model, and **replies are text only — no TTS / spoken replies**. |
| **OpenCode live (`gpt-live-1.1`)** | Can be selected and saved, but **`Start live talk session` stays disabled** until the fork adds an `openai-live` adapter (`gpt-live-1.1` uses OpenAI's newer Live API, not OpenAI Realtime). Billed from **Console balance**, not the Go allowance (`$0.05/min` active at time of research), and expected to be expensive. |
| **External Gemini Live / OpenAI Realtime / Local compatible realtime** | Full realtime live-talk sessions launch today. External providers bill you directly; local realtime needs your own compatible server. |
| **Local compatible STT** | Voice input only via an HTTP STT server; replies are text. |
| **WLK install** | Optional `install-wlk.bat` needs **Python 3 + Git + internet** and installs WhisperLiveKit from git `main` (PyPI 0.2.28 predates `/v1/realtime`). The launcher itself does not install WLK. The helper's skip and error paths are tested; a fresh network install on a clean machine has not been exercised end to end by the project yet. Double-click it to run the helper; the window closes when it finishes. |
| **Microphone** | Selector + live input-level test with `No signal` / `Quiet` / `Good` / `Clipping` status. A named mic is saved (no secrets) and passed via `DESKDIVE_INPUT_DEVICE` on Windows; System default clears it. The patch is in DeskDive's native Windows/macOS audio backend; Linux's `arecord`/`aplay` backend ignores it. **An already-running daemon keeps its old mic until restarted.** |
| **Platforms** | **Windows 10/11 is the only tested and supported platform** for this fork's launcher and helpers. Linux/macOS are untested/unsupported: no `.bat` helpers exist for them, the launcher build is unverified there, and Linux's external `arecord`/`aplay` audio backend does not implement `DESKDIVE_INPUT_DEVICE`. |
| **Performance** | Verified **CPU-only**; **GPU latency/quality is not benchmarked**. A first WLK start can take roughly 10+ seconds while the `base` model loads on CPU, and CPU transcription may lag behind speech. |
| **Readiness** | Early MVP. Automated tests cover config/state generation, credential redaction, microphone level logic, managed WLK lifecycle, and a real CPU WLK transcription stream; a full human click-through of the desktop wizard on a clean machine is still pending, so expect rough edges. |

**Costs at a glance:** the Go desktop model uses your paid OpenCode Go allowance (about $10/month); Console models and OpenCode-hosted realtime/transcription/speech models bill your prepaid OpenCode Console balance; External Gemini/OpenAI bill those providers; local WhisperLiveKit and microphone input use your own computer (no per-minute API fee, but the desktop model still needs a paid OpenCode key). OpenCode's free-tier models are not usable outside the OpenCode app.

## Privacy and your API keys

- **API keys are never written into TOML config files or launcher state.** DeskDive configs reference credential *names* only (for example `opencode_api_key`), never key values.
- The launcher hands each key privately to DeskDive's own credential store (the owner-only file `%USERPROFILE%\.config\deskdive\env`). The secret is not placed in visible commands, and captured output from DeskDive is redacted before it is shown.
- Launcher state (`%USERPROFILE%\.config\deskdive-opencode\onboarding.toml`) holds selections, endpoints, paths, WLK settings, and an optional microphone name — **no secrets**. Secret-looking environment variable names (`*KEY*`, `*TOKEN*`, `*SECRET*`, and similar) are rejected in the WLK panel.
- Saved selections restore when you reopen the launcher, but **key fields stay empty**; enter the key again (or use the auth.json load button). If you have already configured DeskDive's standard provider key environment variables on your PC, those take precedence over stored credentials.
- Errors never echo key values. Still, **never paste your API keys into GitHub issues**, screenshots, or log excerpts.

## Troubleshooting

### `build-deskdive.bat` says Rust/Cargo was not found, or the build failed

- Install Rust from <https://rustup.rs> with the standard installer (step 2), then restart Windows and double-click `build-deskdive.bat` again.
- If the build fails, read the error in the helper window. Check that Windows has several GB of free disk space, that Rust is 1.95 or newer (rerun the rustup installer from <https://rustup.rs> to update), and that your internet connection/proxy allows downloads.
- `build-deskdive.bat` only builds the fork's `target\release\deskdive.exe`. See [README.md](README.md#launcher) for advanced build-folder options.

### `launch.bat` does not open the wizard, or DeskDive is not found

- The first run of `launch.bat` builds the launcher before the wizard appears, which can take several minutes. If the build fails, its window stays open with the error. Make sure Rust from step 2 is installed and restart Windows if needed, then double-click `launch.bat` again.
- Make sure you ran step 4 (`build-deskdive.bat`) first. If the wizard opens but cannot find DeskDive, press **Re-scan binary** on screen 3; check that `target\release\deskdive.exe` exists in the unzipped fork folder (File Explorer). Advanced binary lookup options are in [README.md](README.md#launcher).
- If saving or launching fails, read the inline error and DeskDive exit code. Key values are never printed.

### No microphone listed, or the test says `No signal`

- Make sure the microphone (or headset) is plugged in and enabled, and allow microphone access in Windows: **Settings → Privacy & security → Microphone**. Then click **Refresh**.
- For `No signal` (peak below -60 dBFS): check the hardware mute switch/button, the OS input level, and that you picked the device you are actually speaking into. If you use **System default** and changed the Windows default device, click **Refresh**. Close other apps that may be using the microphone exclusively, then retry.
- If a saved named device was unplugged or renamed, launch reports `Configured input device not found: <name>`. Pick an available device (or **System default**) and save again.
- For `Quiet` or `Clipping`, adjust the Windows input level/gain or your distance from the mic until the test shows `Good` without clipping.
- Microphone selection by name is a Windows/macOS native audio feature in DeskDive; Linux's `arecord`/`aplay` backend does not implement it, and Linux/macOS are unsupported for this fork.

### WhisperLiveKit is missing / Auto-detect finds nothing

- In File Explorer, open `opencode\launcher` and double-click `opencode\launcher\install-wlk.bat` again (needs Python 3, Git, and internet — step 3). Its window closes when it finishes; if it vanishes immediately, confirm Python 3 and Git are installed, restart Windows, and retry.
- After the helper runs, check in File Explorer that `%USERPROFILE%\.local\share\whisperlivekit\Scripts\wlk.exe` exists, then click **Auto-detect** again.
- Already installed elsewhere? Enter the path manually (`wlk.exe`), or choose **Python program** with prefix args `-m whisperlivekit` and the Python path. Auto-detect looks in the default helper install folder plus common virtual-environment locations.
- If the server reports `404` or `unsupported_event` on `/v1/realtime`, the WLK install is too old (PyPI 0.2.28 predates the realtime endpoint). Delete `%USERPROFILE%\.local\share\whisperlivekit` in File Explorer, double-click `install-wlk.bat` again, then click **Auto-detect**.
- If the server disconnects after a quiet pause with `session_idle_timeout`, start the server with the panel **Start** button instead of starting it separately; launcher-managed starts always add the quiet-session setting.
- Technical helper error codes and manual details are in [README.md](README.md#local-live-transcription-with-whisperlivekit).

### CUDA or cuBLAS error when starting WLK

If **Test** or **Start** reports a CUDA/cuBLAS error (for example `cublas64_12.dll` missing or a ctranslate2 CUDA failure), type this on its own line in the local server panel's **environment overrides** box (one `KEY=VALUE` per line):

`CUDA_VISIBLE_DEVICES=-1`

This forces CPU. The project verified transcription and the managed-lifecycle test on CPU only; GPU latency has not been benchmarked.

### Port 8000 is already in use / "wrong server" at the health URL

- If a healthy WhisperLiveKit process already answers the health URL (`http://127.0.0.1:8000/health`), the launcher reuses it as an external server and will not stop or detach it.
- If something answers there but is unhealthy, the launcher refuses to start another WLK on that address. Use **Test** to inspect `/health`, choose another port in the panel (the endpoint follows, e.g. `8001`), or stop the other program and retry. If you edit the endpoint manually, it must match the server's host and port.

### It ignores me, misses words, or transcribes the wrong thing

- First check the microphone test shows **Good** (not `No signal`/`Quiet`) and the server status is **Running**.
- The default WLK model is `base`, which is small and fast but can mishear accents, names, and technical words. In the server panel, try a larger model such as `small` (or `medium` if your computer is fast enough) and stop/start the server. Larger models are usually more accurate but slower on CPU. Make sure **language** matches what you are speaking (`en` by default).
- Speak clearly near the mic, reduce background conversations/noise, and use **System default** or the specific device you are speaking into. Background chatter picked up by the mic can also be transcribed.
- Local live transcription is speech-to-text input for the desktop model only. It sends recognized speech as text and the assistant replies in text; there is no spoken reply. If the assistant does not act on what you said, say it as a clear full sentence and check what text DeskDive received.

### First start is slow, or transcription lags

- The first WLK start has to load the model before it is healthy. In project testing, starting the `base` model on CPU took about 11 seconds before it was healthy. Wait for **Running** and check the log tail if it fails.
- First-time Rust builds (DeskDive via `build-deskdive.bat` and the launcher via `launch.bat`) and the first WhisperLiveKit download are also slow one-time steps.
- Once running, CPU transcription can lag behind speech. `CUDA_VISIBLE_DEVICES=-1` forces CPU (useful to avoid CUDA errors), but GPU performance has not been benchmarked. If latency is a problem, use a smaller model (`base` or smaller) and close heavy apps.
- If startup fails, check **Last error**, the panel **Server log tail**, and `%USERPROFILE%\.config\deskdive-opencode\logs\wlk.log`.

### The "Start live talk session" button is disabled

- If your live source is **None**, **Local live transcription**, or **Local compatible STT**: live talk is intentionally disabled. Local live transcription/STT are voice-*input* paths for the desktop model with text replies — use **Save & launch → Agent session**, **Console UI**, or **Daemon start** instead.
- If your live source is **OpenCode live (`gpt-live-1.1`)**: it can be saved, but launching is disabled until the fork adds an `openai-live` wire adapter. For full two-way live voice today, choose **External Gemini Live**, **External OpenAI Realtime**, or **Local compatible realtime**.

### A running daemon still uses my old microphone

An already-running DeskDive daemon keeps its previous input device until it is restarted. Stop and restart the daemon (or restart it via the launcher) after changing the microphone or saving a new device. A newly started daemon receives the selected device through `DESKDIVE_INPUT_DEVICE` on Windows.

## Where to ask for help or report an issue

- **GitHub Issues on the fork:** <https://github.com/zagart/desk-dive-opencode/issues> — the best place for launcher bugs, setup problems, and feature requests for this fork. Include:
  - your Windows version and which helper/step failed,
  - the exact error text from the helper window or wizard,
  - the log tail or `%USERPROFILE%\.config\deskdive-opencode\logs\wlk.log` if it is voice/WLK related.
  - **Never include API keys.** Remove or blur them from screenshots and log excerpts.
- **Technical reference:** [README.md](README.md) (full launcher options, files written, live-talk matrix, WLK install/manual steps, local transcription alternatives, tests).
- **Upstream DeskDive:** <https://github.com/lymvista/DeskDive> — for DeskDive itself rather than this fork's launcher. Issues specific to this fork belong in the fork's issue tracker.

This is an early, additive fork — clear reports with exact messages help a lot.
