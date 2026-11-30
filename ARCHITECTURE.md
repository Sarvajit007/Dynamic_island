# SelaBar — System Architecture, Data Schemas & Engineering Invariants

> Permanent technical reference for `SelaBar` (`desknotch-rust`, Windows native Rust + Direct2D + Win32 dynamic notch & desktop AI companion). Keep this file updated whenever data schemas, registry keys, rendering lifecycles, or agent rules change. **Never commit API keys, tokens, or personal endpoints to this file.**

---

## 1. High-Level Architecture & Binaries

SelaBar is a single-repo Rust workspace producing two Windows GUI binaries and one helper diagnostic binary (`Cargo.toml`):

| Binary / Crate | Path | Purpose |
|---|---|---|
| `selabar_lib` | `src/lib.rs` | Core runtime: single-instance mutex, backend thread wiring, `NotchApp`, Direct2D overlay host |
| `SelaBar.exe` | `src/main.rs` | Main tray/notch executable (`windows_subsystem = "windows"`). Supports `--uninstall` and `--uninstall-silent` CLI flags |
| `SelaBar-Setup.exe` | `src/bin/setup.rs` | Self-extracting dark-obsidian Direct2D installer (`--features setup-payload` embeds compressed `SelaBar.exe`, embedded `logo.png` & app icon, Windows dark titlebar, inline completion screen, `--silent`/`--dir` CLI support), registers Uninstall/App Paths/Start Menu/Desktop/Autostart |
| `toast_probe` | `src/bin/toast_probe.rs` | Dev diagnostic utility for inspecting Windows notification database (`wpndatabase.db`) |

### Module Directory Map

