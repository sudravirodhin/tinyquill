# TinyQuill — Experimental macOS & Linux Guide

> **Experimental Platform Builds (`main`)**
> Windows is the primary, fully tested native system-tray and per-app Meeting Mode release. Experimental macOS (Apple Silicon) and Linux (`x86_64`) CLI/IPC builds are compiled and unit-tested natively on `macos-latest` and `ubuntu-latest` via GitHub Actions while native GUI trays and macOS loopback capture are built out.

## Platform Feature Matrix

| Feature | Windows | Linux (Experimental) | macOS (Experimental) |
|---|---|---|---|
| Offline TinyASR + Silero VAD + `tinypar` | Yes | Yes | Yes |
| Trailing ellipsis control (`trailing_ellipsis = "period"\|"strip"\|"keep"`) | Yes | Yes | Yes |
| Offline speaker diarization (`tract-onnx` + WeSpeaker ResNet34-LM) | Yes | Yes (with loopback) | Mic-only today; CLI `--enroll-speaker`/`--list-speakers`/`--forget-speaker` ready |
| Custom `dictionary.txt`, fuzzy/phonetic matching, `--scan-suggestions` | Yes | Yes | Yes |
| Teach Word (`--teach [word]`) | Native tray dialog + CLI | Yes (`--teach` CLI) | Yes (`--teach` CLI) |
| Live mic dictation (`--dictate` Enter-to-toggle) | N/A (tray) | Yes | Yes |
| IPC shortcut daemon (`--daemon` / `--toggle` / `--cancel` / `--status`) | N/A (hook) | Yes (bind any DE/WM key) | Yes (Shortcuts/Raycast/Hammerspoon) |
| Clipboard copy / paste / Unicode typing | Native Win32 | `wl-clipboard`+`wtype` (Wayland) / `xclip`+`xdotool` (X11) | `pbcopy` / `pbpaste` / `osascript` |
| Earcon chimes | `PlaySoundW` | `pw-play` / `paplay` / `aplay` | `afplay` |
| Meeting Mode (`--record-meeting`) | Dual-stream WASAPI Process Loopback | Mic-only (`--mic-only`) + experimental `pw-record` / `parec` | Mic-only (`--mic-only`); CoreAudio Process Taps planned |
| Audio app listing (`--list-audio-apps`) | WASAPI `eConsole` + `eCommunications` | PipeWire (`pw-dump`) / `pactl` | Not yet implemented |
| Native system tray + floating overlay pill | Yes | Planned | Planned |

---

## macOS Quick Start

### 1. Install / Build
Download `tinyquill-<tag>-macos-arm64.tar.gz` from [GitHub Releases](https://github.com/sudravirodhin/tinyquill/releases/latest) (or build from source on macOS):
```bash
tar -xzf tinyquill-*.tar.gz
xattr -d com.apple.quarantine ./tinyquill   # required for unsigned experimental builds
chmod +x ./tinyquill
```
Or build locally:
```bash
cargo test
cargo build --release
```

### 2. Required macOS Permissions
- **Microphone** (System Settings → Privacy & Security → Microphone): allow your terminal / TinyQuill.
- **Accessibility** (optional, for auto-paste / `type_unicode` via `osascript` System Events): if not granted, TinyQuill still copies transcripts to your clipboard so you can press `Cmd+V`.

### 3. Test Commands
```bash
# Download models once & run smoke check
./tinyquill --download-models
./tinyquill --smoke-check

# Interactive terminal dictation (Enter to start/stop, 'q' + Enter to quit)
./tinyquill --dictate

# Teach a tricky word's pronunciation (3 spoken takes -> dictionary.txt)
./tinyquill --teach "MyTerm"

# Background daemon + bindable toggle command
./tinyquill --daemon &
./tinyquill --toggle   # start listening
./tinyquill --toggle   # stop, transcribe, and paste/copy
./tinyquill --status   # prints: idle | listening | transcribing
./tinyquill --stop-daemon

# Mic-only Markdown meeting recorder
./tinyquill --record-meeting --mic-only
```

Bind `./tinyquill --toggle` in **Shortcuts**, **Raycast**, **Alfred**, or **Hammerspoon** for a global hotkey.

---

## Linux Quick Start

### 1. Runtime & Build Dependencies
- **Ubuntu / Debian:**
  - Build: `sudo apt-get install libasound2-dev pkg-config`
  - Wayland clipboard/paste: `sudo apt-get install wl-clipboard wtype`
  - X11 clipboard/paste: `sudo apt-get install xclip xdotool`
  - Optional loopback/earcons: `pipewire-utils` or `pulseaudio-utils` (`pw-dump`, `pw-record`, `parec`, `pw-play`, `paplay`)
- **Fedora:** `alsa-lib-devel pkgconf-pkg-config wl-clipboard wtype xclip xdotool pipewire-utils`
- **Arch:** `alsa-lib pkgconf wl-clipboard wtype xclip xdotool pipewire-pulse`

### 2. Run & Bind Global Shortcuts
```bash
./tinyquill --download-models
./tinyquill --smoke-check

# Interactive dictation
./tinyquill --dictate

# Teach a tricky word's pronunciation (3 spoken takes -> dictionary.txt)
./tinyquill --teach "MyTerm"

# IPC daemon (socket: $XDG_RUNTIME_DIR/tinyquill.sock)
./tinyquill --daemon &
./tinyquill --toggle
./tinyquill --status   # useful for Waybar / Polybar custom modules

# Experimental PipeWire / PulseAudio app discovery & meeting recording
./tinyquill --list-audio-apps
./tinyquill --record-meeting --mic-only
./tinyquill --record-meeting --target system
```

Example **Hyprland** binding:
```ini
bind = SUPER SHIFT, D, exec, /path/to/tinyquill --toggle
```
In **GNOME / KDE / Sway**, map a custom keyboard shortcut to `/path/to/tinyquill --toggle`.

---

## Testing & Feedback Checklist

Please open an issue at https://github.com/sudravirodhin/tinyquill/issues with:
1. OS version (macOS version / Linux distro + Wayland vs X11 + PipeWire vs PulseAudio).
2. Output of `./tinyquill --smoke-check` and `./tinyquill --list-audio-apps`.
3. Whether clipboard copy, auto-paste, earcons, and `--daemon` / `--toggle` worked cleanly.
4. Any unexpected latency, permission prompts, or error lines from `~/.local/share/tinyquill/tinyquill.log` (Linux) or `~/Library/Application Support/tinyquill/` (macOS).
