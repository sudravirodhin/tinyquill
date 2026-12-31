use crate::config::{HotkeyChord, HotkeyConfig};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT,
    VK_RWIN, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
    KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN,
    WM_SYSKEYUP,
};

/// Tag placed on synthetic keystrokes (`0xE8` mask key and `Ctrl+V` paste) so our hook ignores them.
pub const TINYQUILL_EXTRA_INFO: usize = 0x5451_5549; // "TQUI"
const UNASSIGNED_MASK_VK: u16 = 0xE8;
const SHORTCUT_GUARD_MS: u64 = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    StartDictation { hands_free: bool },
    FinishDictation,
    CancelDictation { silent: bool },
    SuppressStartMenu,
    ToggleMeeting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    HoldActive {
        started_at: Instant,
    },
    HandsFreeLocked,
}

/// Pure, unit-testable hotkey state machine supporting hold-to-talk, double-tap hands-free lock,
/// `Esc` cancel, and virtual-desktop shortcut pass-through (`Ctrl+Win+Left/Right/D`).
pub struct HotkeyStateMachine {
    chord: HotkeyChord,
    short_tap: Duration,
    double_tap_window: Duration,
    ctrl_down: bool,
    win_down: bool,
    shift_down: bool,
    alt_left_down: bool,
    alt_right_down: bool,
    space_down: bool,
    m_down: bool,
    meeting_hotkey_enabled: bool,
    state: State,
    last_short_tap: Option<Instant>,
    wait_full_release: bool,
}

impl HotkeyStateMachine {
    pub fn new(cfg: &HotkeyConfig) -> Self {
        Self {
            chord: cfg.chord,
            short_tap: Duration::from_millis(cfg.short_tap_ms.clamp(100, 1000)),
            double_tap_window: Duration::from_millis(cfg.double_tap_window_ms.clamp(150, 1500)),
            ctrl_down: false,
            win_down: false,
            shift_down: false,
            alt_left_down: false,
            alt_right_down: false,
            space_down: false,
            m_down: false,
            meeting_hotkey_enabled: true,
            state: State::Idle,
            last_short_tap: None,
            wait_full_release: false,
        }
    }

    pub fn set_meeting_hotkey_enabled(&mut self, enabled: bool) {
        self.meeting_hotkey_enabled = enabled;
    }

    pub fn update_config(&mut self, cfg: &HotkeyConfig) {
        let chord_changed = self.chord != cfg.chord;
        self.chord = cfg.chord;
        self.short_tap = Duration::from_millis(cfg.short_tap_ms.clamp(100, 1000));
        self.double_tap_window = Duration::from_millis(cfg.double_tap_window_ms.clamp(150, 1500));
        if chord_changed {
            self.state = State::Idle;
            self.last_short_tap = None;
            self.wait_full_release = false;
        }
    }

    fn is_chord_down(&self) -> bool {
        match self.chord {
            HotkeyChord::CtrlWin => self.ctrl_down && self.win_down,
            HotkeyChord::RightAlt => self.alt_right_down,
            HotkeyChord::CtrlShiftSpace => self.ctrl_down && self.shift_down && self.space_down,
        }
    }

    fn is_chord_vk(&self, vk: u16) -> bool {
        match self.chord {
            HotkeyChord::CtrlWin => matches!(vk, 0xA2 | 0xA3 | 0x5B | 0x5C), // L/R Ctrl, L/R Win
            HotkeyChord::RightAlt => vk == 0xA5,                             // RMenu
            HotkeyChord::CtrlShiftSpace => matches!(vk, 0xA2 | 0xA3 | 0xA0 | 0xA1 | 0x20),
        }
    }

    fn is_any_modifier(vk: u16) -> bool {
        matches!(
            vk,
            0xA0 | 0xA1 | 0xA2 | 0xA3 | 0xA4 | 0xA5 | 0x5B | 0x5C | 0x10 | 0x11 | 0x12
        )
    }