```text
src/
├── main.rs                  # Entrypoint, --uninstall CLI handling, launches selabar_lib::run()
├── lib.rs                   # Single-instance mutex, startup autostart sync, Tokio runtime, background pollers
├── events.rs                # UiEvent enum (incl. OutsideClick), UiSender (crossbeam + WM_APP_WAKE), shared DTOs, WM_APP_* IDs
├── state.rs                 # Settings schema, defaults/migrations, clock format helpers (format_hhmm_str), store record structs
├── backend/
│   ├── store.rs             # Atomic JSON persistence (%APPDATA%\SelaBar\store.json) + DPAPI key helpers
│   ├── crypto.rs            # Windows DPAPI CryptProtectData / CryptUnprotectData sealing for API keys
│   ├── installer.rs         # Per-user install/uninstall, HKCU Uninstall & App Paths registry, .lnk shortcuts
│   ├── updater.rs           # GitHub Releases auto-check (API + rate-limit-free redirect fallback) & installer download
│   ├── display.rs           # Multi-monitor enumeration, DPI/notch scaling, MyDockFinder Z-order & Y-top lock
│   ├── click_through.rs     # Per-rect WS_EX_TRANSPARENT hit-test poller, OutsideClick detection, top-band CursorMoved filtering
│   ├── window_watcher.rs    # Fullscreen hide, modern browser tuck (Chrome/Edge/Zen/Arc/Ardia/Dia/etc.), 5s-cached SafeExamBrowser detection
│   ├── privacy.rs           # Real-time mic (thread-local CoreAudio enumerator) + camera (MediaFoundation callback + throttled ConsentStore)
│   ├── smtc.rs              # Windows SMTC watcher (cached SessionManager, change-only thumbnail decode, debounced play/pause)
│   ├── audio_out.rs         # CoreAudio output device enumeration, master volume, default endpoint switching
│   ├── lrc.rs               # Synced lyrics fetcher (LRCLIB + NetEase fallback) & LRC timestamp parser
│   ├── notif.rs             # Windows Notification Listener (mtime+WAL-gated wpndatabase.db SQLite watcher, WhatsApp/VoIP detection)
│   ├── clipboard.rs         # Clipboard history watcher + image/text capture
│   ├── screenshot.rs        # Screenshot folder watcher + silent BitBlt full-screen capture to cache for Ctrl+Alt+Z AI analysis
│   ├── drop_target.rs       # OLE IDropTarget for drag-and-drop onto Files/Shelf/Chat
│   ├── ocr.rs               # Windows WinRT Media.Ocr screen-region text extraction
│   ├── ui_auto.rs           # Windows UI Automation browser/app snapshot, RuntimeId anti-shift click, fill/select/scroll
│   ├── web.rs               # Parallel web search (DuckDuckGo HTML/Lite/Instant race + URL reader)
│   ├── rates.rs             # AI usage limit probes (Claude / Codex local logs)
│   ├── approval_gate.rs     # Internal async approval gate + agent completion chime
│   ├── pipe_server.rs       # Named Pipe IPC (`\\.\pipe\SelaBarApproval` / legacy) for external tool approvals
│   ├── system.rs            # ShellExecute, autostart, battery/CPU/RAM, VoIP scan, app index, smart app-first meeting join (Teams/Zoom/Meet)
│   ├── win.rs               # Low-level Win32 helpers (battery, paste target, working set trim)
│   └── logfile.rs           # Rotating `%APPDATA%\SelaBar\selabar.log` appender (256 KB cap)
├── logic/
│   ├── router.rs            # Multi-provider AI client (pooled HTTP, loopback no-proxy, 90s timeout, rate-limit cooldown, tool loop)
│   ├── harness.rs           # Agent tool execution, Auto vs Manual safety classifier, PowerShell/browser/app/web dispatch
│   ├── executor.rs          # High-level Voice / Ask / Chat orchestration, STT->LLM->TTS loop, goodbye exit detection
│   ├── intent.rs            # Fast local intent router (open app/URL, media, volume, timer, reminder, focus, calendar)
│   ├── ask.rs               # Local instant answers (date/time, inline iPhone-style '=' math evaluator `eval_inline_math`, macOS Spotlight app launcher `match_spotlight_app`, conversions, Indonesian date formatter)
│   ├── lyrics.rs            # Timeline extrapolation, seek-lock, LRC active-line index, per-track offset store
│   ├── memory.rs            # Persistent user memory snippets (`dnMemory`) injected into AI context
│   └── holidays.rs          # Indonesian national holiday lookup table for Calendar tab
├── voice/
│   ├── mod.rs               # VoiceManager coordinating Mic, VAD, Whisper STT, Edge/SAPI TTS, Hotkeys
│   ├── mic.rs               # cpal audio input capture (mono 16 kHz resampling, live RMS meter, unlimited duration)
│   ├── vad.rs               # Voice Activity Detection (1.5s silence for Live Voice, 3.0s for Dictate)
│   ├── whisper.rs           # Local whisper-cli detection (nested Release/, ggml-*.bin, >=20 MB guard, CUDA->CPU fallback)
│   ├── downloader.rs        # Whisper runtime & model downloader (3x retry, Content-Length check, Defender rename retry, tar/PS unzip)
│   ├── edge_tts.rs          # Microsoft Edge Neural TTS WebSocket client + symphonia MP3 decode
│   ├── tts.rs               # Unified TTS queue: preferred neural voice -> Edge fallback -> Windows WinRT/SAPI offline fallback
│   ├── dsp.rs               # Post-synthesis vocal DSP warmth/limiter
│   └── hotkey.rs            # Global Win32 RegisterHotKey manager + dynamic Escape capture
└── ui/
    ├── window.rs            # Win32 WS_EX_LAYERED host, DIB surface, dirty-band UpdateLayeredWindowIndirect, WM_ACTIVATE close, adaptive timer
    ├── d2d.rs               # Direct2D ID2D1DCRenderTarget + DirectWrite Geist font engine + cached brushes/layouts/bitmaps
    ├── mod.rs               # NotchApp state machine, spring physics, event dirty gating, idle tick, frame cadence scheduler
    ├── closed_strip.rs      # Closed 30px notch / 32px floating Island (hardware moments, call bar, focus bar, music/lyrics/equalizer, 24h/12h clock, privacy dots)
    ├── top_bar.rs           # Expanded top tab bar (Notch mode) & bottom-center dot->logo hover dock (Island mode)
    ├── popups.rs            # Overlay popups (Notch or floating Island): minimalist Ask pill (mascot + live '=' math + 4-dot loader), Voice, Approval, Notification/Call, Reminder, Capture, WhisperSetup, CalendarAlert
    ├── companion.rs         # Animated SVG companion mascot renderer (ghost, cat, blob, clover, droid, alien, cloud, custom photo)
    ├── icons.rs             # Embedded Lucide SVG icon set rasterized via usvg/resvg/tiny-skia
    ├── particles.rs         # Ambient particle buffers for status/AI usage cards
    ├── widgets.rs           # HitRegistry, TextInputState, ScrollState, switches, segmented controls, pill/icon buttons
    └── tabs/
        ├── home.rs          # Glance cards (Companion, Music, Tasks, Status, AI Usage, Clock) + Desk (Focus & Reminders)
        ├── music.rs         # Compact Music tab, non-truncating adaptive/wrapped synced lyrics, title/artist marquee, album tint, Audio Output Device picker popover
        ├── files.rs         # Shelf, Clipboard history, Pinned files, File search
        ├── calendar.rs      # Monthly calendar grid, Indonesian holidays, daily agenda + quick-add
        ├── conversation.rs  # Persistent Chat AI tab with command execution pills, image attachment, live thinking state
        ├── notifs.rs        # Notification center with inline reply, DND toggle, time formatting
        └── settings.rs      # 5-section Settings (Notch, Companion, Voice, Layout, General), GitHub repo links, Updater UI
```

