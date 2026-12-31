use crate::config::PasteConfig;

/// Append a single trailing ASCII space when enabled and not already ending in space/newline.
pub(crate) fn apply_trailing_space(text: &str, trailing_space: bool) -> String {
    if trailing_space && !text.ends_with(' ') && !text.ends_with('\n') {
        format!("{text} ")
    } else {
        text.to_string()
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn copy_to_clipboard(text: &str) -> Result<u32, String> {
    platform::copy_to_clipboard(text)
}

pub fn paste_text(text: &str, cfg: &PasteConfig) -> Result<(), String> {
    let to_paste = apply_trailing_space(text, cfg.trailing_space);
    platform::paste_text(&to_paste, cfg)
}

#[cfg(windows)]
mod platform {
    use crate::config::{PasteConfig, PasteMethod};
    use crate::hotkey::TINYQUILL_EXTRA_INFO;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::thread;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
        OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
        KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
        VK_RCONTROL, VK_RETURN, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_V,
    };

    const CF_UNICODETEXT: u32 = 13;

    /// Copy UTF-16 text to the clipboard with retries if another app briefly holds it.
    #[cfg_attr(not(windows), allow(dead_code))]
pub fn copy_to_clipboard(text: &str) -> Result<u32, String> {
        let wide: Vec<u16> = OsStr::new(text).encode_wide().chain(std::iter::once(0)).collect();
        let seq = unsafe {
            open_clipboard_retry()?;
            let res = (|| -> Result<(), String> {
                EmptyClipboard().map_err(|e| format!("EmptyClipboard failed: {e}"))?;
                let bytes = wide.len() * 2;
                let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes)
                    .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
                let ptr = GlobalLock(hmem) as *mut u16;
                if ptr.is_null() {
                    return Err("GlobalLock failed".to_string());
                }
                std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                let _ = GlobalUnlock(hmem);
                SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0))
                    .map_err(|e| format!("SetClipboardData failed: {e}"))?;
                Ok(())
            })();
            let _ = CloseClipboard();
            res?;
            GetClipboardSequenceNumber()
        };
        Ok(seq)
    }

    fn read_clipboard_text() -> Option<String> {
        unsafe {
            open_clipboard_retry().ok()?;
            let text = (|| -> Option<String> {
                let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
                let hmem = HGLOBAL(handle.0);
                let ptr = GlobalLock(hmem) as *const u16;
                if ptr.is_null() {
                    return None;
                }
                let mut len = 0usize;
                while *ptr.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr, len);
                let s = String::from_utf16_lossy(slice);
                let _ = GlobalUnlock(hmem);
                Some(s)
            })();
            let _ = CloseClipboard();
            text
        }
    }

    unsafe fn open_clipboard_retry() -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_millis(200);
        loop {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err("OpenClipboard timed out".to_string());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Paste `to_paste` via clipboard (`Ctrl+V`) or Unicode keystroke synthesis (`KEYEVENTF_UNICODE`).
    pub fn paste_text(to_paste: &str, cfg: &PasteConfig) -> Result<(), String> {
        if cfg.method == PasteMethod::TypeUnicode {
            return type_unicode_text(to_paste);
        }

        let previous = if cfg.restore_clipboard {
            read_clipboard_text()
        } else {
            None
        };

        let our_seq = copy_to_clipboard(to_paste)?;

        // Ensure Win/Shift/Alt modifiers are physically up so Ctrl+V doesn't become Win+V.
        let deadline = Instant::now() + Duration::from_millis(180);
        while Instant::now() < deadline {
            if !modifiers_held() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        if win_key_held() {
            tracing::warn!(
                "Win key still down; skipping synthetic Ctrl+V (transcript kept on clipboard)"
            );
            return Ok(());
        }

        send_ctrl_v();

        if let Some(prev) = previous {
            let delay = Duration::from_millis(cfg.restore_delay_ms.clamp(50, 2000));
            thread::Builder::new()
                .name("tinyquill-clip-restore".into())
                .spawn(move || {
                    thread::sleep(delay);
                    let current_seq = unsafe { GetClipboardSequenceNumber() };
                    if current_seq == our_seq {
                        let _ = copy_to_clipboard(&prev);
                    }
                })
                .ok();
        }
        Ok(())
    }

    fn type_unicode_text(text: &str) -> Result<(), String> {
        // Wait up to 250 ms for all modifiers (including Ctrl) to be released so Enter never becomes Ctrl+Enter.
        let deadline = Instant::now() + Duration::from_millis(250);
        while Instant::now() < deadline {
            if !all_modifiers_held() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }

        let inputs = build_unicode_inputs(text);
        if inputs.is_empty() {
            return Ok(());
        }
        const CHUNK_SIZE: usize = 64;
        for (idx, chunk) in inputs.chunks(CHUNK_SIZE).enumerate() {
            if idx > 0 {
                thread::sleep(Duration::from_millis(1));
            }
            unsafe {
                let _ = SendInput(chunk, std::mem::size_of::<INPUT>() as i32);
            }
        }
        Ok(())
    }

    /// Pure helper constructing `KEYEVENTF_UNICODE` + `VK_RETURN` keyboard events tagged with `TINYQUILL_EXTRA_INFO`.
    pub(crate) fn build_unicode_inputs(text: &str) -> Vec<INPUT> {
        let mut inputs = Vec::with_capacity(text.len() * 2);
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\r' {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                inputs.push(key_input(VK_RETURN, false));
                inputs.push(key_input(VK_RETURN, true));
                continue;
            }
            if ch == '\n' {
                inputs.push(key_input(VK_RETURN, false));
                inputs.push(key_input(VK_RETURN, true));
                continue;
            }
            let mut buf = [0u16; 2];
            for unit in ch.encode_utf16(&mut buf).iter().copied() {
                inputs.push(unicode_input(unit, false));
                inputs.push(unicode_input(unit, true));
            }
        }
        inputs
    }

    fn win_key_held() -> bool {
        unsafe {
            (GetAsyncKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0
                || (GetAsyncKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0
        }
    }

    fn ctrl_key_held() -> bool {
        unsafe {
            (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0
                || (GetAsyncKeyState(VK_LCONTROL.0 as i32) as u16 & 0x8000) != 0
                || (GetAsyncKeyState(VK_RCONTROL.0 as i32) as u16 & 0x8000) != 0
        }
    }

    fn modifiers_held() -> bool {
        unsafe {
            win_key_held()
                || (GetAsyncKeyState(VK_LSHIFT.0 as i32) as u16 & 0x8000) != 0
                || (GetAsyncKeyState(VK_RSHIFT.0 as i32) as u16 & 0x8000) != 0
                || (GetAsyncKeyState(VK_LMENU.0 as i32) as u16 & 0x8000) != 0
                || (GetAsyncKeyState(VK_RMENU.0 as i32) as u16 & 0x8000) != 0
        }
    }

    fn all_modifiers_held() -> bool {
        modifiers_held() || ctrl_key_held()
    }

    fn unicode_input(unit: u16, key_up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: unit,
                    dwFlags: if key_up {
                        KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
                    } else {
                        KEYEVENTF_UNICODE
                    },
                    time: 0,
                    dwExtraInfo: TINYQUILL_EXTRA_INFO,
                },
            },
        }
    }

    fn key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if key_up {
                        KEYEVENTF_KEYUP
                    } else {
                        Default::default()
                    },
                    time: 0,
                    dwExtraInfo: TINYQUILL_EXTRA_INFO,
                },
            },
        }
    }

    fn send_ctrl_v() {
        let inputs = [
            key_input(VK_CONTROL, false),
            key_input(VK_V, false),
            key_input(VK_V, true),
            key_input(VK_CONTROL, true),
        ];
        unsafe {
            let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn build_unicode_inputs_handles_ascii_newlines_and_surrogates() {
            let inputs = build_unicode_inputs("Hi\r\nA\n😀");
            // 'H' (2) + 'i' (2) + '\r\n' (2) + 'A' (2) + '\n' (2) + '😀' (2 UTF-16 units = 4) = 14 events
            assert_eq!(inputs.len(), 14);

            for ev in &inputs {
                assert_eq!(ev.r#type, INPUT_KEYBOARD);
                let ki = unsafe { ev.Anonymous.ki };
                assert_eq!(ki.dwExtraInfo, TINYQUILL_EXTRA_INFO);
            }

            let h_down = unsafe { inputs[0].Anonymous.ki };
            let h_up = unsafe { inputs[1].Anonymous.ki };
            assert_eq!(h_down.wVk, VIRTUAL_KEY(0));
            assert_eq!(h_down.wScan, 'H' as u16);
            assert_eq!(h_down.dwFlags, KEYEVENTF_UNICODE);
            assert_eq!(h_up.dwFlags, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);

            let ret1_down = unsafe { inputs[4].Anonymous.ki };
            let ret1_up = unsafe { inputs[5].Anonymous.ki };
            assert_eq!(ret1_down.wVk, VK_RETURN);
            assert_eq!(ret1_down.dwFlags, Default::default());
            assert_eq!(ret1_up.wVk, VK_RETURN);
            assert_eq!(ret1_up.dwFlags, KEYEVENTF_KEYUP);

            let ret2_down = unsafe { inputs[8].Anonymous.ki };
            assert_eq!(ret2_down.wVk, VK_RETURN);

            let hi_down = unsafe { inputs[10].Anonymous.ki };
            let lo_down = unsafe { inputs[12].Anonymous.ki };
            assert_eq!(hi_down.wScan, 0xD83D);
            assert_eq!(hi_down.dwFlags, KEYEVENTF_UNICODE);
            assert_eq!(lo_down.wScan, 0xDE00);
            assert_eq!(lo_down.dwFlags, KEYEVENTF_UNICODE);
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use crate::config::{PasteConfig, PasteMethod};
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::Duration;

    fn run_stdin_command(bin: &str, args: &[&str], input: &str) -> Result<(), String> {
        let mut child = Command::new(bin)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to run {bin}: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(input.as_bytes())
                .map_err(|e| format!("failed to write to {bin} stdin: {e}"))?;
        }
        let output = child
            .wait_with_output()
            .map_err(|e| format!("failed waiting for {bin}: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
            Err(format!("{bin} exited with {}: {err}", output.status))
        }
    }

    fn run_stdout_command(bin: &str, args: &[&str]) -> Option<String> {
        let output = Command::new(bin)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn run_status_command(bin: &str, args: &[&str]) -> Result<(), String> {
        let output = Command::new(bin)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("failed to run {bin}: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
            Err(format!("{bin} exited with {}: {err}", output.status))
        }
    }

    #[cfg(target_os = "macos")]
    #[cfg_attr(not(windows), allow(dead_code))]
pub fn copy_to_clipboard(text: &str) -> Result<u32, String> {
        run_stdin_command("pbcopy", &[], text).map(|()| 0)
    }

    #[cfg(target_os = "macos")]
    fn read_clipboard_text() -> Option<String> {
        run_stdout_command("pbpaste", &[])
    }

    #[cfg(target_os = "macos")]
    fn send_type_unicode(text: &str) -> Result<(), String> {
        let script = r#"on run argv
set rawText to item 1 of argv
set AppleScript's text item delimiters to linefeed
set linesList to text items of rawText
set AppleScript's text item delimiters to ""
tell application "System Events"
    repeat with i from 1 to count of linesList
        if i > 1 then key code 36
        set seg to item i of linesList
        if seg is not "" then keystroke seg
    end repeat
end tell
end run"#;
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        run_status_command("osascript", &["-e", script, &normalized])
    }

    #[cfg(target_os = "macos")]
    fn send_paste_shortcut() -> Result<(), String> {
        run_status_command(
            "osascript",
            &[
                "-e",
                r#"tell application "System Events" to keystroke "v" using command down"#,
            ],
        )
    }

    #[cfg(target_os = "linux")]
    fn is_wayland() -> bool {
        std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
    }

    #[cfg(target_os = "linux")]
    #[cfg_attr(not(windows), allow(dead_code))]
pub fn copy_to_clipboard(text: &str) -> Result<u32, String> {
        if is_wayland() && run_stdin_command("wl-copy", &[], text).is_ok() {
            return Ok(0);
        }
        if run_stdin_command("xclip", &["-selection", "clipboard"], text).is_ok() {
            return Ok(0);
        }
        if run_stdin_command("xsel", &["--clipboard", "--input"], text).is_ok() {
            return Ok(0);
        }
        if !is_wayland() && run_stdin_command("wl-copy", &[], text).is_ok() {
            return Ok(0);
        }
        Err("no clipboard tool found (install wl-clipboard on Wayland, or xclip / xsel on X11)"
            .to_string())
    }

    #[cfg(target_os = "linux")]
    fn read_clipboard_text() -> Option<String> {
        if is_wayland()
            && let Some(s) = run_stdout_command("wl-paste", &["--no-newline"])
        {
            return Some(s);
        }
        if let Some(s) = run_stdout_command("xclip", &["-selection", "clipboard", "-o"]) {
            return Some(s);
        }
        if let Some(s) = run_stdout_command("xsel", &["--clipboard", "--output"]) {
            return Some(s);
        }
        None
    }

    #[cfg(target_os = "linux")]
    fn send_type_unicode(text: &str) -> Result<(), String> {
        if is_wayland() {
            run_status_command("wtype", &["--", text])
                .map_err(|e| format!("wtype failed (install wtype for Wayland typing): {e}"))
        } else {
            run_status_command(
                "xdotool",
                &["type", "--clearmodifiers", "--delay", "1", "--", text],
            )
            .map_err(|e| format!("xdotool failed (install xdotool for X11 typing): {e}"))
        }
    }

    #[cfg(target_os = "linux")]
    fn send_paste_shortcut() -> Result<(), String> {
        if is_wayland() {
            run_status_command("wtype", &["-M", "ctrl", "v", "-m", "ctrl"])
                .map_err(|e| format!("wtype paste failed (install wtype for auto-paste): {e}"))
        } else {
            run_status_command("xdotool", &["key", "--clearmodifiers", "ctrl+v"])
                .map_err(|e| format!("xdotool paste failed (install xdotool for auto-paste): {e}"))
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub fn copy_to_clipboard(_text: &str) -> Result<u32, String> {
        Err("clipboard copy is not implemented on this platform".to_string())
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn read_clipboard_text() -> Option<String> {
        None
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn send_type_unicode(_text: &str) -> Result<(), String> {
        Err("unicode typing is not implemented on this platform".to_string())
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn send_paste_shortcut() -> Result<(), String> {
        Err("auto-paste is not implemented on this platform".to_string())
    }

    pub fn paste_text(to_paste: &str, cfg: &PasteConfig) -> Result<(), String> {
        if cfg.method == PasteMethod::TypeUnicode {
            if let Err(e) = send_type_unicode(to_paste) {
                tracing::warn!("{e}; falling back to clipboard copy");
                copy_to_clipboard(to_paste)?;
            }
            return Ok(());
        }

        let previous = if cfg.restore_clipboard {
            read_clipboard_text()
        } else {
            None
        };
        copy_to_clipboard(to_paste)?;

        if let Err(e) = send_paste_shortcut() {
            tracing::warn!(
                "{e}; transcript kept on clipboard (grant Accessibility on macOS, or install wtype/xdotool on Linux)"
            );
            return Ok(());
        }

        if let Some(prev) = previous {
            let expected = to_paste.to_string();
            let delay = Duration::from_millis(cfg.restore_delay_ms.clamp(50, 2000));
            let _ = thread::Builder::new()
                .name("tinyquill-clip-restore".into())
                .spawn(move || {
                    thread::sleep(delay);
                    if read_clipboard_text().as_deref() == Some(expected.as_str()) {
                        let _ = copy_to_clipboard(&prev);
                    }
                });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_trailing_space_adds_only_when_needed() {
        assert_eq!(apply_trailing_space("Hello", true), "Hello ");
        assert_eq!(apply_trailing_space("Hello ", true), "Hello ");
        assert_eq!(apply_trailing_space("Hello\n", true), "Hello\n");
        assert_eq!(apply_trailing_space("Hello", false), "Hello");
    }
}
