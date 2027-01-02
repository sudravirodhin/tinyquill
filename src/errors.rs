//! OS-agnostic error classification and plain-English user-facing messages.
//!
//! Full raw error strings stay in `tinyquill.log`; UI surfaces (overlay pill,
//! tray icon tooltip/menu, Teach Word, and CLI) receive concise, actionable copy.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MicErrorKind {
    DeviceBusy,
    NoDevice,
    PermissionDenied,
    AudioServiceStopped,
    DriverOrApo,
    UnsupportedFormat,
    StreamInterrupted,
    WorkerUnavailable,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicErrorInfo {
    pub kind: MicErrorKind,
    pub code: Option<String>,
    pub raw: String,
}

/// Extract the first `0x` + 8-hex-digit error code (e.g., HRESULT) from `raw`,
/// normalized to lowercase `0x` prefix and uppercase hex digits (e.g., `"0x80040110"`).
pub fn extract_hex_code(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    let mut i = 0;
    while i + 10 <= bytes.len() {
        if bytes[i] == b'0' && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
            let digits = &bytes[i + 2..i + 10];
            if digits.iter().all(|b| b.is_ascii_hexdigit()) {
                let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
                let next_ok =
                    i + 10 == bytes.len() || !bytes[i + 10].is_ascii_alphanumeric();
                if prev_ok && next_ok {
                    let hex: String = digits
                        .iter()
                        .map(|b| (*b as char).to_ascii_uppercase())
                        .collect();
                    return Some(format!("0x{hex}"));
                }
            }
        }
        i += 1;
    }
    None
}

pub fn classify_cpal_error(kind: cpal::ErrorKind, raw: impl Into<String>) -> MicErrorInfo {
    let raw = raw.into();
    let code = extract_hex_code(&raw);
    let lower = raw.to_ascii_lowercase();

    let classified = if matches!(kind, cpal::ErrorKind::DeviceBusy)
        || lower.contains("0x8889000a")
        || lower.contains("device in use")
        || lower.contains("exclusive")
    {
        MicErrorKind::DeviceBusy
    } else if matches!(kind, cpal::ErrorKind::PermissionDenied)
        || lower.contains("0x80070005")
        || lower.contains("access is denied")
        || lower.contains("permission denied")
    {
        MicErrorKind::PermissionDenied
    } else if matches!(kind, cpal::ErrorKind::HostUnavailable)
        || lower.contains("0x88890010")
        || lower.contains("service_not_running")
        || lower.contains("audio service")
    {
        MicErrorKind::AudioServiceStopped
    } else if matches!(kind, cpal::ErrorKind::DeviceNotAvailable)
        || lower.contains("no default microphone")
        || lower.contains("no microphone")
        || lower.contains("no longer available")
        || lower.contains("0x88890004")
        || lower.contains("unplugged")
    {
        MicErrorKind::NoDevice
    } else if matches!(
        kind,
        cpal::ErrorKind::UnsupportedConfig | cpal::ErrorKind::UnsupportedOperation
    ) || lower.contains("unsupported mic sample format")
        || lower.contains("0x88890008")
    {
        MicErrorKind::UnsupportedFormat
    } else if matches!(kind, cpal::ErrorKind::StreamInvalidated) {
        MicErrorKind::StreamInterrupted
    } else if lower.contains("0x80040110")
        || lower.contains("aggregation")
        || lower.contains("apo")
        || matches!(kind, cpal::ErrorKind::BackendError)
    {
        MicErrorKind::DriverOrApo
    } else {
        MicErrorKind::Unknown
    };

    MicErrorInfo {
        kind: classified,
        code,
        raw,
    }
}

pub fn classify_raw_mic_error(raw: impl Into<String>) -> MicErrorInfo {
    classify_cpal_error(cpal::ErrorKind::Other, raw)
}

impl MicErrorInfo {
    pub fn worker_unavailable(raw: impl Into<String>) -> Self {
        Self {
            kind: MicErrorKind::WorkerUnavailable,
            code: None,
            raw: raw.into(),
        }
    }