---

## 2. Filesystem & Windows Registry Map

### Persistent Paths

| Location | Purpose |
|---|---|
| `%LOCALAPPDATA%\Programs\SelaBar\SelaBar.exe` | Default per-user install location created by `SelaBar-Setup.exe` |
| `%APPDATA%\SelaBar\store.json` | Primary JSON state store (written atomically via `store.json.tmp` -> rename) |
| `%APPDATA%\SelaBar\selabar.log` | Diagnostic log (startup, updater, AI endpoint errors, Whisper, calls; capped at 256 KB) |
| `%APPDATA%\SelaBar\notch-tuck.log` | Tuck/expand transition log (capped at 256 KB) |
| `%APPDATA%\SelaBar\whisper\bin\` | Downloaded `whisper-cli.exe` + DLLs (CUDA or CPU backend) |
| `%APPDATA%\SelaBar\whisper\models\` | Downloaded GGML model (`ggml-small.bin` / `ggml-*.bin`, must be `>= 20 MB`) |
| `%TEMP%\SelaBar-Update\` | Temporary folder for auto-updater installer downloads (`.part` -> verified MZ `.exe`) |
| `%APPDATA%\Microsoft\Windows\Start Menu\Programs\SelaBar.lnk` | Start Menu shortcut |
| `%USERPROFILE%\Desktop\SelaBar.lnk` | Optional Desktop shortcut |

Legacy migration paths automatically imported on first launch if `%APPDATA%\SelaBar\store.json` does not exist:
- `%APPDATA%\DeskNotchNative\store.json`
- `%APPDATA%\DeskNotch\desknotch-store.json`
- `%APPDATA%\DeskNotch\store.json`

### Windows Registry Keys (`HKCU`)

| Registry Path | Value / Behavior |
|---|---|
| `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\SelaBar` | `DisplayName`, `DisplayVersion`, `Publisher`, `InstallLocation`, `DisplayIcon`, `UninstallString` (`"...\SelaBar.exe" --uninstall`), `QuietUninstallString`, `URLInfoAbout` (`https://github.com/kyyyyraa/SelaBar`), `EstimatedSize`, `NoModify=1`, `NoRepair=1` |
| `HKCU\Software\Microsoft\Windows\CurrentVersion\App Paths\SelaBar.exe` | Default = full exe path, `Path` = install directory |
| `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` | `SelaBar` = `"<current_exe_path>"` (synced at startup in `lib.rs` to match `settings.startOnBoot`; removes legacy `DeskNotch` entry) |
| `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run` | Cleared/reset for `SelaBar` whenever `set_start_on_boot(true)` runs so Windows Task Manager never silently blocks autostart |

### Single-Instance & IPC
- **Single-instance Mutex**: `Local\SelaBar_SingleInstance_Mutex` (`lib.rs`)
- **Overlay Window Class**: `SelaBarOverlayWnd` (title `"SelaBar"`)
- **Custom Window Messages (`events.rs`)**:
  - `WM_APP_WAKE` (`WM_APP + 1`) — wake UI thread on background `UiEvent`
  - `WM_APP_SYNC_ZORDER` (`WM_APP + 2`) — marshal MyDockFinder Z-order & Y-top lock onto UI thread
  - `WM_APP_TRAY_QUIT` (`WM_APP + 99`) — clean quit signal

---

## 3. Data Schema (`%APPDATA%\SelaBar\store.json`)

Top-level JSON keys stored in `store.json`:

