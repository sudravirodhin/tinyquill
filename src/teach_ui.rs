use crate::asr;
use crate::audio::earcon::{Earcon, EarconPlayer};
use crate::audio::mic::{MicCapture, SubscriberId};
use crate::audio::AudioChunk;
use crate::dictionary::{self, Dictionary};
use crate::errors::MicErrorInfo;
use crate::teach::{
    self, CandidateRisk, TakeOutcome, TeachCandidate, MAX_TAKE_SAMPLES, NUM_TAKES,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, GetMonitorInfoW, GetSysColorBrush, MonitorFromPoint, SetBkMode,
    CLIP_DEFAULT_PRECIS, COLOR_BTNFACE, DEFAULT_CHARSET, DEFAULT_QUALITY, FF_DONTCARE, FW_NORMAL,
    FW_SEMIBOLD, HDC, HFONT, MONITORINFO, MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetCursorPos, GetMessageW, GetWindowTextLengthW, GetWindowTextW, IsDialogMessageW,
    PostMessageW, PostQuitMessage, RegisterClassW, SendMessageW, SetForegroundWindow,
    SetWindowTextW, ShowWindow, TranslateMessage, BM_GETCHECK, BM_SETCHECK, BN_CLICKED,
    BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, EN_CHANGE, ES_AUTOHSCROLL, HMENU, IDCANCEL,
    MSG, SW_HIDE, SW_RESTORE, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE,
    WM_COMMAND, WM_CTLCOLORSTATIC, WM_DESTROY, WM_SETFONT, WNDCLASSW, WS_CAPTION, WS_CHILD,
    WS_EX_CLIENTEDGE, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

const WM_TEACH_EVENT: u32 = WM_APP + 10;

const CLIENT_W: i32 = 560;
const CLIENT_H: i32 = 540;
const MAX_CANDIDATE_ROWS: usize = 6;

const BST_UNCHECKED: usize = 0;
const BST_CHECKED: usize = 1;
const SS_LEFT_STYLE: u32 = 0x0;
const SS_NOPREFIX_STYLE: u32 = 0x80;

const ID_TARGET_EDIT: i32 = 2001;
const ID_RESET_BTN: i32 = 2002;
const ID_TAKE_BTN_BASE: i32 = 2010;
const ID_TAKE_MAIN_BASE: i32 = 2020;
const ID_TAKE_SUB_BASE: i32 = 2030;
const ID_SUMMARY_LABEL: i32 = 2040;
const ID_CAND_CHK_BASE: i32 = 2050;
const ID_FOOTER_LABEL: i32 = 2060;
const ID_SAVE_ANOTHER_BTN: i32 = 2061;
const ID_SAVE_CLOSE_BTN: i32 = 2062;
const ID_CLOSE_BTN: i32 = 2063;

pub struct TeachDialogParams {
    pub models: Arc<tinyasr::Models>,
    pub mic: Arc<MicCapture>,
    pub earcons: Arc<EarconPlayer>,
    pub dictionary_path: PathBuf,
    pub existing_dict: Arc<Dictionary>,
    pub language: String,
    pub hotword_score: f32,
    pub open_flag: Arc<AtomicBool>,
    pub recording_flag: Arc<AtomicBool>,
    pub hwnd_slot: Arc<AtomicIsize>,
    pub on_saved: Box<dyn Fn(String, usize) + Send + 'static>,
}

enum TeachUiEvent {
    MicReady {
        take_gen: u64,
        take_idx: usize,
    },
    MicError {
        take_gen: u64,
        take_idx: usize,
        info: MicErrorInfo,
    },
    Preview {
        take_gen: u64,
        take_idx: usize,
        text: String,
    },
    TakeFinished {
        take_gen: u64,
        take_idx: usize,
        result: Result<TakeOutcome, String>,
    },
}

struct ActiveTake {
    take_gen: u64,
    take_idx: usize,
    mic_sub_id: SubscriberId,
    stop_flag: Arc<AtomicBool>,
    cancel_flag: Arc<AtomicBool>,
}

struct DialogControls {
    target_edit: HWND,
    reset_btn: HWND,
    take_btns: [HWND; NUM_TAKES],
    take_mains: [HWND; NUM_TAKES],
    take_subs: [HWND; NUM_TAKES],
    summary_label: HWND,
    cand_chks: [HWND; MAX_CANDIDATE_ROWS],
    footer_label: HWND,
    save_another_btn: HWND,
    save_close_btn: HWND,
    font_regular: HFONT,
    font_bold: HFONT,
    font_small: HFONT,
}

struct TeachDialogState {
    hwnd: HWND,
    controls: DialogControls,
    models: Arc<tinyasr::Models>,
    mic: Arc<MicCapture>,
    earcons: Arc<EarconPlayer>,
    dictionary_path: PathBuf,
    existing_dict: Arc<Dictionary>,
    language: String,
    hotword_score: f32,
    recording_flag: Arc<AtomicBool>,
    on_saved: Box<dyn Fn(String, usize) + Send + 'static>,
    target: String,
    takes: [Option<TakeOutcome>; NUM_TAKES],
    take_errors: [Option<String>; NUM_TAKES],
    displayed_candidates: Vec<TeachCandidate>,
    manual_checks: HashMap<String, bool>,
    active_take: Option<ActiveTake>,
    next_take_gen: u64,
    event_tx: Sender<TeachUiEvent>,
    event_rx: Receiver<TeachUiEvent>,
}

struct OpenGuard {
    open_flag: Arc<AtomicBool>,
    recording_flag: Arc<AtomicBool>,
    hwnd_slot: Arc<AtomicIsize>,
}

impl Drop for OpenGuard {
    fn drop(&mut self) {
        self.recording_flag.store(false, Ordering::Relaxed);
        self.hwnd_slot.store(0, Ordering::Relaxed);
        self.open_flag.store(false, Ordering::Relaxed);
    }
}

thread_local! {
    static DIALOG: RefCell<Option<TeachDialogState>> = const { RefCell::new(None) };
    static SUPPRESS_TARGET_CHANGE: Cell<bool> = const { Cell::new(false) };
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn post_ui_event(hwnd_raw: isize, tx: &Sender<TeachUiEvent>, ev: TeachUiEvent) {
    let _ = tx.send(ev);
    let h = HWND(hwnd_raw as *mut _);
    unsafe {
        let _ = PostMessageW(h, WM_TEACH_EVENT, WPARAM(0), LPARAM(0));
    }
}

pub fn focus_existing(hwnd_slot: &Arc<AtomicIsize>) {
    let raw = hwnd_slot.load(Ordering::Relaxed);
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as *mut _);
    unsafe {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn close_if_open(hwnd_slot: &Arc<AtomicIsize>) {
    let raw = hwnd_slot.load(Ordering::Relaxed);
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as *mut _);
    unsafe {
        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

pub fn open_teach_dialog(params: TeachDialogParams) {
    if params
        .open_flag
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::Relaxed)
        .is_err()
    {
        focus_existing(&params.hwnd_slot);
        return;
    }

    let guard = OpenGuard {
        open_flag: Arc::clone(&params.open_flag),
        recording_flag: Arc::clone(&params.recording_flag),
        hwnd_slot: Arc::clone(&params.hwnd_slot),
    };

    if let Err(e) = thread::Builder::new()
        .name("tinyquill-teach-ui".into())
        .spawn(move || {
            let _guard = guard;
            if let Err(err) = run_dialog_thread(params) {
                tracing::error!("Teach Word dialog failed: {err}");
            }
        })
    {
        tracing::error!("failed to spawn Teach Word dialog thread: {e}");
    }
}

fn run_dialog_thread(params: TeachDialogParams) -> Result<(), String> {
    let class_name = wide("TinyQuillTeachDialogClass");
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let wc = WNDCLASSW {
        lpfnWndProc: Some(teach_wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        hbrBackground: unsafe { GetSysColorBrush(COLOR_BTNFACE) },
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: CLIENT_W,
        bottom: CLIENT_H,
    };
    unsafe {
        let _ = AdjustWindowRectEx(&mut rect, style, false, WINDOW_EX_STYLE(0));
    }
    let win_w = rect.right - rect.left;
    let win_h = rect.bottom - rect.top;
    let (win_x, win_y) = centered_origin_on_cursor_monitor(win_w, win_h);

    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(wide("TinyQuill — Teach Word").as_ptr()),
            style,
            win_x,
            win_y,
            win_w,
            win_h,
            None,
            None,
            hinst,
            None,
        )
        .map_err(|e| format!("failed to create Teach Word window: {e}"))?
    };

    params.hwnd_slot.store(hwnd.0 as isize, Ordering::Relaxed);
    let controls = create_controls(hwnd)?;
    let (event_tx, event_rx) = mpsc::channel();

    DIALOG.with(|cell| {
        *cell.borrow_mut() = Some(TeachDialogState {
            hwnd,
            controls,
            models: params.models,
            mic: params.mic,
            earcons: params.earcons,
            dictionary_path: params.dictionary_path,
            existing_dict: params.existing_dict,
            language: params.language,
            hotword_score: params.hotword_score,
            recording_flag: params.recording_flag,
            on_saved: params.on_saved,
            target: String::new(),
            takes: [None, None, None],
            take_errors: [None, None, None],
            displayed_candidates: Vec::new(),
            manual_checks: HashMap::new(),
            active_take: None,
            next_take_gen: 1,
            event_tx,
            event_rx,
        });
    });

    DIALOG.with(|cell| {
        if let Ok(mut borrow) = cell.try_borrow_mut()
            && let Some(state) = borrow.as_mut()
        {
            refresh_ui(state);
            unsafe {
                let _ = ShowWindow(state.hwnd, SW_SHOW);
                let _ = SetForegroundWindow(state.hwnd);
                let _ = SetFocus(state.controls.target_edit);
            }
        }
    });

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            if IsDialogMessageW(hwnd, &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    DIALOG.with(|cell| {
        *cell.borrow_mut() = None;
    });
    Ok(())
}

fn centered_origin_on_cursor_monitor(win_w: i32, win_h: i32) -> (i32, i32) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            let work = mi.rcWork;
            let x = work.left + ((work.right - work.left) - win_w) / 2;
            let y = work.top + ((work.bottom - work.top) - win_h) / 2;
            return (x, y);
        }
    }
    (200, 200)
}