    pub fn pill_message(&self) -> String {
        match self.kind {
            MicErrorKind::DeviceBusy => {
                "Mic is locked in exclusive mode by another app".to_string()
            }
            MicErrorKind::NoDevice => "No microphone detected — check connection".to_string(),
            MicErrorKind::PermissionDenied => {
                "Mic access blocked — check Privacy settings".to_string()
            }
            MicErrorKind::AudioServiceStopped => {
                if cfg!(windows) {
                    "Windows Audio service stopped — retrying...".to_string()
                } else {
                    "Audio service stopped — retrying...".to_string()
                }
            }
            MicErrorKind::DriverOrApo => {
                "Mic driver or audio effect error — retrying...".to_string()
            }
            MicErrorKind::UnsupportedFormat => {
                "Mic format unsupported — check Sound settings".to_string()
            }
            MicErrorKind::StreamInterrupted => "Mic disconnected — reconnecting...".to_string(),
            MicErrorKind::WorkerUnavailable => {
                "Mic capture stopped — click Retry Microphone".to_string()
            }
            MicErrorKind::Unknown => "Microphone unavailable — open log for details".to_string(),
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn tray_summary(&self) -> String {
        match self.kind {
            MicErrorKind::DeviceBusy => "Locked by another app (exclusive mode)".to_string(),
            MicErrorKind::NoDevice => "No microphone detected (retrying...)".to_string(),
            MicErrorKind::PermissionDenied => "Blocked in Privacy settings".to_string(),
            MicErrorKind::AudioServiceStopped => {
                if cfg!(windows) {
                    "Windows Audio service stopped".to_string()
                } else {
                    "Audio service stopped".to_string()
                }
            }
            MicErrorKind::DriverOrApo => self
                .code
                .as_deref()
                .map(|c| format!("Audio driver/APO error ({c})"))
                .unwrap_or_else(|| "Audio driver/APO error (see log)".to_string()),
            MicErrorKind::UnsupportedFormat => "Unsupported audio format".to_string(),
            MicErrorKind::StreamInterrupted => "Disconnected (retrying...)".to_string(),
            MicErrorKind::WorkerUnavailable => "Capture worker stopped".to_string(),
            MicErrorKind::Unknown => self
                .code
                .as_deref()
                .map(|c| format!("Unavailable ({c})"))
                .unwrap_or_else(|| "Unavailable (see log)".to_string()),
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn is_permission_denied(&self) -> bool {
        self.kind == MicErrorKind::PermissionDenied
    }

    pub fn dedupe_key(&self) -> (MicErrorKind, Option<&str>, &str) {
        (self.kind, self.code.as_deref(), self.raw.as_str())
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn friendly_paste_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("openclipboard") || lower.contains("clipboard") {
        "Couldn't access clipboard — try again".to_string()
    } else if lower.contains("sendinput") || lower.contains("typing") || lower.contains("wtype") || lower.contains("xdotool") {
        "Couldn't paste text — copied to clipboard".to_string()
    } else {
        "Couldn't paste text — copied to clipboard".to_string()
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn friendly_transcription_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("session::new") {
        "Couldn't start speech engine — open log for details".to_string()
    } else {
        "Transcription failed — open log for details".to_string()
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn friendly_model_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("download")
        || lower.contains("ureq")
        || lower.contains("timed out")
        || lower.contains("dns")
        || lower.contains("connection")
        || lower.contains("network")
        || lower.contains("http")
    {
        "Couldn't download speech model — check internet".to_string()
    } else if lower.contains("decompress") || lower.contains("gzip") {
        "Speech model download was corrupted — retry launch".to_string()
    } else if lower.contains("create") || lower.contains("write") || lower.contains("permission") || lower.contains("access is denied") {
        "Couldn't save speech model — check folder access".to_string()
    } else {
        "Couldn't load speech model — open log for details".to_string()
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn friendly_meeting_start_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("microphone error") {
        let detail = raw
            .split_once("microphone error:")
            .map(|(_, rest)| rest.trim())
            .unwrap_or(raw);
        return classify_raw_mic_error(detail).pill_message();
    }
    if lower.contains("meetings directory") || lower.contains("failed to create") || lower.contains("failed to write header") {
        "Couldn't create meeting file — check folder access".to_string()
    } else if lower.contains("timed out") && lower.contains("loopback") {
        "Couldn't connect to app audio — try again".to_string()
    } else if lower.contains("loopback") || lower.contains("activateaudiointerface") || lower.contains("getdefaultaudioendpoint") {
        "Couldn't capture app audio — open log for details".to_string()
    } else {
        "Couldn't start meeting recording — open log".to_string()
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn friendly_meeting_save_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("panicked") {
        "Meeting save stopped unexpectedly — open log".to_string()
    } else if lower.contains("permission") || lower.contains("access is denied") {
        "Couldn't save meeting file — check folder access".to_string()
    } else {
        "Couldn't save meeting file — check folder access".to_string()
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn friendly_meeting_runtime_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("microphone error") {
        return "Mic lost — saving meeting transcript".to_string();
    }
    if lower.contains("loopback")
        || lower.contains("no longer available")
        || lower.contains("0x88890004")
        || lower.contains("invalidated")
        || lower.contains("getbuffer")
    {
        "App audio stopped — saving meeting transcript".to_string()
    } else {
        "Meeting capture interrupted — saving transcript".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_hex_code_normalizes_and_checks_boundaries() {
        assert_eq!(
            extract_hex_code("Class does not support aggregation (0x80040110)"),
            Some("0x80040110".to_string())
        );
        assert_eq!(
            extract_hex_code("err 0X8889000a!"),
            Some("0x8889000A".to_string())
        );
        assert_eq!(extract_hex_code("no code here"), None);
        assert_eq!(extract_hex_code("0x1234"), None);
        assert_eq!(extract_hex_code("foo0x80040110"), None);
        assert_eq!(extract_hex_code("0x80040110bar"), None);
    }

    #[test]
    fn classify_cpal_and_windows_hresults() {
        let busy = classify_cpal_error(cpal::ErrorKind::DeviceBusy, "busy");
        assert_eq!(busy.kind, MicErrorKind::DeviceBusy);
        assert!(busy.pill_message().contains("exclusive"));
        assert!(!busy.is_permission_denied());

        let busy_hr = classify_raw_mic_error("IAudioClient::Initialize failed (0x8889000a)");
        assert_eq!(busy_hr.kind, MicErrorKind::DeviceBusy);
        assert_eq!(busy_hr.code.as_deref(), Some("0x8889000A"));

        let perm = classify_raw_mic_error("Access is denied. (0x80070005)");
        assert_eq!(perm.kind, MicErrorKind::PermissionDenied);
        assert!(perm.is_permission_denied());
        assert!(perm.pill_message().contains("Privacy"));

        let svc = classify_raw_mic_error("AUDCLNT_E_SERVICE_NOT_RUNNING (0x88890010)");
        assert_eq!(svc.kind, MicErrorKind::AudioServiceStopped);

        let apo = classify_cpal_error(
            cpal::ErrorKind::BackendError,
            "Class does not support aggregation (0x80040110)",
        );
        assert_eq!(apo.kind, MicErrorKind::DriverOrApo);
        assert_eq!(apo.tray_summary(), "Audio driver/APO error (0x80040110)");

        let missing = classify_cpal_error(cpal::ErrorKind::DeviceNotAvailable, "gone");
        assert_eq!(missing.kind, MicErrorKind::NoDevice);

        let fmt = classify_cpal_error(cpal::ErrorKind::UnsupportedConfig, "bad cfg");
        assert_eq!(fmt.kind, MicErrorKind::UnsupportedFormat);

        let interrupted = classify_cpal_error(cpal::ErrorKind::StreamInvalidated, "switched");
        assert_eq!(interrupted.kind, MicErrorKind::StreamInterrupted);

        let worker = MicErrorInfo::worker_unavailable("dead");
        assert_eq!(worker.kind, MicErrorKind::WorkerUnavailable);

        let unk = classify_cpal_error(cpal::ErrorKind::Other, "something weird (0x1234ABCD)");
        assert_eq!(unk.kind, MicErrorKind::Unknown);
        assert_eq!(unk.tray_summary(), "Unavailable (0x1234ABCD)");
    }

    #[test]
    fn friendly_non_mic_errors_hide_raw_jargon() {
        assert_eq!(
            friendly_paste_error("OpenClipboard timed out"),
            "Couldn't access clipboard — try again"
        );
        assert_eq!(
            friendly_paste_error("SendInput failed"),
            "Couldn't paste text — copied to clipboard"
        );
        assert_eq!(
            friendly_transcription_error("tinyasr Session::new failed: oops"),
            "Couldn't start speech engine — open log for details"
        );
        assert_eq!(
            friendly_transcription_error("boom"),
            "Transcription failed — open log for details"
        );
        assert_eq!(
            friendly_model_error("download failed for https://... : dns error"),
            "Couldn't download speech model — check internet"
        );
        assert_eq!(
            friendly_model_error("failed to decompress en-ru-uk.tzf.gz"),
            "Speech model download was corrupted — retry launch"
        );
        assert_eq!(
            friendly_model_error("tinyasr Models::load_file failed"),
            "Couldn't load speech model — open log for details"
        );
        assert_eq!(
            friendly_meeting_start_error("microphone error: Access is denied. (0x80070005)"),
            "Mic access blocked — check Privacy settings"
        );
        assert_eq!(
            friendly_meeting_start_error("failed to create C:\\x: denied"),
            "Couldn't create meeting file — check folder access"
        );
        assert_eq!(
            friendly_meeting_start_error("timed out waiting for WASAPI process loopback activation"),
            "Couldn't connect to app audio — try again"
        );
        assert_eq!(
            friendly_meeting_save_error("failed to finalize foo.md: Access denied"),
            "Couldn't save meeting file — check folder access"
        );
        assert_eq!(
            friendly_meeting_runtime_error("WASAPI loopback device invalidated"),
            "App audio stopped — saving meeting transcript"
        );
    }
}