| Top-Level Key | Rust Type (`state.rs`) | Description |
|---|---|---|
| `settings` | `Settings` | All user preferences and DPAPI-sealed API credentials (see table below) |
| `todos` | `Vec<TodoItem>` | `{ id: String, label: String (alias "text"), done: bool }` |
| `reminders` | `Vec<ReminderItem>` | `{ id: String, at: i64 (alias "due", unix ms), message: String (alias "text"), fired: bool }` |
| `calendarEvents` | `Vec<CalendarEvent>` | `{ id, title, date ("YYYY-MM-DD"), time ("HH:MM"), at (unix ms), endAt, note }` |
| `clipboardHistory` | `Vec<ClipboardEntry>` | `{ id, kind ("text"\|"image"\|"link"), text, dataUrl, at, pinned }` |
| `pins` | `Vec<PinnedFile>` | `{ id, path, name, isDir, at }` |
| `shelf` | `Vec<ShelfItem>` | `{ id, path, name, isDir, size, at }` |
| `dnConvo` | `Vec<ConvoEntry>` | Active session message mirror: `{ role ("user"\|"assistant"), text, at, cmd?, cmd_ok? }` |
| `dnSessions` | `Vec<ChatSession>` | Isolated Chat/Ask sessions (`id`, `title`, `created_at`, `updated_at`, `entries`, `interrupted?: InterruptedCheckpoint` with 6h TTL; auto-migrated from legacy `dnConvo`) |
| `dnActiveSessionId` | `String` | Currently active session ID (defaults to `"s-default"` or first session) |
| `dnNotifList` | `Vec<NotifEntry>` | `{ id, app, rawApp, title, body, launch, profile, site, jid, at, read, chat, logo, actions, inputs }` |
| `dnSearchResults` | `Vec<Value>` | Cached recent file search results |
| `dnMemory` | `Vec<Value>` | Persistent assistant memory notes (`logic/memory.rs`) |
| `focusLog` | `Vec<FocusLogEntry>` | `{ at: i64, minutes: i32 }` |
| `lyricOffsets` | `Map<String, i64>` | Per-track LRC timing offsets (keyed by normalized `artist|title`) |
| `lyricsOnClosed` | `bool` | Legacy mirror synced alongside `settings.lyricsOnClosed` |
| `photo` | `String` | Custom companion avatar image path or data URL |

### `Settings` Object Schema (`#[serde(rename_all = "camelCase")]`)