fn make_font(height: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            DEFAULT_QUALITY.0 as u32,
            FF_DONTCARE.0 as u32,
            PCWSTR(wide("Segoe UI").as_ptr()),
        )
    }
}

fn set_font(hwnd: HWND, font: HFONT) {
    unsafe {
        let _ = SendMessageW(hwnd, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
    }
}

fn set_text(hwnd: HWND, text: &str) {
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(wide(text).as_ptr()));
    }
}

fn get_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let copied = GetWindowTextW(hwnd, &mut buf);
        if copied <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

fn create_child(
    parent: HWND,
    class: &str,
    text: &str,
    ex_style: WINDOW_EX_STYLE,
    style: WINDOW_STYLE,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: i32,
    font: HFONT,
) -> Result<HWND, String> {
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let menu = if id > 0 {
        HMENU(id as isize as *mut core::ffi::c_void)
    } else {
        HMENU::default()
    };
    let child = unsafe {
        CreateWindowExW(
            ex_style,
            PCWSTR(wide(class).as_ptr()),
            PCWSTR(wide(text).as_ptr()),
            WS_CHILD | WS_VISIBLE | style,
            x,
            y,
            w,
            h,
            parent,
            menu,
            hinst,
            None,
        )
        .map_err(|e| format!("failed to create child control {class}: {e}"))?
    };
    set_font(child, font);
    Ok(child)
}