    pub fn on_key(&mut self, vk: u16, is_down: bool, now: Instant) -> Vec<HotkeyAction> {
        let mut actions = Vec::new();
        let was_chord_down = self.is_chord_down();

        match vk {
            0xA2 | 0xA3 | 0x11 => self.ctrl_down = is_down,
            0x5B | 0x5C => self.win_down = is_down,
            0xA0 | 0xA1 | 0x10 => self.shift_down = is_down,
            0xA4 | 0x12 => self.alt_left_down = is_down,
            0xA5 => self.alt_right_down = is_down,
            0x20 => self.space_down = is_down,
            0x4D => {
                let was_m_down = self.m_down;
                self.m_down = is_down;
                if is_down
                    && !was_m_down
                    && self.meeting_hotkey_enabled
                    && self.ctrl_down
                    && (self.alt_left_down || self.alt_right_down)
                    && !self.win_down
                    && !self.shift_down
                {
                    actions.push(HotkeyAction::ToggleMeeting);
                    return actions;
                }
            }
            _ => {}
        }

        let now_chord_down = self.is_chord_down();
        if !now_chord_down && !self.is_any_chord_key_down() {
            self.wait_full_release = false;
        }

        // Handle Escape canceling active hands-free dictation.
        if is_down && vk == VK_ESCAPE.0 && self.state == State::HandsFreeLocked {
            self.state = State::Idle;
            self.last_short_tap = None;
            actions.push(HotkeyAction::CancelDictation { silent: false });
            return actions;
        }

        // Pass through OS chords like Ctrl+Win+Left/Right/D during early hold.
        if is_down
            && !Self::is_any_modifier(vk)
            && !self.is_chord_vk(vk)
            && let State::HoldActive { started_at, .. } = self.state
            && now.duration_since(started_at) <= Duration::from_millis(SHORTCUT_GUARD_MS)
        {
            self.state = State::Idle;
            self.last_short_tap = None;
            self.wait_full_release = true;
            actions.push(HotkeyAction::CancelDictation { silent: true });
            return actions;
        }

        // Chord pressed edge.
        if !was_chord_down && now_chord_down && !self.wait_full_release {
            match self.state {
                State::Idle => {
                    if self.chord == HotkeyChord::CtrlWin {
                        actions.push(HotkeyAction::SuppressStartMenu);
                    }
                    let is_double_tap = self
                        .last_short_tap
                        .is_some_and(|t| now.duration_since(t) <= self.double_tap_window);
                    if is_double_tap {
                        self.last_short_tap = None;
                        self.state = State::HandsFreeLocked;
                        self.wait_full_release = true;
                        actions.push(HotkeyAction::StartDictation { hands_free: true });
                    } else {
                        self.state = State::HoldActive { started_at: now };
                        actions.push(HotkeyAction::StartDictation { hands_free: false });
                    }
                }
                State::HandsFreeLocked => {
                    if self.chord == HotkeyChord::CtrlWin {
                        actions.push(HotkeyAction::SuppressStartMenu);
                    }
                    self.state = State::Idle;
                    self.last_short_tap = None;
                    self.wait_full_release = true;
                    actions.push(HotkeyAction::FinishDictation);
                }
                State::HoldActive { .. } => {}
            }
            return actions;
        }

        // Chord released edge while holding.
        if was_chord_down
            && !now_chord_down
            && let State::HoldActive { started_at, .. } = self.state
        {
            let held = now.duration_since(started_at);
            self.state = State::Idle;
            if held < self.short_tap {
                self.last_short_tap = Some(now);
                actions.push(HotkeyAction::CancelDictation { silent: true });
            } else {
                self.last_short_tap = None;
                actions.push(HotkeyAction::FinishDictation);
            }
        }

        actions
    }

    fn is_any_chord_key_down(&self) -> bool {
        match self.chord {
            HotkeyChord::CtrlWin => self.ctrl_down || self.win_down,
            HotkeyChord::RightAlt => self.alt_right_down,
            HotkeyChord::CtrlShiftSpace => self.ctrl_down || self.shift_down || self.space_down,
        }
    }

    pub fn notify_manual_start(&mut self) {
        self.state = State::HandsFreeLocked;
        self.last_short_tap = None;
    }

    pub fn notify_manual_stop(&mut self) {
        self.state = State::Idle;
        self.last_short_tap = None;
    }
}

struct HookContext {
    machine: HotkeyStateMachine,
    action_tx: Sender<HotkeyAction>,
}

static HOOK_CTX: OnceLock<Mutex<HookContext>> = OnceLock::new();

pub struct HotkeyHook {
    thread_id: u32,
    action_rx: Receiver<HotkeyAction>,
    _thread: JoinHandle<()>,
}