| JSON Key | Type | Default | Notes / Migrations |
|---|---|---|---|
| `showMusic` | `bool` | `true` | Show Now Playing card on Glance |
| `lyricsOnClosed` | `bool` | `true` | Show active lyric line in closed notch strip while playing |
| `showTasks` | `bool` | `false` | Show Tasks card on Glance |
| `showAvatar` | `bool` | `true` | Show Companion card on Glance |
| `showFocus` | `bool` | `false` | Forced `false` in `apply_migrations()` (Focus lives on Desk tab) |
| `showAiUsage` | `bool` | `true` | Show Claude/Codex limit card on Glance |
| `showStatus` | `bool` | `false` | Show Mic/Cam/Battery/CPU/RAM card on Glance |
| `ambientVideo` | `bool` | `true` | Enable Music/Glance ambient album-color glow |
| `albumTint` | `bool` | `true` | Tint notch accent from active album art |
| `startOnBoot` | `bool` | `true` | Synced with `HKCU\...\Run\SelaBar` on startup & toggle |
| `notchStyle` | `String` | `"black"` | `"black"` \| `"glass"` (legacy `"translucent"` -> `"glass"`, forces `hideInScreenshots=true`) |
| `shellMode` | `String` | `"notch"` | `"notch"` (top-flush concave ears) \| `"island"` (borderless pure-black `#000000` floating 4-corner Dynamic Island at `y=10px`, all popups as Island, expand-downward hover tab dock, 2-finger trackpad horizontal tab slide, and `120×4px` flush browser tuck) |
| `dockSide` | `String` | `"bottom"` | Layout metadata |
| `dockSize` | `String` | `"default"` | Layout metadata |
| `notchSize` | `String` | `"default"` | `"small"` (0.86x) \| `"default"` (1.0x) \| `"large"` (1.14x) |
| `timeFormat` | `String` | `"24h"` | `"24h"` (e.g. `22:15`) \| `"12h"` (e.g. `10:15 PM`) — applied to all clocks |
| `hiddenViews` | `Vec<String>` | `[]` | Hidden top-bar tab IDs |
| `collapsedRight` | `String` | `"time"` | Closed-strip right-side slot preference |
| `catchScreenshots` | `bool` | `true` | Pop open Capture card on new screenshot |
| `avatar` | `String` | `"ghost"` | `"ghost"` \| `"cat"` \| `"blob"` \| `"clover"` \| `"droid"` \| `"alien"` \| `"cloud"` \| `"photo"` |
| `companionMode` | `String` | `"time"` | `"time"` \| `"calendar"` \| `"focus"` |
| `companionSleeps` | `String` | `"auto"` | `"auto"` \| `"never"` \| `"always"` |
| `focusMinutes` | `i32` | `25` | Accepts float/string safely via `de_i32_from_num` |
| `hiddenLimits` | `Vec<String>` | `[]` | Hidden AI usage meters |
| `selectedDisplayId` | `String` | `"primary"` | `"primary"` \| `"all"` \| Windows `\\.\DISPLAYx` device ID |
| `hideOnFullscreen` | `bool` | `true` | Hide notch over fullscreen games/videos (disabled if SafeExamBrowser detected) |
| `tuckForBrowsers` | `bool` | `false` | Shrink notch to 6px hairline over browsers so tabs stay reachable |
| `hideInScreenshots` | `bool` | `false` | Applies `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` |
| `dnd` | `bool` | `false` | Suppresses notification/call/calendar popups |
| `dnVoiceEnabled` | `bool` | `false` | Spoken TTS replies enabled |
| `ttsVoice` | `String` | `"auto"` | `"auto"` \| `"edge:<VoiceName>"` \| `"win:<VoiceName>"` \| `"offline"` |
| `dnSttEnabled` | `bool` | `true` | Local Whisper speech-to-text enabled |
| `dnExtrasAi` | `bool` | `true` | Chime & completion alerts for AI tasks/reminders |
| `hotkeyVoice` | `String` | `"Ctrl+Alt+V"` | Live Voice session hotkey |
| `hotkeyDictate` | `String` | `"Ctrl+Alt+D"` | Dictation-to-active-app hotkey |
| `hotkeyAsk` | `String` | `"Ctrl+Alt+C"` | Quick Ask popup hotkey |
| `hotkeyChat` | `String` | `"Alt+C"` | Open Chat AI tab hotkey |
| `hotkeyScreenAi` | `String` | `"Ctrl+Alt+Z"` | Silent fullscreen capture directly sent to Chat AI (`screen-ai-*.png` in cache) |
| `dnRouterBaseUrl` | `String` | `""` | **Must stay empty on fresh install** (placeholder UI hints `http://127.0.0.1:11434`) |
| `dnRouterKeySealed` | `String` | `""` | DPAPI-encrypted Local Router API key (plaintext `dnRouterKey` auto-migrated & stripped) |
| `dnRouterModel` | `String` | `""` | Local Router model ID (also optional `dnRouterVoiceModel`, `dnRouterConvoModel`) |
| `dnGeminiKeySealed` | `String` | `""` | DPAPI-encrypted Google AI Studio Gemini API key |
| `dnGeminiModel` | `String` | `""` | Defaults to `gemini-2.5-flash` when blank |
| `dnOpenaiBaseUrl` | `String` | `""` | OpenAI-compatible base URL (OpenAI, Groq, OpenRouter, DeepSeek, etc.) |
| `dnOpenaiKeySealed` | `String` | `""` | DPAPI-encrypted OpenAI-compatible API key |
| `dnOpenaiModel` | `String` | `""` | Defaults to `gpt-4o-mini` when blank |
| `dnAiPrimaryProvider` | `String` | `"auto"` | `"auto"` \| `"router"` \| `"gemini"` \| `"openai"` |
| `dnAiAccessMode` | `String` | `"auto"` | `"auto"` (low-risk actions auto-approved) \| `"manual"` (asks before every action) |

Unknown keys in `settings` are preserved via `#[serde(flatten)] pub extra: HashMap<String, Value>`, and `Settings::from_value` performs field-by-field fallback so one corrupt legacy key never wipes all user toggles.

---

## 4. Rendering, Z-Order & CPU Optimization Pipeline