fn create_controls(hwnd: HWND) -> Result<DialogControls, String> {
    let font_regular = make_font(-14, FW_NORMAL.0 as i32);
    let font_bold = make_font(-14, FW_SEMIBOLD.0 as i32);
    let font_small = make_font(-12, FW_NORMAL.0 as i32);
    let static_style = WINDOW_STYLE(SS_LEFT_STYLE | SS_NOPREFIX_STYLE);

    let _ = create_child(
        hwnd,
        "STATIC",
        "Target spelling (exact text to insert):",
        WINDOW_EX_STYLE(0),
        static_style,
        16,
        14,
        420,
        18,
        0,
        font_bold,
    )?;

    let target_edit = create_child(
        hwnd,
        "EDIT",
        "",
        WS_EX_CLIENTEDGE,
        WINDOW_STYLE(ES_AUTOHSCROLL as u32) | WS_TABSTOP,
        16,
        35,
        432,
        26,
        ID_TARGET_EDIT,
        font_regular,
    )?;

    let reset_btn = create_child(
        hwnd,
        "BUTTON",
        "Reset",
        WINDOW_EX_STYLE(0),
        WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_TABSTOP,
        458,
        34,
        86,
        28,
        ID_RESET_BTN,
        font_regular,
    )?;

    let _ = create_child(
        hwnd,
        "STATIC",
        "Record 3 takes to see what TinyASR hears, then review and save to dictionary.txt.",
        WINDOW_EX_STYLE(0),
        static_style,
        16,
        68,
        528,
        18,
        0,
        font_small,
    )?;

    let mut take_btns = [HWND::default(); NUM_TAKES];
    let mut take_mains = [HWND::default(); NUM_TAKES];
    let mut take_subs = [HWND::default(); NUM_TAKES];
    for i in 0..NUM_TAKES {
        let ry = 96 + (i as i32) * 68;
        take_btns[i] = create_child(
            hwnd,
            "BUTTON",
            &format!("Record Take {}", i + 1),
            WINDOW_EX_STYLE(0),
            WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_TABSTOP,
            16,
            ry + 4,
            114,
            30,
            ID_TAKE_BTN_BASE + i as i32,
            font_regular,
        )?;
        take_mains[i] = create_child(
            hwnd,
            "STATIC",
            "",
            WINDOW_EX_STYLE(0),
            static_style,
            142,
            ry + 2,
            402,
            20,
            ID_TAKE_MAIN_BASE + i as i32,
            font_bold,
        )?;
        take_subs[i] = create_child(
            hwnd,
            "STATIC",
            "",
            WINDOW_EX_STYLE(0),
            static_style,
            142,
            ry + 24,
            402,
            34,
            ID_TAKE_SUB_BASE + i as i32,
            font_small,
        )?;
    }

    let summary_label = create_child(
        hwnd,
        "STATIC",
        "",
        WINDOW_EX_STYLE(0),
        static_style,
        16,
        304,
        528,
        20,
        ID_SUMMARY_LABEL,
        font_bold,
    )?;

    let mut cand_chks = [HWND::default(); MAX_CANDIDATE_ROWS];
    for (i, slot) in cand_chks.iter_mut().enumerate() {
        let cy = 328 + (i as i32) * 24;
        let chk = create_child(
            hwnd,
            "BUTTON",
            "",
            WINDOW_EX_STYLE(0),
            WINDOW_STYLE(BS_AUTOCHECKBOX as u32) | WS_TABSTOP,
            20,
            cy,
            524,
            22,
            ID_CAND_CHK_BASE + i as i32,
            font_regular,
        )?;
        unsafe {
            let _ = ShowWindow(chk, SW_HIDE);
        }
        *slot = chk;
    }

    let footer_label = create_child(
        hwnd,
        "STATIC",
        "",
        WINDOW_EX_STYLE(0),
        static_style,
        16,
        476,
        528,
        18,
        ID_FOOTER_LABEL,
        font_small,
    )?;

    let save_another_btn = create_child(
        hwnd,
        "BUTTON",
        "Save && Another",
        WINDOW_EX_STYLE(0),
        WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_TABSTOP,
        212,
        500,
        122,
        28,
        ID_SAVE_ANOTHER_BTN,
        font_regular,
    )?;

    let save_close_btn = create_child(
        hwnd,
        "BUTTON",
        "Save && Close",
        WINDOW_EX_STYLE(0),
        WINDOW_STYLE(BS_DEFPUSHBUTTON as u32) | WS_TABSTOP,
        342,
        500,
        114,
        28,
        ID_SAVE_CLOSE_BTN,
        font_regular,
    )?;

    let _ = create_child(
        hwnd,
        "BUTTON",
        "Close",
        WINDOW_EX_STYLE(0),
        WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_TABSTOP,
        464,
        500,
        80,
        28,
        ID_CLOSE_BTN,
        font_regular,
    )?;

    Ok(DialogControls {
        target_edit,
        reset_btn,
        take_btns,
        take_mains,
        take_subs,
        summary_label,
        cand_chks,
        footer_label,
        save_another_btn,
        save_close_btn,
        font_regular,
        font_bold,
        font_small,
    })
}

