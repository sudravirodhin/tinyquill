A free, no-frills, native Rust + Jetpack Compose, **100% offline** English speech-to-text dictation app for Android powered by [tinyasr](https://github.com/dkaraush/tinyasr). Zero subscriptions, zero cloud telemetry, zero account required, and open source for inspection.

> **Public Beta (`android-v0.1.0-beta.1`):** Desktop releases stay on `v*` tags (`v0.2.0` remains **Latest**). Android releases ship independently on `android-v*` tags so updates can roll out quickly without affecting desktop users.

## Highlights

- **100% offline English STT (~35 MB first-launch download):** Downloads `en-ru-uk.tzf.gz` + `silero_vad.onnx.gz` once over HTTPS with SHA-256 verification and atomic unpacking. Runs strictly `OpenOnPress` (zero background mic listening) and auto-unloads RAM after 5 minutes idle or `onTrimMemory`.
- **Wispr-style floating square overlay:** `56×56dp` rounded-square mic button that auto-appears on editable non-password fields (plus an optional `28×56dp` always-on edge tab). Morphs into a thumb-anchored recording bar with live trailing preview, pulsing RMS dot, Stop, and Cancel; auto-lifts `12dp` above the keyboard, snaps to screen edges, persists position, and hides for the current field when dragged to the bottom `✕`.
- **Browser & `contenteditable` support + clipboard privacy:** Uses zero-clipboard `ACTION_SET_TEXT` on native Android fields and native browser address bars, and falls back to `ACTION_PASTE` on browser web editors (`contenteditable`, React/Lexical/ProseMirror). Transient browser clips are marked `ClipDescription.EXTRA_IS_SENSITIVE = true` (masking Android's clipboard preview popup and Gboard's strip) and either restored to your prior clipboard or cleared via `clearPrimaryClip()` after `500 ms`.
- **Custom dictionary & Windows sync:** Full `dictionary.txt` parity (up to 64 hotwords, `heard => Canonical` mappings, `!ignore` rules, conservative fuzzy/phonetic auto-fixes, 4 s Undo / Ignore chip on auto-fixes), **linked SAF file** live reload (for Syncthing/Drive), one-off Import/Export, and near-miss **Suggestions**.
- **3-take Teach Word trainer & History:** On-device dual hotword/raw pronunciation trainer, searchable `history.jsonl` with 1-tap copy, configurable `trailing_ellipsis`, spacing, haptics, optional earcons, and per-app exclusions (with sensible password/PIN/OTP/banking defaults).
- **System Voice Input hooks:** Registers `RecognitionService` and `ACTION_RECOGNIZE_SPEECH` bottom sheet for compatible third-party keyboards (e.g., HeliBoard, FlorisBoard) and voice-search apps.

## Requirements

- **Android 9+ (`minSdk 28`)**
- **`arm64-v8a`** (64-bit ARM — 16 KB page-size aligned for Android 15 / 16 / 17 devices)

## Quick Start (Sideload)

1. Download **`tinyquill-android-v0.1.0-beta.1-arm64-v8a.apk`** from the Assets section below and tap it to install (allow your browser/file manager to install unknown apps if prompted).
2. Open **TinyQuill** → tap **Download Models (~35 MB)** → grant **Microphone**, **Display over other apps**, and **Battery → Unrestricted**.
3. **Unlock Accessibility for sideloaded APKs (Android 13+):**
   - Tap **Accessibility** once (if Android displays *"Restricted setting"*), then open **Settings → Apps → TinyQuill → ⋮ (top right) → Allow restricted settings**.
   - Return to **Settings → Accessibility → TinyQuill Dictation → ON**.
4. **Android 16 / 17 Advanced Protection note:** Android's *Advanced Protection* mode blocks `AccessibilityService` on sideloaded apps (*"Restricted by Advanced Protection"*). If you see this message, turn off Advanced Protection under **Settings → Security & privacy → Advanced Protection** to enable the floating overlay.

## Obtainium / Update Tracking

- Repository URL: `https://github.com/sudravirodhin/tinyquill`
- Filter releases by tag regex: `^android-v`
- Enable **Include prereleases** to track beta builds.
- Signed with a persistent release key so future `android-v*` updates install cleanly in-place without wiping models, `dictionary.txt`, or permissions.

## Verify SHA-256

Compare the downloaded APK against `SHA256SUMS.txt`:

```bash
sha256sum -c SHA256SUMS.txt
```

## Known Notes

- On stock Google Pixel devices (Android 14–17), the system **Default digital assistant** screen does not expose a graphical picker for `voice_recognition_service`; use the floating square overlay directly, compatible third-party keyboards (HeliBoard/FlorisBoard), or **Settings → Test Voice Sheet** inside TinyQuill.
- English speech-to-text only in this release (no meeting/call recording or speaker diarization on mobile).

## License

Licensed under the [Apache License 2.0](LICENSE).