### Layered Direct2D Window (`src/ui/window.rs`, `src/ui/d2d.rs`, `src/ui/mod.rs`)
1. **DIB + Dirty-Band Rendering**:
   - Window canvas is logical `1140×410 * eff_scale` (`eff_scale = monitor_dpi_scale * notch_ui_scale`), centered at `y = monitor.phys_y`.
   - `d2d.begin_frame_region(hdc, phys_w, bind_bottom_phys, scale)` binds ONLY the top `[0..phys_w, 0..bind_bottom_phys)` strip of `mem_dc`.
   - When closed (`!is_open && !popup && sp_h <= 34`), `predicted_dirty_bottom` is `64.0` DIP in Notch mode or `76.0` DIP in Island mode (~5.4×–11× fewer cleared/composited pixels), uploaded via `UpdateLayeredWindowIndirect` with `prcDirty`. If an event expands the notch mid-frame, a clean full-height repaint runs once with transient click triggers cleared.
2. **Tiered Adaptive Frame Cadence (`FrameDirectives::frame_interval_ms`)**:
   - **16 ms (~60 FPS)**: All open-notch / popup / spring / active interaction states (`shown_open || spring_anim || hardware_moment || close_after_ms || voice/ask/thinking`), ensuring tab switches, Reminder card drawers, bell swing, clock pulse, and particles stay completely fluid.
   - **55 ms (~18 FPS)**: Closed-strip passive animations (3-bar equalizer during media/livestream playback, active call timer, focus timer) paired with `64 DIP` top-strip dirty upload.
   - **1000 ms + Idle Skip**: Closed & idle — `on_idle_tick(now_ms)` runs lightweight 1s background housekeeping (reminders, calendar alerts, minute check, 10s idle cache/working-set trim) and **skips D2D + `UpdateLayeredWindow` completely** unless visual state or clock minute changed.
   - **Instant Close**: Clicking outside an unpinned open notch (`UiEvent::OutsideClick`) or losing window activation (`WM_ACTIVATE(WA_INACTIVE)`) closes it immediately; hover-away closes after `450ms`.
3. **Background Poller Discipline**:
   - `click_through.rs`: Only sends `UiEvent::CursorMoved` while pointer is near the top notch band (plus one exit event), only detects `OutsideClick` while `notch_open` is true, and never engages left-button `release_grace` for clicks started outside the notch.
   - `smtc.rs`: Reuses `GlobalSystemMediaTransportControlsSessionManager`; compares track/play signature **before** reading/decoding album art thumbnails; deduplicates `SmtcPosition` events when paused.
   - `privacy.rs`: Caches `IMMDeviceEnumerator` thread-locally, skips unused microphone ConsentStore registry walks when `recent_secs == 0` (CoreAudio is sole live ground truth), and relies on event-driven MediaFoundation `IMFSensorActivityMonitor` for camera with webcam registry fallback throttled to every 4th poll (~4.4s).
   - `system.rs`: `poll_voip_call_window()` filters `EnumWindows` titles before calling `OpenProcess` / `QueryFullProcessImageNameW`.
   - `notif.rs` & `screenshot.rs`: Gate SQLite `wpndatabase.db` + `-wal` opens and `read_dir` scans on file/directory metadata signatures (`len` + `modified`).
   - `window_watcher.rs`: Polls foreground every `450ms`; caches `exam_app_running()` (`CreateToolhelp32Snapshot`) to every `5s` (instant on foreground match).
   - `display.rs`: `WM_APP_SYNC_ZORDER` runs every `500ms` on the UI thread; short-circuits non-top/small windows before `DwmGetWindowAttribute` + `GetClassNameW`; enforces `HWND_TOPMOST` + `y == monitor.top` in `WM_WINDOWPOSCHANGING` and beats MyDockFinder via silent `NOTOPMOST -> TOPMOST` re-insert when needed.

---

## 5. Voice, Whisper STT & TTS Pipelines (`src/voice/`, `src/logic/executor.rs`)

1. **Audio Capture & VAD (`mic.rs`, `vad.rs`)**:
   - Captures via `cpal` at device rate, resamples to 16 kHz mono PCM.
   - **No hard duration cap** (`hard_cap_duration = Duration::ZERO`, popup `expires_at_ms = 0` during active Voice): user can speak indefinitely.
   - Auto-stop silence thresholds: **1,500 ms** for Live Voice (`PttMode::Command`) and **3,000 ms** for Dictate (`PttMode::Dictate`).