impl HotkeyHook {
    pub fn start(
        cfg: &HotkeyConfig,
        meeting_hotkey_enabled: bool,
        on_event: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let (action_tx, action_rx) = mpsc::channel();
        let mut machine = HotkeyStateMachine::new(cfg);
        machine.set_meeting_hotkey_enabled(meeting_hotkey_enabled);
        let _ = HOOK_CTX.set(Mutex::new(HookContext {
            machine,
            action_tx,
        }));

        let (tid_tx, tid_rx) = mpsc::channel();
        let wake = std::sync::Arc::new(on_event);
        let thread = thread::Builder::new()
            .name("tinyquill-hotkey".into())
            .spawn(move || hotkey_thread_main(tid_tx, wake))
            .expect("failed to spawn hotkey thread");

        let thread_id = tid_rx.recv().unwrap_or(0);
        Self {
            thread_id,
            action_rx,
            _thread: thread,
        }
    }

    pub fn try_recv(&self) -> Option<HotkeyAction> {
        self.action_rx.try_recv().ok()
    }

    pub fn notify_manual_start(&self) {
        if let Some(ctx) = HOOK_CTX.get()
            && let Ok(mut g) = ctx.lock()
        {
            g.machine.notify_manual_start();
        }
    }

    pub fn notify_manual_stop(&self) {
        if let Some(ctx) = HOOK_CTX.get()
            && let Ok(mut g) = ctx.lock()
        {
            g.machine.notify_manual_stop();
        }
    }

    pub fn update_config(&self, cfg: &HotkeyConfig) {
        if let Some(ctx) = HOOK_CTX.get()
            && let Ok(mut g) = ctx.lock()
        {
            g.machine.update_config(cfg);
        }
    }

    pub fn set_meeting_hotkey_enabled(&self, enabled: bool) {
        if let Some(ctx) = HOOK_CTX.get()
            && let Ok(mut g) = ctx.lock()
        {
            g.machine.set_meeting_hotkey_enabled(enabled);
        }
    }
}

impl Drop for HotkeyHook {
    fn drop(&mut self) {
        if self.thread_id != 0 {
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }
}

static WAKE_CB: OnceLock<std::sync::Arc<dyn Fn() + Send + Sync>> = OnceLock::new();

fn hotkey_thread_main(tid_tx: Sender<u32>, wake: std::sync::Arc<dyn Fn() + Send + Sync>) {
    let _ = WAKE_CB.set(wake);
    unsafe {
        let tid = GetCurrentThreadId();
        let _ = tid_tx.send(tid);
        let hmod = GetModuleHandleW(None).unwrap_or_default();
        let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), hmod, 0) {
            Ok(h) => h,
            Err(e) => {
                tracing::error!("SetWindowsHookExW failed: {e}");
                return;
            }
        };

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {}

