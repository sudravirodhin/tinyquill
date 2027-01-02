use crate::config::{OverlayConfig, PillPosition};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::{Mutex, OnceLock};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateRoundRectRgn, CreateSolidBrush, DeleteObject, DrawTextW,
    Ellipse, EndPaint, FillRect, GetMonitorInfoW, GetTextExtentPoint32W, InvalidateRect,
    MonitorFromPoint, MonitorFromWindow, SelectObject, SetBkMode, SetTextColor, SetWindowRgn,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_QUALITY, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_MEDIUM, HDC, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetCursorPos, GetForegroundWindow, RegisterClassW,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, SystemParametersInfoW, HWND_TOPMOST,
    LWA_ALPHA, SPI_GETWORKAREA, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE, WM_ERASEBKGND,
    WM_PAINT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

const PILL_WIDTH: i32 = 380;
const PILL_HEIGHT: i32 = 42;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillState {
    Hidden,
    Listening,
    HandsFree,
    Transcribing,
    Downloading,
    MeetingToast,
    Error,
}

struct PillData {
    state: PillState,
    text: String,
}

static PILL_DATA: OnceLock<Mutex<PillData>> = OnceLock::new();

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

/// Click-through, non-focus-stealing topmost floating status pill.
pub struct OverlayPill {
    hwnd: HWND,
    enabled: bool,
    position: PillPosition,
    margin_x: i32,
    margin_y: i32,
}

impl OverlayPill {
    pub fn create(cfg: &OverlayConfig) -> Result<Self, String> {
        let _ = PILL_DATA.set(Mutex::new(PillData {
            state: PillState::Hidden,
            text: String::new(),
        }));
        let class_name = wide("TinyQuillOverlayClass");
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };

        let wc = WNDCLASSW {
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let (x, y) = active_monitor_pill_position(
            HWND::default(),
            cfg.position,
            cfg.margin_x,
            cfg.margin_y,
        );
        let ex_style = WS_EX_TOPMOST
            | WS_EX_TOOLWINDOW
            | WS_EX_NOACTIVATE
            | WS_EX_TRANSPARENT
            | WS_EX_LAYERED;

        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(wide("TinyQuill Status").as_ptr()),
                WS_POPUP,
                x,
                y,
                PILL_WIDTH,
                PILL_HEIGHT,
                None,
                None,
                hinst,
                None,
            )
            .map_err(|e| format!("failed to create overlay window: {e}"))?
        };

        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 238, LWA_ALPHA);
            let rgn = CreateRoundRectRgn(0, 0, PILL_WIDTH, PILL_HEIGHT, 22, 22);
            let _ = SetWindowRgn(hwnd, rgn, true);
        }

        Ok(Self {
            hwnd,
            enabled: cfg.enabled,
            position: cfg.position,
            margin_x: cfg.margin_x,
            margin_y: cfg.margin_y,
        })
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_layout(&mut self, cfg: &OverlayConfig) {
        self.enabled = cfg.enabled;
        self.position = cfg.position;
        self.margin_x = cfg.margin_x;
        self.margin_y = cfg.margin_y;
    }

    pub fn update(&self, state: PillState, text: impl Into<String>) {
        if let Some(lock) = PILL_DATA.get()
            && let Ok(mut data) = lock.lock()
        {
            data.state = state;
            data.text = text.into();
        }
        unsafe {
            if !self.enabled || state == PillState::Hidden {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            } else {
                let (x, y) = active_monitor_pill_position(
                    self.hwnd,
                    self.position,
                    self.margin_x,
                    self.margin_y,
                );
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    PILL_WIDTH,
                    PILL_HEIGHT,
                    SWP_NOACTIVATE,
                );
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                let _ = InvalidateRect(self.hwnd, None, true);
            }
        }
    }

    pub fn hide(&self) {
        self.update(PillState::Hidden, "");
    }
}

fn collapse_preview_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_ws = true;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn fit_trailing_preview(raw: &str, max_width: i32, measure: impl Fn(&str) -> i32) -> String {
    let collapsed = collapse_preview_whitespace(raw);
    if collapsed.is_empty() || max_width <= 0 || measure(&collapsed) <= max_width {
        return collapsed;
    }

    let starts: Vec<usize> = collapsed.char_indices().map(|(i, _)| i).collect();
    let mut lo = 0usize;
    let mut hi = starts.len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let candidate = format!("… {}", collapsed[starts[mid]..].trim_start());
        if measure(&candidate) <= max_width {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }

    if lo >= starts.len() {
        return "…".to_string();
    }

    let byte_idx = starts[lo];
    let prev_is_non_ws = byte_idx > 0
        && collapsed[..byte_idx]
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace());
    let curr_is_non_ws = collapsed[byte_idx..]
        .chars()
        .next()
        .is_some_and(|c| !c.is_whitespace());

    if prev_is_non_ws && curr_is_non_ws {
        if let Some(ws_rel) = collapsed[byte_idx..].find(char::is_whitespace) {
            let after_ws = collapsed[byte_idx + ws_rel..].trim_start();
            if !after_ws.is_empty() {
                return format!("… {after_ws}");
            }
        }
    }

    format!("… {}", collapsed[byte_idx..].trim_start())
}