2. **Whisper Local STT (`whisper.rs`, `downloader.rs`)**:
   - Searches `%APPDATA%\SelaBar\whisper\bin` (including nested `Release/`), executable folder, and `PATH` for `whisper-cli.exe` / `main.exe`.
   - Model resolution validates `>= 20 MB` (`has_complete_model()`) so partial/corrupt downloads never masquerade as ready; recognizes `ggml-small.bin` and fallback `ggml-*.bin`.
   - Downloader performs 3x HTTP retries, `Content-Length` verification, Defender-safe atomic rename retry, `tar.exe` -> PowerShell `Expand-Archive` fallback, and `verify_cli_runnable` with automatic CUDA -> CPU fallback if CUDA DLLs/GPU are missing.
3. **TTS Priority & Offline Fallback (`tts.rs`, `edge_tts.rs`, `dsp.rs`)**:
   - Respects `settings.ttsVoice` (`auto`, `edge:*`, `win:*`, `offline`).
   - Online default strongly prefers Edge Neural TTS (`id-ID-ArdiNeural` / `id-ID-GadisNeural`, etc.) with WebSocket retry & DSP polish, automatically falling back to Windows offline WinRT/SAPI voices when offline or unavailable.
4. **Live Voice Conversation Exit (`executor.rs`)**:
   - `is_exit_phrase()` intercepts Indonesian & English exit cues (`"goodbye"`, `"good bye"`, `"say goodbye"`, `"bye bye"`, `"sampai jumpa"`, `"selamat tinggal"`, `"udah cukup"`, `"itu aja"`, `"gak ada lagi"`, etc.) before re-arming mic.
   - `is_goodbye_reply()` post-LLM guard also ends the loop cleanly after playing the farewell TTS.

---

## 6. AI Router, Multi-Provider Fallback & Agent Harness (`src/logic/`)

### Provider Resolution & Transport (`router.rs`)
- Supports 3 independent provider slots: **Local Router** (`dnRouterBaseUrl`), **Gemini AI Studio** (`dnGeminiKeySealed`, OpenAI-compatible endpoint `https://generativelanguage.googleapis.com/v1beta/openai`), and **OpenAI-Compatible** (`dnOpenaiBaseUrl`).
- Ordering honors `dnAiPrimaryProvider` (`auto` | `router` | `gemini` | `openai`), demoting any provider in a 60-second rate-limit cooldown (`HTTP 429/402` or explicit `error` object containing `RESOURCE_EXHAUSTED` / `insufficient_quota` / `rate limit`). HTTP `2xx` responses with non-empty `choices` are never flagged as rate limits even if reply text describes a downstream target limit (e.g. from `web_fetch`).
- **Pooled HTTP Clients**:
  - Loopback URLs (`127.0.0.1`, `localhost`, `[::1]`) use a dedicated `reqwest::Client` with **`.no_proxy()`**, `connect_timeout = 8s`, `timeout = 90s` so Windows system proxies/VPNs never hijack local routers and long agent turns never fail prematurely at 25s.
  - Remote HTTPS URLs use `connect_timeout = 12s`, `timeout = 90s`.
  - Non-timeout transport hiccups retry once after `700ms`; full error source chains log to `selabar.log`.

### Tool Harness & `Auto` vs `Manual` Safety Matrix (`harness.rs`, `ui_auto.rs`)
- **Agent step budget**: supports long multi-step workflows (forms, quizzes, batch actions).
- **Browser UI Automation (`ui_auto.rs`)**:
  - Snapshots deduplicate overlapping `Group` containers, require `vis_h >= 10`, and track stable `RuntimeId`.
  - Clicking verifies target under cursor via `ElementFromPoint`, recovers from vertical page shifts, and verifies `[checked]` state on radio/checkbox answers.
  - Supports `batch` tool calls to fill multiple fields rapidly without per-field LLM round-trips.
- **Approval Policy (`dnAiAccessMode`)**:
  - `manual`: Prompts user before every OS/UI/shell action.
  - `auto`: Auto-approves safe read-only PowerShell pipelines (including `Start-Sleep`, safe `Where-Object { ... }` filters without side-effect cmdlets), `type_text`, safe `press_key`, and `browser_act`, while still gating destructive/system-modifying commands (file deletion, registry writes, process kills, downloads/exec, sending external messages if unconfirmed).