        let _ = UnhookWindowsHookEx(hook);
    }
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if kb.dwExtraInfo != TINYQUILL_EXTRA_INFO {
            let msg = wparam.0 as u32;
            let is_down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
            let is_up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
            if is_down || is_up {
                let vk = kb.vkCode as u16;
                let now = Instant::now();
                let actions = if let Some(ctx) = HOOK_CTX.get() {
                    if let Ok(mut g) = ctx.try_lock() {
                        let acts = g.machine.on_key(vk, is_down, now);
                        let mut forwarded = false;
                        for act in acts {
                            if act == HotkeyAction::SuppressStartMenu {
                                send_start_menu_mask();
                            } else {
                                let _ = g.action_tx.send(act);
                                forwarded = true;
                            }
                        }
                        if forwarded {
                            if let Some(cb) = WAKE_CB.get() {
                                cb();
                            }
                        }
                        forwarded
                    } else {
                        false
                    }
                } else {
                    false
                };
                let _ = actions;
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Inject an unassigned keystroke (`0xE8`) so Windows Explorer suppresses the Start Menu popup on Win release.
fn send_start_menu_mask() {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(UNASSIGNED_MASK_VK),
                    wScan: 0,
                    dwFlags: Default::default(),
                    time: 0,
                    dwExtraInfo: TINYQUILL_EXTRA_INFO,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(UNASSIGNED_MASK_VK),
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: TINYQUILL_EXTRA_INFO,
                },
            },
        },
    ];
    unsafe {
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

#[allow(dead_code)]
pub fn unused_vk_sanity() {
    let _ = (VK_LCONTROL, VK_RCONTROL, VK_LWIN, VK_RWIN, VK_LSHIFT, VK_RSHIFT, VK_LMENU, VK_RMENU, VK_SPACE);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine() -> HotkeyStateMachine {
        HotkeyStateMachine::new(&HotkeyConfig::default())
    }

    #[test]
    fn hold_to_talk_starts_and_finishes() {
        let mut m = machine();
        let t0 = Instant::now();
        assert!(m.on_key(VK_LCONTROL.0, true, t0).is_empty());
        let acts = m.on_key(VK_LWIN.0, true, t0 + Duration::from_millis(20));
        assert_eq!(
            acts,
            vec![
                HotkeyAction::SuppressStartMenu,
                HotkeyAction::StartDictation { hands_free: false }
            ]
        );
        let acts = m.on_key(VK_LWIN.0, false, t0 + Duration::from_millis(500));
        assert_eq!(acts, vec![HotkeyAction::FinishDictation]);
        assert!(m.on_key(VK_LCONTROL.0, false, t0 + Duration::from_millis(520)).is_empty());
    }

    #[test]
    fn double_tap_locks_hands_free_and_escape_cancels() {
        let mut m = machine();
        let t0 = Instant::now();
        m.on_key(VK_LCONTROL.0, true, t0);
        m.on_key(VK_LWIN.0, true, t0 + Duration::from_millis(10));
        let rel = m.on_key(VK_LWIN.0, false, t0 + Duration::from_millis(120));
        assert_eq!(rel, vec![HotkeyAction::CancelDictation { silent: true }]);
        m.on_key(VK_LCONTROL.0, false, t0 + Duration::from_millis(140));

        // Second tap within double_tap_window_ms (550 ms)
        m.on_key(VK_LCONTROL.0, true, t0 + Duration::from_millis(520));
        let lock = m.on_key(VK_LWIN.0, true, t0 + Duration::from_millis(540));
        assert_eq!(
            lock,
            vec![
                HotkeyAction::SuppressStartMenu,
                HotkeyAction::StartDictation { hands_free: true }
            ]
        );
        // Releasing keys stays locked
        assert!(m.on_key(VK_LWIN.0, false, t0 + Duration::from_millis(610)).is_empty());
        assert!(m.on_key(VK_LCONTROL.0, false, t0 + Duration::from_millis(620)).is_empty());
        // Escape cancels
        let esc = m.on_key(VK_ESCAPE.0, true, t0 + Duration::from_millis(1200));
        assert_eq!(esc, vec![HotkeyAction::CancelDictation { silent: false }]);
    }

    #[test]
    fn double_tap_full_release_third_tap_finishes() {
        let mut m = machine();
        let t0 = Instant::now();
        // Tap 1
        m.on_key(VK_LCONTROL.0, true, t0);
        m.on_key(VK_LWIN.0, true, t0 + Duration::from_millis(10));
        assert_eq!(
            m.on_key(VK_LWIN.0, false, t0 + Duration::from_millis(110)),
            vec![HotkeyAction::CancelDictation { silent: true }]
        );
        m.on_key(VK_LCONTROL.0, false, t0 + Duration::from_millis(130));
        // Tap 2 -> lock hands-free
        m.on_key(VK_LCONTROL.0, true, t0 + Duration::from_millis(300));
        assert_eq!(
            m.on_key(VK_LWIN.0, true, t0 + Duration::from_millis(320)),
            vec![
                HotkeyAction::SuppressStartMenu,
                HotkeyAction::StartDictation { hands_free: true }
            ]
        );
        assert!(m.on_key(VK_LWIN.0, false, t0 + Duration::from_millis(390)).is_empty());
        assert!(m.on_key(VK_LCONTROL.0, false, t0 + Duration::from_millis(410)).is_empty());
        // Tap 3 -> finish
        m.on_key(VK_LCONTROL.0, true, t0 + Duration::from_millis(2000));
        assert_eq!(
            m.on_key(VK_LWIN.0, true, t0 + Duration::from_millis(2020)),
            vec![HotkeyAction::SuppressStartMenu, HotkeyAction::FinishDictation]
        );
        assert!(m.on_key(VK_LWIN.0, false, t0 + Duration::from_millis(2100)).is_empty());
        assert!(m.on_key(VK_LCONTROL.0, false, t0 + Duration::from_millis(2120)).is_empty());
    }

    #[test]
    fn double_tap_kept_ctrl_locks_hands_free() {
        let mut m = machine();
        let t0 = Instant::now();
        m.on_key(VK_LCONTROL.0, true, t0);
        m.on_key(VK_LWIN.0, true, t0 + Duration::from_millis(10));
        assert_eq!(
            m.on_key(VK_LWIN.0, false, t0 + Duration::from_millis(100)),
            vec![HotkeyAction::CancelDictation { silent: true }]
        );
        // Ctrl held down; tap Win a second time
        assert_eq!(
            m.on_key(VK_LWIN.0, true, t0 + Duration::from_millis(250)),
            vec![
                HotkeyAction::SuppressStartMenu,
                HotkeyAction::StartDictation { hands_free: true }
            ]
        );
        assert!(m.on_key(VK_LWIN.0, false, t0 + Duration::from_millis(320)).is_empty());
        assert!(m.on_key(VK_LCONTROL.0, false, t0 + Duration::from_millis(340)).is_empty());
    }

    #[test]
    fn virtual_desktop_shortcut_cancels_silently_and_passes_through() {
        let mut m = machine();
        let t0 = Instant::now();
        m.on_key(VK_LCONTROL.0, true, t0);
        m.on_key(VK_LWIN.0, true, t0 + Duration::from_millis(10));
        // Press Right Arrow (0x27) within 400 ms guard
        let acts = m.on_key(0x27, true, t0 + Duration::from_millis(100));
        assert_eq!(acts, vec![HotkeyAction::CancelDictation { silent: true }]);
        // Release does not trigger Finish
        assert!(m.on_key(VK_LWIN.0, false, t0 + Duration::from_millis(500)).is_empty());
    }

    #[test]
    fn update_config_preserves_hold_state_when_chord_unchanged() {
        let mut m = machine();
        let t0 = Instant::now();
        m.on_key(VK_LCONTROL.0, true, t0);
        let start = m.on_key(VK_LWIN.0, true, t0 + Duration::from_millis(10));
        assert_eq!(
            start,
            vec![
                HotkeyAction::SuppressStartMenu,
                HotkeyAction::StartDictation { hands_free: false }
            ]
        );
        // Same chord, different timing window -> must keep HoldActive state intact.
        let mut updated = HotkeyConfig::default();
        updated.short_tap_ms = 250;
        m.update_config(&updated);
        let fin = m.on_key(VK_LWIN.0, false, t0 + Duration::from_millis(500));
        assert_eq!(fin, vec![HotkeyAction::FinishDictation]);
    }

    #[test]
    fn ctrl_alt_m_toggles_meeting_once_without_disturbing_dictation() {
        let mut m = machine();
        let t0 = Instant::now();
        // Press Ctrl+Alt+M
        assert!(m.on_key(VK_LCONTROL.0, true, t0).is_empty());
        assert!(m.on_key(VK_LMENU.0, true, t0 + Duration::from_millis(10)).is_empty());
        assert_eq!(
            m.on_key(0x4D, true, t0 + Duration::from_millis(20)),
            vec![HotkeyAction::ToggleMeeting]
        );
        // Auto-repeat M while held must be ignored
        assert!(m.on_key(0x4D, true, t0 + Duration::from_millis(60)).is_empty());
        // Release M, press again -> fires once more
        assert!(m.on_key(0x4D, false, t0 + Duration::from_millis(80)).is_empty());
        assert_eq!(
            m.on_key(0x4D, true, t0 + Duration::from_millis(100)),
            vec![HotkeyAction::ToggleMeeting]
        );
        m.on_key(0x4D, false, t0 + Duration::from_millis(120));
        m.on_key(VK_LMENU.0, false, t0 + Duration::from_millis(130));
        m.on_key(VK_LCONTROL.0, false, t0 + Duration::from_millis(140));

        // Disabled meeting hotkey emits nothing
        m.set_meeting_hotkey_enabled(false);
        m.on_key(VK_LCONTROL.0, true, t0 + Duration::from_millis(200));
        m.on_key(VK_LMENU.0, true, t0 + Duration::from_millis(210));
        assert!(m.on_key(0x4D, true, t0 + Duration::from_millis(220)).is_empty());
        m.on_key(0x4D, false, t0 + Duration::from_millis(230));
        m.on_key(VK_LMENU.0, false, t0 + Duration::from_millis(240));
        m.on_key(VK_LCONTROL.0, false, t0 + Duration::from_millis(250));

        // Ctrl+Win dictation still works cleanly afterward
        m.set_meeting_hotkey_enabled(true);
        m.on_key(VK_LCONTROL.0, true, t0 + Duration::from_millis(300));
        assert_eq!(
            m.on_key(VK_LWIN.0, true, t0 + Duration::from_millis(310)),
            vec![
                HotkeyAction::SuppressStartMenu,
                HotkeyAction::StartDictation { hands_free: false }
            ]
        );
        assert_eq!(
            m.on_key(VK_LWIN.0, false, t0 + Duration::from_millis(800)),
            vec![HotkeyAction::FinishDictation]
        );
    }
}