unsafe fn measure_text_width(hdc: HDC, s: &str) -> i32 {
    let utf16: Vec<u16> = OsStr::new(s).encode_wide().collect();
    if utf16.is_empty() {
        return 0;
    }
    let mut sz = SIZE::default();
    if unsafe { GetTextExtentPoint32W(hdc, &utf16, &mut sz) }.as_bool() {
        sz.cx
    } else {
        0
    }
}

fn compute_pill_origin(
    work: RECT,
    position: PillPosition,
    margin_x: i32,
    margin_y: i32,
) -> (i32, i32) {
    let center_x = work.left + (work.right - work.left - PILL_WIDTH) / 2;
    let raw_x = match position {
        PillPosition::BottomCenter | PillPosition::TopCenter => center_x,
        PillPosition::BottomLeft | PillPosition::TopLeft => work.left + margin_x,
        PillPosition::BottomRight | PillPosition::TopRight => work.right - PILL_WIDTH - margin_x,
    };
    let raw_y = match position {
        PillPosition::BottomCenter | PillPosition::BottomLeft | PillPosition::BottomRight => {
            work.bottom - PILL_HEIGHT - margin_y
        }
        PillPosition::TopCenter | PillPosition::TopLeft | PillPosition::TopRight => {
            work.top + margin_y
        }
    };
    let max_x = (work.right - PILL_WIDTH).max(work.left);
    let max_y = (work.bottom - PILL_HEIGHT).max(work.top);
    (raw_x.clamp(work.left, max_x), raw_y.clamp(work.top, max_y))
}