unsafe extern "system" fn teach_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TEACH_EVENT => {
            drain_ui_events();
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC => {
            let hdc = HDC(wparam.0 as *mut _);
            unsafe {
                let _ = SetBkMode(hdc, TRANSPARENT);
                let brush = GetSysColorBrush(COLOR_BTNFACE);
                LRESULT(brush.0 as isize)
            }
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            handle_command(id, code);
            LRESULT(0)
        }
        WM_CLOSE => {
            DIALOG.with(|cell| {
                if let Ok(mut borrow) = cell.try_borrow_mut()
                    && let Some(state) = borrow.as_mut()
                {
                    cancel_active_take(state);
                }
            });
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            DIALOG.with(|cell| {
                if let Ok(mut borrow) = cell.try_borrow_mut()
                    && let Some(state) = borrow.as_mut()
                {
                    cancel_active_take(state);
                    unsafe {
                        let _ = DeleteObject(state.controls.font_regular);
                        let _ = DeleteObject(state.controls.font_bold);
                        let _ = DeleteObject(state.controls.font_small);
                    }
                }
            });
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn handle_command(id: i32, code: u32) {
    let mut should_close = false;
    DIALOG.with(|cell| {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return;
        };
        let Some(state) = borrow.as_mut() else {
            return;
        };

        if id == ID_TARGET_EDIT && code == EN_CHANGE {
            if SUPPRESS_TARGET_CHANGE.with(|f| f.get()) {
                return;
            }
            state.target = get_text(state.controls.target_edit);
            refresh_ui(state);
            return;
        }

        if code != BN_CLICKED {
            return;
        }

        match id {
            x if x == ID_RESET_BTN => {
                reset_dialog(state, "");
            }
            x if x >= ID_TAKE_BTN_BASE && x < ID_TAKE_BTN_BASE + NUM_TAKES as i32 => {
                let idx = (x - ID_TAKE_BTN_BASE) as usize;
                on_take_button(state, idx);
            }
            x if x >= ID_CAND_CHK_BASE && x < ID_CAND_CHK_BASE + MAX_CANDIDATE_ROWS as i32 => {
                let row = (x - ID_CAND_CHK_BASE) as usize;
                if let Some(cand) = state.displayed_candidates.get(row) {
                    let checked = unsafe {
                        SendMessageW(state.controls.cand_chks[row], BM_GETCHECK, WPARAM(0), LPARAM(0))
                            .0 as usize
                            == BST_CHECKED
                    };
                    state
                        .manual_checks
                        .insert(cand.heard.to_lowercase(), checked);
                }
            }
            x if x == ID_SAVE_ANOTHER_BTN => {
                if let Some(msg) = save_entries(state) {
                    reset_dialog(state, &msg);
                }
            }
            x if x == ID_SAVE_CLOSE_BTN => {
                if save_entries(state).is_some() {
                    should_close = true;
                }
            }
            x if x == ID_CLOSE_BTN => {
                should_close = true;
            }
            x if x == IDCANCEL.0 => {
                if state.active_take.is_some() {
                    cancel_active_take(state);
                    set_text(state.controls.footer_label, "Recording cancelled.");
                    refresh_ui(state);
                } else {
                    should_close = true;
                }
            }
            _ => {}
        }
    });

    if should_close {
        DIALOG.with(|cell| {
            if let Ok(borrow) = cell.try_borrow()
                && let Some(state) = borrow.as_ref()
            {
                unsafe {
                    let _ = PostMessageW(state.hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        });
    }
}

fn reset_dialog(state: &mut TeachDialogState, footer_msg: &str) {
    cancel_active_take(state);
    state.target.clear();
    state.takes = [None, None, None];
    state.take_errors = [None, None, None];
    state.displayed_candidates.clear();
    state.manual_checks.clear();

    SUPPRESS_TARGET_CHANGE.with(|f| f.set(true));
    set_text(state.controls.target_edit, "");
    SUPPRESS_TARGET_CHANGE.with(|f| f.set(false));

    set_text(state.controls.footer_label, footer_msg);
    refresh_ui(state);
    unsafe {
        let _ = SetFocus(state.controls.target_edit);
    }
}

fn on_take_button(state: &mut TeachDialogState, idx: usize) {
    if let Some(active) = state.active_take.as_ref() {
        if active.take_idx == idx {
            active.stop_flag.store(true, Ordering::Relaxed);
            state.mic.unsubscribe(active.mic_sub_id);
            set_text(
                state.controls.take_mains[idx],
                "Finishing take...",
            );
            unsafe {
                let _ = EnableWindow(state.controls.take_btns[idx], false);
            }
        }
        return;
    }

    let target = state.target.trim().to_string();
    if target.is_empty() {
        set_text(
            state.controls.footer_label,
            "Type a target spelling before recording.",
        );
        unsafe {
            let _ = SetFocus(state.controls.target_edit);
        }
        return;
    }

    state.take_errors[idx] = None;
    let take_gen = state.next_take_gen;
    state.next_take_gen = state.next_take_gen.wrapping_add(1);

    let (audio_tx, audio_rx) = mpsc::channel::<AudioChunk>();
    let stop_flag = Arc::new(AtomicBool::new(false));
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let hwnd_raw = state.hwnd.0 as isize;

    let tx_ready = state.event_tx.clone();
    let tx_err = state.event_tx.clone();
    let tx_disc = state.event_tx.clone();
    // Keep no extra clone of `audio_tx`, and disable pre-roll so mouse clicks aren't prepended.
    let mic_sub_id = state.mic.subscribe_session(
        audio_tx,
        false,
        move || {
            post_ui_event(hwnd_raw, &tx_ready, TeachUiEvent::MicReady { take_gen, take_idx: idx });
        },
        move |info| {
            post_ui_event(
                hwnd_raw,
                &tx_err,
                TeachUiEvent::MicError {
                    take_gen,
                    take_idx: idx,
                    info,
                },
            );
        },
        move |info| {
            post_ui_event(
                hwnd_raw,
                &tx_disc,
                TeachUiEvent::MicError {
                    take_gen,
                    take_idx: idx,
                    info,
                },
            );
        },
    );

    state.recording_flag.store(true, Ordering::Relaxed);
    state.active_take = Some(ActiveTake {
        take_gen,
        take_idx: idx,
        mic_sub_id,
        stop_flag: Arc::clone(&stop_flag),
        cancel_flag: Arc::clone(&cancel_flag),
    });

    set_text(state.controls.footer_label, "Listening... speak clearly, or click Stop.");
    refresh_ui(state);

    let hw_with = state
        .existing_dict
        .decoder_hotwords_with_priority(Some(&target), None);
    let hw_without = state
        .existing_dict
        .decoder_hotwords_with_priority(None, Some(&target));

    let models = Arc::clone(&state.models);
    let mic = Arc::clone(&state.mic);
    let language = state.language.clone();
    let hotword_score = state.hotword_score;
    let tx_worker = state.event_tx.clone();

    let spawn_res = thread::Builder::new()
        .name("tinyquill-teach-take".into())
        .spawn(move || {
            let started = Instant::now();
            let mut session =
                match tinyasr::Session::new(&models, &language, tinyasr::Options::default()) {
                    Ok(s) => s,
                    Err(e) => {
                        mic.unsubscribe(mic_sub_id);
                        post_ui_event(
                            hwnd_raw,
                            &tx_worker,
                            TeachUiEvent::TakeFinished {
                                take_gen,
                                take_idx: idx,
                                result: Err(format!("tinyasr Session::new failed: {e}")),
                            },
                        );
                        return;
                    }
                };
            if !hw_with.is_empty() {
                let refs: Vec<&str> = hw_with.iter().map(String::as_str).collect();
                session.set_context_phrases(&refs, hotword_score);
            }

            let mut committed: Vec<tinyasr::Word> = Vec::new();
            let mut open: Vec<tinyasr::Word> = Vec::new();
            let mut tail: Vec<tinyasr::Word> = Vec::new();
            let mut captured: Vec<f32> = Vec::new();
            let mut auto_stopped = false;

            loop {
                if cancel_flag.load(Ordering::Relaxed) || stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                match audio_rx.recv_timeout(Duration::from_millis(40)) {
                    Ok(chunk) => {
                        if chunk.samples_16k.is_empty() {
                            continue;
                        }
                        let remaining = MAX_TAKE_SAMPLES.saturating_sub(captured.len());
                        if remaining == 0 {
                            break;
                        }
                        let slice = &chunk.samples_16k[..chunk.samples_16k.len().min(remaining)];
                        captured.extend_from_slice(slice);

                        let events = session.push(slice);
                        let got_commit_speech = events.iter().any(|ev| match ev {
                            tinyasr::Event::Commit(ws) => ws
                                .iter()
                                .any(|w| w.text.chars().any(|c| c.is_alphanumeric())),
                            _ => false,
                        });
                        if asr::apply_events(events, &mut committed, &mut open, &mut tail) {
                            let mut preview = committed.clone();
                            preview.extend(open.iter().cloned());
                            preview.extend(tail.iter().cloned());
                            let text = asr::join_words(&preview);
                            if !text.trim().is_empty() {
                                post_ui_event(
                                    hwnd_raw,
                                    &tx_worker,
                                    TeachUiEvent::Preview {
                                        take_gen,
                                        take_idx: idx,
                                        text,
                                    },
                                );
                            }
                        }
                        if got_commit_speech {
                            auto_stopped = true;
                            break;
                        }
                        if captured.len() >= MAX_TAKE_SAMPLES {
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }

            mic.unsubscribe(mic_sub_id);

            if cancel_flag.load(Ordering::Relaxed) {
                return;
            }

            let duration_ms = started.elapsed().as_millis() as u64;
            if captured.is_empty() {
                post_ui_event(
                    hwnd_raw,
                    &tx_worker,
                    TeachUiEvent::TakeFinished {
                        take_gen,
                        take_idx: idx,
                        result: Ok(TakeOutcome {
                            raw_with_hotword: String::new(),
                            raw_without_hotword: String::new(),
                            duration_ms,
                            allow_carrier: idx == 2,
                        }),
                    },
                );
                return;
            }

            if !auto_stopped {
                let silence = [0.0f32; 5120];
                let sil_events = session.push(&silence);
                asr::apply_events(sil_events, &mut committed, &mut open, &mut tail);
            }
            let finish_events = session.finish();
            asr::apply_events(finish_events, &mut committed, &mut open, &mut tail);
            let raw_with_hotword = asr::join_words(&committed).trim().to_string();

            let raw_without_hotword = match asr::transcribe_samples_raw(
                &models,
                &language,
                &captured,
                &hw_without,
                hotword_score,
            ) {
                Ok(t) => t,
                Err(e) => {
                    post_ui_event(
                        hwnd_raw,
                        &tx_worker,
                        TeachUiEvent::TakeFinished {
                            take_gen,
                            take_idx: idx,
                            result: Err(e),
                        },
                    );
                    return;
                }
            };

            post_ui_event(
                hwnd_raw,
                &tx_worker,
                TeachUiEvent::TakeFinished {
                    take_gen,
                    take_idx: idx,
                    result: Ok(TakeOutcome {
                        raw_with_hotword,
                        raw_without_hotword,
                        duration_ms,
                        allow_carrier: idx == 2,
                    }),
                },
            );
        });

    if let Err(e) = spawn_res {
        cancel_active_take(state);
        state.take_errors[idx] = Some(format!("failed to start take: {e}"));
        refresh_ui(state);
    }
}

fn cancel_active_take(state: &mut TeachDialogState) {
    if let Some(active) = state.active_take.take() {
        active.cancel_flag.store(true, Ordering::Relaxed);
        active.stop_flag.store(true, Ordering::Relaxed);
        state.mic.unsubscribe(active.mic_sub_id);
    }
    state.recording_flag.store(false, Ordering::Relaxed);
}

fn drain_ui_events() {
    DIALOG.with(|cell| {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return;
        };
        let Some(state) = borrow.as_mut() else {
            return;
        };
        let events: Vec<TeachUiEvent> = state.event_rx.try_iter().collect();
        for ev in events {
            match ev {
                TeachUiEvent::MicReady { take_gen, take_idx } => {
                    if state
                        .active_take
                        .as_ref()
                        .is_some_and(|a| a.take_gen == take_gen && a.take_idx == take_idx)
                    {
                        state.earcons.play(Earcon::Ready);
                        set_text(
                            state.controls.take_mains[take_idx],
                            "Listening...",
                        );
                    }
                }
                TeachUiEvent::MicError {
                    take_gen,
                    take_idx,
                    info,
                } => {
                    if state
                        .active_take
                        .as_ref()
                        .is_some_and(|a| a.take_gen == take_gen && a.take_idx == take_idx)
                    {
                        tracing::error!("teach mic error (take {}): {}", take_idx + 1, info.raw);
                        cancel_active_take(state);
                        state.earcons.play(Earcon::Cancel);
                        let msg = info.pill_message();
                        state.take_errors[take_idx] = Some(msg.clone());
                        set_text(state.controls.footer_label, &msg);
                        refresh_ui(state);
                    }
                }
                TeachUiEvent::Preview {
                    take_gen,
                    take_idx,
                    text,
                } => {
                    if state
                        .active_take
                        .as_ref()
                        .is_some_and(|a| a.take_gen == take_gen && a.take_idx == take_idx)
                    {
                        set_text(
                            state.controls.take_mains[take_idx],
                            &format!("Hearing: {text}"),
                        );
                    }
                }
                TeachUiEvent::TakeFinished {
                    take_gen,
                    take_idx,
                    result,
                } => {
                    if !state
                        .active_take
                        .as_ref()
                        .is_some_and(|a| a.take_gen == take_gen && a.take_idx == take_idx)
                    {
                        continue;
                    }
                    state.active_take = None;
                    state.recording_flag.store(false, Ordering::Relaxed);
                    match result {
                        Ok(outcome) => {
                            let has_speech = !outcome.raw_with_hotword.trim().is_empty()
                                || !outcome.raw_without_hotword.trim().is_empty();
                            if has_speech {
                                state.earcons.play(Earcon::Done);
                                state.takes[take_idx] = Some(outcome);
                                state.take_errors[take_idx] = None;
                                set_text(state.controls.footer_label, "");
                                refresh_ui(state);
                                focus_next_action(state);
                            } else {
                                state.earcons.play(Earcon::Cancel);
                                state.take_errors[take_idx] =
                                    Some("No speech detected — click Redo to try again.".to_string());
                                set_text(state.controls.footer_label, "No speech detected.");
                                refresh_ui(state);
                            }
                        }
                        Err(err) => {
                            state.earcons.play(Earcon::Cancel);
                            state.take_errors[take_idx] = Some(err);
                            set_text(state.controls.footer_label, "Recognition failed.");
                            refresh_ui(state);
                        }
                    }
                }
            }
        }
    });
}

fn focus_next_action(state: &TeachDialogState) {
    if let Some(next_idx) = (0..NUM_TAKES).find(|&i| state.takes[i].is_none()) {
        unsafe {
            let _ = SetFocus(state.controls.take_btns[next_idx]);
        }
    } else {
        unsafe {
            let _ = SetFocus(state.controls.save_close_btn);
        }
    }
}

fn save_entries(state: &mut TeachDialogState) -> Option<String> {
    let target = state.target.trim().to_string();
    if target.is_empty() {
        set_text(
            state.controls.footer_label,
            "Type a target spelling before saving.",
        );
        unsafe {
            let _ = SetFocus(state.controls.target_edit);
        }
        return None;
    }

    let mut selected = Vec::new();
    for (row, cand) in state.displayed_candidates.iter().enumerate() {
        if matches!(cand.risk, CandidateRisk::AlreadyInDictionary) {
            continue;
        }
        let checked = unsafe {
            SendMessageW(state.controls.cand_chks[row], BM_GETCHECK, WPARAM(0), LPARAM(0)).0 as usize
                == BST_CHECKED
        };
        if checked {
            selected.push(cand.heard.clone());
        }
    }

    match dictionary::append_teach_entries(&state.dictionary_path, &target, &selected) {
        Ok(added_lines) => {
            if let Ok(raw) = std::fs::read_to_string(&state.dictionary_path) {
                state.existing_dict = Arc::new(dictionary::parse_dictionary(&raw));
            }
            (state.on_saved)(target.clone(), added_lines);
            let msg = if added_lines > 0 {
                format!("Saved \"{target}\" (+{added_lines} new line(s)) to dictionary.txt.")
            } else {
                format!("\"{target}\" and selected rules were already in dictionary.txt.")
            };
            Some(msg)
        }
        Err(e) => {
            set_text(
                state.controls.footer_label,
                &format!("Failed to save: {e}"),
            );
            None
        }
    }
}

fn format_counts(c: &TeachCandidate) -> String {
    match (c.seen_with_hotword, c.seen_without_hotword) {
        (a, 0) => format!("with hotword {a}x"),
        (0, b) => format!("without hotword {b}x"),
        (a, b) => format!("with {a}x / without {b}x"),
    }
}

fn refresh_ui(state: &mut TeachDialogState) {
    let target = state.target.trim().to_string();
    let active_idx = state.active_take.as_ref().map(|a| a.take_idx);
    let busy = active_idx.is_some();

    unsafe {
        let _ = EnableWindow(state.controls.target_edit, !busy);
        let _ = EnableWindow(state.controls.reset_btn, !busy);
        let _ = EnableWindow(state.controls.save_another_btn, !busy && !target.is_empty());
        let _ = EnableWindow(state.controls.save_close_btn, !busy && !target.is_empty());
    }

    for i in 0..NUM_TAKES {
        let is_this_active = active_idx == Some(i);
        let btn_label = if is_this_active {
            "Stop".to_string()
        } else if state.takes[i].is_some() || state.take_errors[i].is_some() {
            format!("Redo Take {}", i + 1)
        } else {
            format!("Record Take {}", i + 1)
        };
        set_text(state.controls.take_btns[i], &btn_label);
        unsafe {
            let _ = EnableWindow(state.controls.take_btns[i], is_this_active || !busy);
        }

        if is_this_active {
            set_text(state.controls.take_mains[i], "Opening microphone...");
            set_text(
                state.controls.take_subs[i],
                &teach::take_prompt(i, &target),
            );
        } else if let Some(ref err) = state.take_errors[i] {
            set_text(state.controls.take_mains[i], &format!("Take {}: Issue", i + 1));
            set_text(state.controls.take_subs[i], err);
        } else if let Some(ref take) = state.takes[i] {
            let disp = teach::extract_take_display(take, &target);
            let with_lbl = if disp.heard_with_hotword.is_empty() {
                "(none)"
            } else {
                &disp.heard_with_hotword
            };
            let without_lbl = if disp.heard_without_hotword.is_empty() {
                "(none)"
            } else {
                &disp.heard_without_hotword
            };
            let exact = !target.is_empty()
                && disp.heard_with_hotword.eq_ignore_ascii_case(&target);
            let main = if exact {
                format!("Take {}: Matched \"{}\" (with hotword)", i + 1, disp.heard_with_hotword)
            } else {
                format!("Take {}: Heard \"{with_lbl}\"", i + 1)
            };
            let carrier_note = if disp.used_carrier {
                " [carrier stripped]"
            } else {
                ""
            };
            let sub = format!(
                "Without hotword: \"{without_lbl}\"{carrier_note}  ({:.1}s)",
                take.duration_ms as f64 / 1000.0
            );
            set_text(state.controls.take_mains[i], &main);
            set_text(state.controls.take_subs[i], &sub);
        } else {
            set_text(state.controls.take_mains[i], &format!("Take {}: Not recorded", i + 1));
            set_text(state.controls.take_subs[i], &teach::take_prompt(i, &target));
        }
    }

    let summary = teach::build_teach_summary(&target, &state.takes, &state.existing_dict);
    let summary_text = if summary.takes_completed == 0 {
        "Proposed dictionary rules (record 1-3 takes above):".to_string()
    } else if summary.candidates.is_empty() {
        format!(
            "Hotword matched {}/{} take(s) — saving adds \"{}\" as canonical.",
            summary.hotword_exact_matches, summary.takes_completed, target
        )
    } else {
        format!(
            "Proposed rules ({} take(s), {} exact hotword match(es)):",
            summary.takes_completed, summary.hotword_exact_matches
        )
    };
    set_text(state.controls.summary_label, &summary_text);

    state.displayed_candidates = summary
        .candidates
        .into_iter()
        .take(MAX_CANDIDATE_ROWS)
        .collect();

    for row in 0..MAX_CANDIDATE_ROWS {
        let chk = state.controls.cand_chks[row];
        if let Some(cand) = state.displayed_candidates.get(row) {
            let (label, enabled, checked) = match &cand.risk {
                CandidateRisk::Safe => {
                    let key = cand.heard.to_lowercase();
                    let chk_val = state
                        .manual_checks
                        .get(&key)
                        .copied()
                        .unwrap_or(cand.selected_by_default);
                    (
                        format!(
                            "{} => {}   ({})",
                            cand.heard,
                            cand.target,
                            format_counts(cand)
                        ),
                        !busy,
                        chk_val,
                    )
                }
                CandidateRisk::ShortOrCommonWord { reason } => {
                    let key = cand.heard.to_lowercase();
                    let chk_val = state
                        .manual_checks
                        .get(&key)
                        .copied()
                        .unwrap_or(cand.selected_by_default);
                    (
                        format!("{} => {}   [!] {reason}", cand.heard, cand.target),
                        !busy,
                        chk_val,
                    )
                }
                CandidateRisk::AlreadyInDictionary => (
                    format!(
                        "{} => {}   (already in dictionary.txt)",
                        cand.heard, cand.target
                    ),
                    false,
                    false,
                ),
                CandidateRisk::AlreadyMatchesTarget => continue,
            };
            set_text(chk, &label);
            unsafe {
                let _ = SendMessageW(
                    chk,
                    BM_SETCHECK,
                    WPARAM(if checked { BST_CHECKED } else { BST_UNCHECKED }),
                    LPARAM(0),
                );
                let _ = EnableWindow(chk, enabled);
                let _ = ShowWindow(chk, SW_SHOW);
            }
        } else {
            unsafe {
                let _ = ShowWindow(chk, SW_HIDE);
            }
        }
    }
}
