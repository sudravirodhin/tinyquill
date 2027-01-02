use crate::audio::loopback::AudioAppTarget;
use crate::config::PillPosition;
use crate::dictionary::{AutoFix, PendingSuggestion};
use crate::history::HistoryEntry;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_ERROR, NIIF_NOSOUND,
    NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    SetForegroundWindow, TrackPopupMenu, HICON, ICONINFO, MF_CHECKED, MF_DISABLED, MF_GRAYED,
    MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP,
};

pub const WM_TRAY_ICON: u32 = WM_APP + 1;
const TRAY_ICON_ID: u32 = 1;

pub const CMD_TOGGLE_DICTATION: usize = 1001;
pub const CMD_TOGGLE_PRE_ROLL: usize = 1002;
pub const CMD_TOGGLE_EARCONS: usize = 1003;
pub const CMD_COPY_LAST: usize = 1004;
pub const CMD_OPEN_CONFIG: usize = 1005;
pub const CMD_OPEN_MODELS: usize = 1006;
pub const CMD_QUIT: usize = 1007;
pub const CMD_OPEN_DICTIONARY: usize = 1008;
pub const CMD_IGNORE_LAST_AUTOFIX: usize = 1009;
pub const CMD_SCAN_HISTORY: usize = 1010;
pub const CMD_DISMISS_SUGGESTIONS: usize = 1011;
pub const CMD_TOGGLE_STARTUP: usize = 1012;
pub const CMD_OPEN_LOG: usize = 1013;
pub const CMD_STOP_MEETING: usize = 1014;
pub const CMD_OPEN_MEETINGS_DIR: usize = 1015;
pub const CMD_MEETING_SYSTEM_AUDIO: usize = 1016;
pub const CMD_LABEL_LAST_SPEAKERS: usize = 1017;
pub const CMD_TEACH_WORD: usize = 1018;
pub const CMD_RETRY_MIC: usize = 1019;
pub const CMD_OPEN_MIC_SETTINGS: usize = 1020;
pub const CMD_RECENT_BASE: usize = 2000;
pub const CMD_SUGGESTION_BASE: usize = 2100;
pub const CMD_PILL_POS_BASE: usize = 2200;
pub const CMD_MEETING_APP_BASE: usize = 2300;
pub const CMD_RECENT_MEETING_BASE: usize = 2400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayState {
    Downloading,
    Idle,
    Listening,
    HandsFree,
    Transcribing,
    Meeting,
    Warning,
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

pub struct TrayMenuSnapshot {
    pub hwnd: HWND,
    pub status_line: String,
    pub mic_error_detail: Option<String>,
    pub mic_settings_label: Option<String>,
    pub is_recording: bool,
    pub models_ready: bool,
    pub meeting_active_label: Option<String>,
    pub meeting_finalizing: bool,
    pub audio_apps: Vec<AudioAppTarget>,
    pub recent_meetings: Vec<PathBuf>,
    pub has_last_meeting_speakers: bool,
    pub warm_pre_roll: bool,
    pub earcons_enabled: bool,
    pub startup_enabled: bool,
    pub pill_position: PillPosition,
    pub recent: Vec<HistoryEntry>,
    pub suggestions: Vec<PendingSuggestion>,
    pub last_autofix: Option<AutoFix>,
}

pub struct TrayIcon {
    hwnd: HWND,
    icons: [HICON; 7],
}

impl TrayIcon {
    pub fn create(hwnd: HWND, tooltip: &str) -> Result<Self, String> {
        let icons = [
            make_circle_icon([0x0E, 0xA5, 0xE9]), // Downloading (sky)
            make_circle_icon([0x94, 0xA3, 0xB8]), // Idle (slate)
            make_circle_icon([0x22, 0xC5, 0x5E]), // Listening (green)
            make_circle_icon([0xF5, 0x9E, 0x0B]), // HandsFree (amber)
            make_circle_icon([0x38, 0xBD, 0xF8]), // Transcribing (light sky)
            make_circle_icon([0xEF, 0x44, 0x44]), // Meeting (red)
            make_warning_icon(),                  // Warning (red + '!')
        ];
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: icons[0],
            ..Default::default()
        };
        write_wide_buf(&mut nid.szTip, tooltip);
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
        if !ok.as_bool() {
            return Err("Shell_NotifyIconW(NIM_ADD) failed".to_string());
        }
        Ok(Self { hwnd, icons })
    }

    pub fn set_state(&self, state: TrayState, tooltip: &str) {
        let idx = match state {
            TrayState::Downloading => 0,
            TrayState::Idle => 1,
            TrayState::Listening => 2,
            TrayState::HandsFree => 3,
            TrayState::Transcribing => 4,
            TrayState::Meeting => 5,
            TrayState::Warning => 6,
        };
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_ICON | NIF_TIP,
            hIcon: self.icons[idx],
            ..Default::default()
        };
        write_wide_buf(&mut nid.szTip, tooltip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn show_balloon(&self, title: &str, body: &str, is_error: bool) {
        let flags = (if is_error { NIIF_ERROR } else { NIIF_WARNING }) | NIIF_NOSOUND;
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_INFO,
            dwInfoFlags: flags,
            ..Default::default()
        };
        write_wide_buf(&mut nid.szInfoTitle, title);
        write_wide_buf(&mut nid.szInfo, body);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn show_menu_popup(snap: &TrayMenuSnapshot) -> Option<usize> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            let _ = AppendMenuW(
                menu,
                MF_STRING | MF_DISABLED | MF_GRAYED,
                0,
                PCWSTR(wide(&snap.status_line).as_ptr()),
            );
            if let Some(ref detail) = snap.mic_error_detail {
                let _ = AppendMenuW(
                    menu,
                    MF_STRING | MF_DISABLED | MF_GRAYED,
                    0,
                    PCWSTR(wide(detail).as_ptr()),
                );
                let _ = AppendMenuW(
                    menu,
                    MF_STRING,
                    CMD_RETRY_MIC,
                    PCWSTR(wide("Retry Microphone").as_ptr()),
                );
                if let Some(ref lbl) = snap.mic_settings_label {
                    let _ = AppendMenuW(
                        menu,
                        MF_STRING,
                        CMD_OPEN_MIC_SETTINGS,
                        PCWSTR(wide(lbl).as_ptr()),
                    );
                }
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            }
            let toggle_label = if snap.is_recording {
                "Stop Dictation"
            } else {
                "Start Dictation"
            };
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_TOGGLE_DICTATION,
                PCWSTR(wide(toggle_label).as_ptr()),
            );

            if let Some(ref active_label) = snap.meeting_active_label {
                let stop_label = format!("Stop Meeting Recording ({active_label})");
                let _ = AppendMenuW(
                    menu,
                    MF_STRING,
                    CMD_STOP_MEETING,
                    PCWSTR(wide(&stop_label).as_ptr()),
                );
            } else if snap.meeting_finalizing {
                let _ = AppendMenuW(
                    menu,
                    MF_STRING | MF_DISABLED | MF_GRAYED,
                    0,
                    PCWSTR(wide("Finalizing meeting...").as_ptr()),
                );
            } else if let Ok(sub) = CreatePopupMenu() {
                let item_flags = if snap.models_ready {
                    MF_STRING
                } else {
                    MF_STRING | MF_DISABLED | MF_GRAYED
                };
                if snap.audio_apps.is_empty() {
                    let _ = AppendMenuW(
                        sub,
                        MF_STRING | MF_DISABLED | MF_GRAYED,
                        0,
                        PCWSTR(wide("(no active audio apps)").as_ptr()),
                    );
                } else {
                    for (i, app) in snap.audio_apps.iter().take(30).enumerate() {
                        let suffix = if app.active { " (Active)" } else { "" };
                        let label = format!("{}{}", app.label, suffix);
                        let _ = AppendMenuW(
                            sub,
                            item_flags,
                            CMD_MEETING_APP_BASE + i,
                            PCWSTR(wide(&label).as_ptr()),
                        );
                    }
                }
                let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
                let _ = AppendMenuW(
                    sub,
                    item_flags,
                    CMD_MEETING_SYSTEM_AUDIO,
                    PCWSTR(wide("All System Audio").as_ptr()),
                );
                let _ = AppendMenuW(
                    menu,
                    MF_POPUP,
                    sub.0 as usize,
                    PCWSTR(wide("Record Meeting").as_ptr()),
                );
            }

            if let Ok(sub) = CreatePopupMenu() {
                if snap.recent_meetings.is_empty() {
                    let _ = AppendMenuW(
                        sub,
                        MF_STRING | MF_DISABLED | MF_GRAYED,
                        0,
                        PCWSTR(wide("(no transcripts yet)").as_ptr()),
                    );
                } else {
                    for (i, path) in snap.recent_meetings.iter().take(10).enumerate() {
                        let name = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("meeting.md");
                        let _ = AppendMenuW(
                            sub,
                            MF_STRING,
                            CMD_RECENT_MEETING_BASE + i,
                            PCWSTR(wide(name).as_ptr()),
                        );
                    }
                }
                let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
                let _ = AppendMenuW(
                    sub,
                    MF_STRING,
                    CMD_OPEN_MEETINGS_DIR,
                    PCWSTR(wide("Open Meetings Folder").as_ptr()),
                );
                let _ = AppendMenuW(
                    menu,
                    MF_POPUP,
                    sub.0 as usize,
                    PCWSTR(wide("Recent Meetings").as_ptr()),
                );
            }

            if snap.has_last_meeting_speakers {
                let _ = AppendMenuW(
                    menu,
                    MF_STRING,
                    CMD_LABEL_LAST_SPEAKERS,
                    PCWSTR(wide("Label Last Meeting Speakers").as_ptr()),
                );
            }

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

            let pre_roll_flags = MF_STRING
                | if snap.warm_pre_roll {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(
                menu,
                pre_roll_flags,
                CMD_TOGGLE_PRE_ROLL,
                PCWSTR(wide("Mic Mode: Warm 300ms Pre-Roll").as_ptr()),
            );

            let earcon_flags = MF_STRING
                | if snap.earcons_enabled {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(
                menu,
                earcon_flags,
                CMD_TOGGLE_EARCONS,
                PCWSTR(wide("Earcon Chimes").as_ptr()),
            );

            let startup_flags = MF_STRING
                | if snap.startup_enabled {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(
                menu,
                startup_flags,
                CMD_TOGGLE_STARTUP,
                PCWSTR(wide("Start with Windows").as_ptr()),
            );

            if let Ok(sub) = CreatePopupMenu() {
                for (i, pos) in PillPosition::ALL.iter().enumerate() {
                    let flags = MF_STRING
                        | if *pos == snap.pill_position {
                            MF_CHECKED
                        } else {
                            MF_UNCHECKED
                        };
                    let _ = AppendMenuW(
                        sub,
                        flags,
                        CMD_PILL_POS_BASE + i,
                        PCWSTR(wide(pos.display_label()).as_ptr()),
                    );
                }
                let _ = AppendMenuW(
                    menu,
                    MF_POPUP,
                    sub.0 as usize,
                    PCWSTR(wide("Pill Position").as_ptr()),
                );
            }

            let copy_flags = if snap.recent.is_empty() {
                MF_STRING | MF_DISABLED | MF_GRAYED
            } else {
                MF_STRING
            };
            let _ = AppendMenuW(
                menu,
                copy_flags,
                CMD_COPY_LAST,
                PCWSTR(wide("Copy Last Transcript").as_ptr()),
            );

            if let Ok(sub) = CreatePopupMenu() {
                if snap.recent.is_empty() {
                    let _ = AppendMenuW(
                        sub,
                        MF_STRING | MF_DISABLED | MF_GRAYED,
                        0,
                        PCWSTR(wide("(empty)").as_ptr()),
                    );
                } else {
                    for (i, entry) in snap.recent.iter().take(10).enumerate() {
                        let snippet: String = entry.text.chars().take(48).collect();
                        let label = if entry.text.chars().count() > 48 {
                            format!("{snippet}...")
                        } else {
                            snippet
                        };
                        let _ = AppendMenuW(
                            sub,
                            MF_STRING,
                            CMD_RECENT_BASE + i,
                            PCWSTR(wide(&label).as_ptr()),
                        );
                    }
                }
                let _ = AppendMenuW(
                    menu,
                    MF_POPUP,
                    sub.0 as usize,
                    PCWSTR(wide("Recent Transcripts").as_ptr()),
                );
            }

            if let Ok(sub) = CreatePopupMenu() {
                if snap.suggestions.is_empty() {
                    let _ = AppendMenuW(
                        sub,
                        MF_STRING | MF_DISABLED | MF_GRAYED,
                        0,
                        PCWSTR(wide("(no suggestions)").as_ptr()),
                    );
                } else {
                    for (i, item) in snap.suggestions.iter().take(10).enumerate() {
                        let label = if item.heard.eq_ignore_ascii_case(&item.suggested) {
                            format!(
                                "Add to Dictionary: \"{}\" ({}x)",
                                item.suggested, item.count
                            )
                        } else {
                            format!(
                                "Approve: \"{}\" -> \"{}\" ({}x)",
                                item.heard, item.suggested, item.count
                            )
                        };
                        let _ = AppendMenuW(
                            sub,
                            MF_STRING,
                            CMD_SUGGESTION_BASE + i,
                            PCWSTR(wide(&label).as_ptr()),
                        );
                    }
                }
                let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
                let _ = AppendMenuW(
                    sub,
                    MF_STRING,
                    CMD_SCAN_HISTORY,
                    PCWSTR(wide("Scan History for Suggestions").as_ptr()),
                );
                let dismiss_flags = if snap.suggestions.is_empty() {
                    MF_STRING | MF_DISABLED | MF_GRAYED
                } else {
                    MF_STRING
                };
                let _ = AppendMenuW(
                    sub,
                    dismiss_flags,
                    CMD_DISMISS_SUGGESTIONS,
                    PCWSTR(wide("Dismiss All Suggestions").as_ptr()),
                );
                let title = format!("Suggestions ({})", snap.suggestions.len());
                let _ = AppendMenuW(
                    menu,
                    MF_POPUP,
                    sub.0 as usize,
                    PCWSTR(wide(&title).as_ptr()),
                );
            }

            if let Some(ref af) = snap.last_autofix {
                let label = format!("Ignore Last Auto-Fix: \"{}\"", af.heard);
                let _ = AppendMenuW(
                    menu,
                    MF_STRING,
                    CMD_IGNORE_LAST_AUTOFIX,
                    PCWSTR(wide(&label).as_ptr()),
                );
            }

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let teach_flags = if snap.models_ready {
                MF_STRING
            } else {
                MF_STRING | MF_DISABLED | MF_GRAYED
            };
            let _ = AppendMenuW(
                menu,
                teach_flags,
                CMD_TEACH_WORD,
                PCWSTR(wide("Teach Word...").as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_OPEN_DICTIONARY,
                PCWSTR(wide("Edit dictionary.txt").as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_OPEN_CONFIG,
                PCWSTR(wide("Open config.toml").as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_OPEN_LOG,
                PCWSTR(wide("Open Log File").as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_OPEN_MODELS,
                PCWSTR(wide("Open Models Folder").as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_QUIT,
                PCWSTR(wide("Quit").as_ptr()),
            );

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(snap.hwnd);
            let chosen = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                snap.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            if chosen.0 > 0 {
                Some(chosen.0 as usize)
            } else {
                None
            }
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            for h in self.icons {
                let _ = DestroyIcon(h);
            }
        }
    }
}

fn write_wide_buf<const N: usize>(dst: &mut [u16; N], text: &str) {
    let w: Vec<u16> = OsStr::new(text).encode_wide().collect();
    let len = w.len().min(dst.len() - 1);
    dst.fill(0);
    dst[..len].copy_from_slice(&w[..len]);
}

/// Programmatically builds a crisp 32x32 anti-aliased RGBA tray dot icon.
fn make_circle_icon(rgb: [u8; 3]) -> HICON {
    make_dot_icon(rgb, false)
}

/// Red warning dot with a centered white `!` glyph to distinguish mic/model errors from Meeting Mode.
fn make_warning_icon() -> HICON {
    make_dot_icon([0xEF, 0x44, 0x44], true)
}

fn make_dot_icon(rgb: [u8; 3], draw_exclamation: bool) -> HICON {
    let size = 32i32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbm_color = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            .expect("CreateDIBSection failed");
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize);

        let center = (size as f32 - 1.0) * 0.5;
        let outer_r = 13.0f32;
        let inner_r = 10.5f32;

        for y in 0..size {
            for x in 0..size {
                let dx = x as f32 - center;
                let dy = y as f32 - center;
                let d = (dx * dx + dy * dy).sqrt();
                let is_glyph = draw_exclamation
                    && (14..=17).contains(&x)
                    && ((8..=18).contains(&y) || (21..=24).contains(&y));
                let (r, g, b, a) = if is_glyph {
                    (250.0, 250.0, 250.0, 1.0)
                } else if d <= inner_r {
                    (rgb[0] as f32, rgb[1] as f32, rgb[2] as f32, 1.0)
                } else if d <= outer_r {
                    // Dark zinc ring border for readability on light/dark taskbars.
                    let edge_alpha = (outer_r + 0.5 - d).clamp(0.0, 1.0);
                    (24.0, 24.0, 27.0, edge_alpha)
                } else {
                    (0.0, 0.0, 0.0, 0.0)
                };
                // Premultiplied BGRA
                let ai = (a * 255.0).round() as u32;
                let ri = (r * a).round() as u32;
                let gi = (g * a).round() as u32;
                let bi = (b * a).round() as u32;
                pixels[(y * size + x) as usize] = (ai << 24) | (ri << 16) | (gi << 8) | bi;
            }
        }

        let mask_bytes = vec![0u8; (size * size / 8) as usize];
        let hbm_mask = CreateBitmap(size, size, 1, 1, Some(mask_bytes.as_ptr() as *const _));

        let ii = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let hicon = CreateIconIndirect(&ii).expect("CreateIconIndirect failed");
        let _ = DeleteObject(hbm_color);
        let _ = DeleteObject(hbm_mask);
        hicon
    }
}