fn active_monitor_pill_position(
    self_hwnd: HWND,
    position: PillPosition,
    margin_x: i32,
    margin_y: i32,
) -> (i32, i32) {
    unsafe {
        let fg = GetForegroundWindow();
        let hmon = if !fg.is_invalid() && fg != self_hwnd {
            MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST)
        } else {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
        };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return compute_pill_origin(mi.rcWork, position, margin_x, margin_y);
        }
        let mut work = RECT::default();
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut work as *mut RECT as *mut _),
            Default::default(),
        );
        compute_pill_origin(work, position, margin_x, margin_y)
    }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let rect = RECT {
                left: 0,
                top: 0,
                right: PILL_WIDTH,
                bottom: PILL_HEIGHT,
            };
            let (state, text) = PILL_DATA
                .get()
                .and_then(|m| m.lock().ok())
                .map(|d| (d.state, d.text.clone()))
                .unwrap_or((PillState::Hidden, String::new()));

            // Subtle dark crimson-zinc background for errors (#29181D -> BGR 0x001D1829);
            // dark zinc (#18181B -> BGR 0x001B1818) for normal states.
            let bg_color = if state == PillState::Error {
                COLORREF(0x001D_1829)
            } else {
                COLORREF(0x001B_1818)
            };
            let bg_brush = CreateSolidBrush(bg_color);
            FillRect(hdc, &rect, bg_brush);
            let _ = DeleteObject(bg_brush);

            // COLORREF is 0x00BBGGRR
            let dot_color = match state {
                PillState::Listening => COLORREF(0x005E_C522),    // green #22C55E
                PillState::HandsFree => COLORREF(0x000B_9EF5),    // amber #F59E0B
                PillState::Transcribing => COLORREF(0x00E9_A50E), // sky #0EA5E9
                PillState::Downloading => COLORREF(0x00E9_A50E),  // sky #0EA5E9
                PillState::MeetingToast => COLORREF(0x0044_44EF), // red #EF4444
                PillState::Error => COLORREF(0x0044_44EF),        // red #EF4444
                PillState::Hidden => COLORREF(0x0071_717A),
            };
            let dot_brush = CreateSolidBrush(dot_color);
            let old_brush = SelectObject(hdc, dot_brush);
            let _ = Ellipse(hdc, 16, 15, 28, 27);
            SelectObject(hdc, old_brush);
            let _ = DeleteObject(dot_brush);

            let font = CreateFontW(
                -15,
                0,
                0,
                0,
                FW_MEDIUM.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                DEFAULT_QUALITY.0 as u32,
                FF_DONTCARE.0 as u32,
                PCWSTR(wide("Segoe UI").as_ptr()),
            );
            let old_font = SelectObject(hdc, font);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COLORREF(0x00FA_FAFA));

            let mut text_rect = RECT {
                left: 38,
                top: 0,
                right: PILL_WIDTH - 16,
                bottom: PILL_HEIGHT,
            };
            let available_width = (text_rect.right - text_rect.left - 2).max(0);
            let (display_text, draw_flags) =
                if matches!(state, PillState::Listening | PillState::HandsFree) {
                    (
                        fit_trailing_preview(&text, available_width, |s| {
                            measure_text_width(hdc, s)
                        }),
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    )
                } else {
                    (
                        text,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    )
                };
            let mut label_w = wide(&display_text);
            let label_len = label_w.len().saturating_sub(1);
            let _ = DrawTextW(hdc, &mut label_w[..label_len], &mut text_rect, draw_flags);
            SelectObject(hdc, old_font);
            let _ = DeleteObject(font);
            let _ = EndPaint(hwnd, &mut ps);
            LRESULT(0)
        },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pill_positions_on_primary_and_secondary_monitors() {
        let primary = RECT { left: 0, top: 0, right: 2560, bottom: 1392 };
        assert_eq!(compute_pill_origin(primary, PillPosition::BottomCenter, 18, 18), (1090, 1332));
        assert_eq!(compute_pill_origin(primary, PillPosition::TopCenter, 18, 18), (1090, 18));
        assert_eq!(compute_pill_origin(primary, PillPosition::TopRight, 18, 18), (2162, 18));
        assert_eq!(compute_pill_origin(primary, PillPosition::BottomLeft, 18, 18), (18, 1332));

        let left_secondary = RECT { left: -1920, top: 0, right: 0, bottom: 1032 };
        assert_eq!(compute_pill_origin(left_secondary, PillPosition::BottomCenter, 18, 18), (-1150, 972));
        assert_eq!(compute_pill_origin(left_secondary, PillPosition::TopLeft, 18, 18), (-1902, 18));
        assert_eq!(compute_pill_origin(left_secondary, PillPosition::BottomRight, 18, 18), (-398, 972));

        let right_secondary = RECT { left: 2560, top: 0, right: 4480, bottom: 1032 };
        assert_eq!(compute_pill_origin(right_secondary, PillPosition::TopRight, 18, 18), (4082, 18));
    }

    #[test]
    fn trailing_preview_keeps_short_text_unchanged() {
        let mock_measure = |s: &str| s.chars().count() as i32 * 8;
        let out = fit_trailing_preview("Hello world", 200, mock_measure);
        assert_eq!(out, "Hello world");
    }

    #[test]
    fn trailing_preview_shows_recent_words_on_word_boundary() {
        let mock_measure = |s: &str| s.chars().count() as i32 * 8;
        let max_width = 200; // 25 chars max
        let input = "This is a much longer dictation sentence with recent words";
        let out = fit_trailing_preview(input, max_width, mock_measure);
        assert!(out.starts_with("… "), "got: {out:?}");
        assert!(out.ends_with("with recent words"), "got: {out:?}");
        assert!(mock_measure(&out) <= max_width, "width={} > {max_width} for {out:?}", mock_measure(&out));
        assert!(!out.contains("ence with"), "sliced mid-word: {out:?}");
    }

    #[test]
    fn trailing_preview_falls_back_to_char_boundary_for_single_long_token() {
        let mock_measure = |s: &str| s.chars().count() as i32 * 8;
        let max_width = 120; // 15 chars max
        let input = "abcdefghijklmnopqrstuvwxyz0123456789";
        let out = fit_trailing_preview(input, max_width, mock_measure);
        assert!(out.starts_with("… "), "got: {out:?}");
        assert!(out.ends_with("456789"), "got: {out:?}");
        assert!(mock_measure(&out) <= max_width, "width={} > {max_width} for {out:?}", mock_measure(&out));
    }

    #[test]
    fn trailing_preview_collapses_newlines() {
        let mock_measure = |s: &str| s.chars().count() as i32 * 8;
        let out = fit_trailing_preview("  first line\r\nsecond\n\tthird   word  ", 400, mock_measure);
        assert_eq!(out, "first line second third word");
    }
}