- **Unified Voice & Chat Tool UI (`popups.rs`, `conversation.rs`)**: Both Voice popup and Chat AI tab display live tool/command execution using the same dark `$ <cmd>` pill + amber spinner / `✓ Done` / `× Gagal` status badges and `Thinking` pill.
- **Interrupted Execution Checkpoints & Multi-Session Isolation (`executor.rs`, `router.rs`)**: `RunCheckpointGuard` persists an `InterruptedCheckpoint` (`original_prompt`, failure/stop `reason`, up to 8 tool step summaries) into the active `ChatSession` whenever a run fails mid-way or is cancelled/aborted via **Stop** (`AskRunController` / `ask_ctrl` & `convo_ctrl`). Subsequent `"lanjutin"` / **`↻ Lanjut`** runs inject `[KONTEKS EKSEKUSI TERHENTI SEBELUMNYA]` into the system prompt; Chat AI (`conversation.rs`) supports creating/switching/deleting isolated sessions (`+ Baru`, `[Session ▾]`, `/new`).

---

## 7. Build, Test & Packaging Workflow

```powershell
# Run full offline test suite (must pass with 0 warnings)
cd "d:\project liburan\pet widget\desknotch-rust"
cargo test --all-targets --offline

# Build release SelaBar.exe + self-extracting SelaBar-Setup.exe + portable zip + SHA256SUMS.txt
powershell -ExecutionPolicy Bypass -File ".\scripts\package-release.ps1" -Version "0.3.0" -Offline
```

Release artifacts are written to `dist/`:
- `dist\SelaBar.exe` (also synced to root `SelaBar.exe` for local verification)
- `dist\SelaBar-v<ver>-Setup.exe`
- `dist\SelaBar-v<ver>-win64-portable.zip`
- `dist\SHA256SUMS.txt`

---

## 8. Regression Invariants Checklist (Do Not Break)

1. **No hardcoded personal endpoints or keys**: `Settings::default().dn_router_base_url` must remain `""`; never embed keys or local ports in code/docs.
2. **Closed-strip geometry, lyrics centering & dynamic width**: Compact Island idle baseline is `172×30px` (`184px` for `12h`/low-battery, `196px` for media/focus), Notch baseline is `240×30px`; closed strip widens dynamically (`clamp(mid_px + 190, min_w, 1000)` with `min_w = 196` Island / `240` Notch) and keeps lyrics centered between equalizer and clock/privacy dots.
3. **Single-toggle SMTC Play/Pause**: Never chain `TryTogglePlayPauseAsync` or `VK_MEDIA_PLAY_PAUSE` after an explicit `TryPauseAsync`/`TryPlayAsync` succeeds, and keep 380ms debounce.
4. **Start with Windows reliability**: Always sync `HKCU\...\Run\SelaBar` on launch AND clear `StartupApproved\Run` + legacy `DeskNotch`.
5. **MyDockFinder Z-order & Y-lock**: Never let `WM_WINDOWPOSCHANGING` accept `y > monitor.top`, and keep `shell_flyout_above` restricted to genuine `>= 200x200` `MultitaskingViewFrame`/`ScreenClippingHost`.
6. **CPU budget & 60 FPS open UI**: Always keep open-notch / popup / spring states at full **60 FPS (`16 ms`)**. Apply CPU optimizations strictly when closed and in background pollers: dirty-band `BindDC` + `UpdateLayeredWindowIndirect`, `55ms` closed-strip equalizer, `on_idle_tick` D2D skip, title-first VoIP scan, mtime+WAL-gated SQLite/screenshot watchers, thread-local `IMMDeviceEnumerator`, 5s SafeExamBrowser cache, and top-band `CursorMoved` gating.
7. **GitHub repo & updater resilience**: Both Settings sidebar version badge and `Update Aplikasi` card must open `https://github.com/kyyyyraa/SelaBar`; `updater::check_latest_release` must fall back to `/releases/latest` redirect whenever `api.github.com` returns 403/429.
8. **All clocks obey `settings.timeFormat`**: Never hardcode `%I:%M` or `%H:%M` directly in UI code — always use `state::format_time_local`, `state::format_clock_parts`, `state::format_epoch_time`, or `state::format_hhmm_str`, including the Home Companion clock card (`home.rs`), Calendar agenda (`calendar.rs`), closed strip, reminders, and notifications.
9. **Instant outside-click close without idle wakeups**: `click_through.rs` only sends `UiEvent::OutsideClick` when `notch_open == true` and never engages left-button `release_grace` for clicks started outside the notch; `WM_ACTIVATE(WA_INACTIVE)` clears focus and closes unpinned tabs without dismissing active popups.
