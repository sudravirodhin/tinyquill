use crate::audio::CaptureChannel;
#[cfg(any(windows, target_os = "linux"))]
use crate::audio::AudioChunk;
#[cfg(windows)]
use crate::audio::{MonoResampler, TARGET_SAMPLE_RATE};
use std::collections::{HashMap, HashSet};
#[cfg(windows)]
use std::ffi::OsString;
#[cfg(windows)]
use std::mem::{self, ManuallyDrop};
#[cfg(windows)]
use std::os::windows::ffi::OsStringExt;
use std::path::Path;
#[cfg(any(windows, target_os = "linux"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(windows)]
use std::sync::mpsc::{self, Sender};
#[cfg(target_os = "linux")]
use std::sync::mpsc::Sender;
#[cfg(any(windows, target_os = "linux"))]
use std::sync::Arc;
#[cfg(windows)]
use std::sync::Mutex;
#[cfg(any(windows, target_os = "linux"))]
use std::thread::{self, JoinHandle};
#[cfg(windows)]
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows::core::{Interface, GUID, PROPVARIANT, PWSTR};
#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, HANDLE, S_OK, WAIT_OBJECT_0};
#[cfg(windows)]
use windows::Win32::Media::Audio::{
    eCommunications, eConsole, eRender, ActivateAudioInterfaceAsync, AudioSessionStateActive,
    AudioSessionStateExpired, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, IAudioSessionControl2, IAudioSessionManager2,
    IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVE_FORMAT_PCM,
};
#[cfg(windows)]
use windows::Win32::Media::KernelStreaming::{
    KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE,
};
#[cfg(windows)]
use windows::Win32::Media::Multimedia::{
    KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT,
};
#[cfg(windows)]
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IAgileObject,
    IAgileObject_Impl, BLOB, CLSCTX_ALL, COINIT_MULTITHREADED,
};
#[cfg(windows)]
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
#[cfg(windows)]
use windows::Win32::System::Threading::{
    CreateEventW, OpenProcess, QueryFullProcessImageNameW, SetEvent, WaitForSingleObject,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
#[cfg(windows)]
use windows::Win32::System::Variant::VT_BLOB;

#[cfg(windows)]
const SILENCE_BEHIND_THRESHOLD_SAMPLES: u64 = 960; // 60 ms at 16 kHz
#[cfg(windows)]
const MAX_SILENCE_PAD_SAMPLES: usize = 3200; // 200 ms cap per tick

/// A running application with an active or inactive WASAPI render audio session.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub struct AudioAppTarget {
    pub pid: u32,
    pub exe_name: String,
    pub label: String,
    pub active: bool,
}

/// Target for WASAPI loopback capture.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub enum LoopbackTarget {
    Process(AudioAppTarget),
    SystemAudio,
}

impl LoopbackTarget {
    pub fn display_label(&self) -> String {
        match self {
            LoopbackTarget::Process(app) => app.label.clone(),
            LoopbackTarget::SystemAudio => "System".to_string(),
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn config_key(&self) -> String {
        match self {
            LoopbackTarget::Process(app) => app.exe_name.clone(),
            LoopbackTarget::SystemAudio => "system".to_string(),
        }
    }

    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn capture_channel(&self) -> CaptureChannel {
        match self {
            LoopbackTarget::Process(app) => CaptureChannel::ProcessLoopback {
                pid: app.pid,
                label: app.label.clone(),
            },
            LoopbackTarget::SystemAudio => CaptureChannel::ProcessLoopback {
                pid: 0,
                label: "System".to_string(),
            },
        }
    }
}

#[cfg(windows)]
mod win_internal {
    use super::*;

/// Safe stack-backed `PROPVARIANT` layout for `VT_BLOB`.
///
/// `windows::core::PROPVARIANT` calls `PropVariantClear` on `Drop`, which invokes
/// `CoTaskMemFree` on `VT_BLOB.pBlobData`. Wrapping `PROPVARIANT` in `ManuallyDrop`
/// guarantees stack memory is never passed to `CoTaskMemFree`.
#[repr(C)]
#[derive(Copy, Clone)]
pub(super) struct RawBlobPropVariant {
    vt: u16,
    w_reserved1: u16,
    w_reserved2: u16,
    w_reserved3: u16,
    blob: BLOB,
}

#[repr(C)]
pub(super) union BlobPropVariant {
    raw: RawBlobPropVariant,
    propvar: ManuallyDrop<PROPVARIANT>,
}

impl BlobPropVariant {
    pub(super) fn from_blob_ptr(ptr: *mut u8, size: u32) -> Self {
        Self {
            raw: RawBlobPropVariant {
                vt: VT_BLOB.0,
                w_reserved1: 0,
                w_reserved2: 0,
                w_reserved3: 0,
                blob: BLOB {
                    cbSize: size,
                    pBlobData: ptr,
                },
            },
        }
    }

    pub(super) unsafe fn as_propvariant(&self) -> &PROPVARIANT {
        unsafe { &*self.propvar }
    }
}

pub(super) struct ComGuard;

impl ComGuard {
    pub(super) fn init_mta() -> Result<Self, String> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_err() {
            return Err(format!("CoInitializeEx(MTA) failed: {hr:?}"));
        }
        Ok(Self)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

pub(super) struct HandleGuard(pub(super) HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub(super) struct CoTaskMemGuard(pub(super) *mut std::ffi::c_void);

impl Drop for CoTaskMemGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CoTaskMemFree(Some(self.0));
            }
        }
    }
}

#[windows::core::implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
pub(super) struct ActivationCompletionHandler {
    pub(super) event: HANDLE,
    pub(super) result: Mutex<Option<Result<IAudioClient, String>>>,
}

impl IAgileObject_Impl for ActivationCompletionHandler_Impl {}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationCompletionHandler_Impl {
    fn ActivateCompleted(
        &self,
        activate_operation: Option<&IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let outcome = (|| -> Result<IAudioClient, String> {
            let op = activate_operation
                .ok_or_else(|| "ActivateCompleted received null operation".to_string())?;
            let mut activate_hr = windows::core::HRESULT(0);
            let mut activated: Option<windows::core::IUnknown> = None;
            unsafe {
                op.GetActivateResult(&mut activate_hr, &mut activated)
                    .map_err(|e| format!("GetActivateResult failed: {e}"))?;
            }
            if activate_hr.is_err() {
                return Err(format!(
                    "WASAPI process loopback activation failed: {activate_hr:?}"
                ));
            }
            let unk = activated.ok_or_else(|| "activated interface was null".to_string())?;
            unk.cast::<IAudioClient>()
                .map_err(|e| format!("failed to cast activated interface to IAudioClient: {e}"))
        })();

        if let Ok(mut guard) = self.result.lock() {
            *guard = Some(outcome);
        }
        unsafe {
            let _ = SetEvent(self.event);
        }
        Ok(())
    }
}
}

#[cfg(windows)]
use win_internal::{
    ActivationCompletionHandler, BlobPropVariant, CoTaskMemGuard, ComGuard, HandleGuard,
};
#[cfg(all(test, windows))]
use win_internal::RawBlobPropVariant;

/// Walk the process parent chain while the parent shares the same lowercase executable name.
/// This resolves Electron/Chromium multi-process apps to their root tree PID.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn resolve_root_pid(pid: u32, proc_map: &HashMap<u32, (u32, String)>) -> u32 {
    let Some((_, start_exe)) = proc_map.get(&pid) else {
        return pid;
    };
    let target_lower = start_exe.to_ascii_lowercase();
    let mut current = pid;
    let mut visited = HashSet::new();
    visited.insert(current);
    while let Some((parent_pid, _)) = proc_map.get(&current) {
        if *parent_pid == 0 || *parent_pid == current || !visited.insert(*parent_pid) {
            break;
        }
        match proc_map.get(parent_pid) {
            Some((_, parent_exe)) if parent_exe.to_ascii_lowercase() == target_lower => {
                current = *parent_pid;
            }
            _ => break,
        }
    }
    current
}

/// Map executable filenames to concise human-friendly labels.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn friendly_app_label(exe_name: &str) -> String {
    let base = Path::new(exe_name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(exe_name);
    let lower = base.to_ascii_lowercase();
    match lower.as_str() {
        "discord.exe" | "discordptb.exe" | "discordcanary.exe" => "Discord".to_string(),
        "ms-teams.exe" | "teams.exe" => "Teams".to_string(),
        "zoom.exe" => "Zoom".to_string(),
        "slack.exe" => "Slack".to_string(),
        "chrome.exe" => "Chrome".to_string(),
        "msedge.exe" => "Edge".to_string(),
        "firefox.exe" => "Firefox".to_string(),
        "brave.exe" => "Brave".to_string(),
        "opera.exe" => "Opera".to_string(),
        "spotify.exe" => "Spotify".to_string(),
        "obs64.exe" | "obs32.exe" => "OBS".to_string(),
        "webex.exe" | "ciscocollabhost.exe" => "Webex".to_string(),
        _ => {
            let stripped = base
                .strip_suffix(".exe")
                .or_else(|| base.strip_suffix(".EXE"))
                .unwrap_or(base);
            if stripped.is_empty() {
                "App".to_string()
            } else {
                stripped.to_string()
            }
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_known_call_app(exe_name: &str) -> bool {
    matches!(
        exe_name.to_ascii_lowercase().as_str(),
        "discord.exe"
            | "discordptb.exe"
            | "discordcanary.exe"
            | "ms-teams.exe"
            | "teams.exe"
            | "zoom.exe"
    )
}

/// Choose the default loopback target for hotkey-initiated meetings (`Ctrl+Alt+M`).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn select_default_target(
    apps: &[AudioAppTarget],
    saved_default: Option<&str>,
) -> LoopbackTarget {
    if let Some(saved) = saved_default {
        let trimmed = saved.trim();
        if trimmed.eq_ignore_ascii_case("system") {
            return LoopbackTarget::SystemAudio;
        }
        if !trimmed.is_empty()
            && let Some(app) = apps
                .iter()
                .find(|a| a.active && a.exe_name.eq_ignore_ascii_case(trimmed))
        {
            return LoopbackTarget::Process(app.clone());
        }
    }
    if let Some(app) = apps
        .iter()
        .find(|a| a.active && is_known_call_app(&a.exe_name))
    {
        return LoopbackTarget::Process(app.clone());
    }
    LoopbackTarget::SystemAudio
}

#[cfg(windows)]
fn snapshot_processes() -> HashMap<u32, (u32, String)> {
    let mut map = HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return map;
        };
        let _guard = HandleGuard(snap);
        let mut entry = PROCESSENTRY32W {
            dwSize: mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let nul = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = OsString::from_wide(&entry.szExeFile[..nul])
                    .to_string_lossy()
                    .into_owned();
                map.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
    }
    map
}

#[cfg(windows)]
fn query_process_exe_fallback(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let _guard = HandleGuard(handle);
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
            .ok()?;
        let full = OsString::from_wide(&buf[..len as usize])
            .to_string_lossy()
            .into_owned();
        Path::new(&full)
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string())
    }
}

/// Enumerate running applications with WASAPI render sessions on both `eConsole` and
/// `eCommunications` default endpoints, resolved to their root process-tree PIDs.
#[cfg(windows)]
pub fn list_audio_apps() -> Result<Vec<AudioAppTarget>, String> {
    // Run on a clean MTA COM scope; if already initialized in STA on caller thread, spawn a short
    // helper thread so COM apartment mode never conflicts with the UI thread.
    thread::Builder::new()
        .name("tinyquill-enum-audio".into())
        .spawn(list_audio_apps_mta)
        .map_err(|e| format!("failed to spawn audio enumerator thread: {e}"))?
        .join()
        .map_err(|_| "audio enumerator thread panicked".to_string())?
}

#[cfg(windows)]
fn list_audio_apps_mta() -> Result<Vec<AudioAppTarget>, String> {
    let _com = ComGuard::init_mta()?;
    let proc_map = snapshot_processes();
    let self_pid = std::process::id();

    let enumerator: IMMDeviceEnumerator = unsafe {
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(|e| format!("CoCreateInstance(MMDeviceEnumerator) failed: {e}"))?
    };

    let mut seen_endpoints: HashSet<String> = HashSet::new();
    let mut dedup: HashMap<(String, u32), AudioAppTarget> = HashMap::new();

    for role in [eConsole, eCommunications] {
        let device = match unsafe { enumerator.GetDefaultAudioEndpoint(eRender, role) } {
            Ok(d) => d,
            Err(_) => continue,
        };
        if let Ok(id_pwstr) = unsafe { device.GetId() } {
            let _free = CoTaskMemGuard(id_pwstr.0 as *mut _);
            if let Ok(id_str) = unsafe { id_pwstr.to_string() } {
                if !seen_endpoints.insert(id_str) {
                    continue;
                }
            }
        }
        let mgr: IAudioSessionManager2 = match unsafe { device.Activate(CLSCTX_ALL, None) } {
            Ok(m) => m,
            Err(_) => continue,
        };
        let session_enum = match unsafe { mgr.GetSessionEnumerator() } {
            Ok(e) => e,
            Err(_) => continue,
        };
        let count = unsafe { session_enum.GetCount().unwrap_or(0) };
        for i in 0..count {
            let Ok(ctrl) = (unsafe { session_enum.GetSession(i) }) else {
                continue;
            };
            let state = unsafe { ctrl.GetState().unwrap_or(AudioSessionStateExpired) };
            if state == AudioSessionStateExpired {
                continue;
            }
            let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            if unsafe { ctrl2.IsSystemSoundsSession() } == S_OK {
                continue;
            }
            let pid = unsafe { ctrl2.GetProcessId().unwrap_or(0) };
            if pid == 0 || pid == self_pid {
                continue;
            }

            let raw_exe = proc_map
                .get(&pid)
                .map(|(_, name)| name.clone())
                .or_else(|| query_process_exe_fallback(pid));
            let Some(exe_name) = raw_exe else {
                continue;
            };
            let root_pid = resolve_root_pid(pid, &proc_map);
            let active = state == AudioSessionStateActive;
            let key = (exe_name.to_ascii_lowercase(), root_pid);
            dedup
                .entry(key)
                .and_modify(|existing| {
                    existing.active |= active;
                })
                .or_insert_with(|| AudioAppTarget {
                    pid: root_pid,
                    label: friendly_app_label(&exe_name),
                    exe_name,
                    active,
                });
        }
    }

    let mut apps: Vec<AudioAppTarget> = dedup.into_values().collect();
    apps.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    Ok(apps)
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy)]
enum SampleEncoding {
    F32,
    I16,
    I32,
}

#[derive(Debug, Clone, Copy)]
#[cfg(windows)]
struct CaptureFormat {
    sample_rate: u32,
    channels: u16,
    encoding: SampleEncoding,
}

#[cfg(windows)]
fn parse_wave_format(wfx: &WAVEFORMATEX) -> Result<CaptureFormat, String> {
    let tag = wfx.wFormatTag as u32;
    let bits = wfx.wBitsPerSample;
    let sample_rate = wfx.nSamplesPerSec;
    let channels = wfx.nChannels;
    let encoding = if tag == WAVE_FORMAT_IEEE_FLOAT {
        if bits == 32 {
            SampleEncoding::F32
        } else {
            return Err(format!("unsupported float bit depth: {bits}"));
        }
    } else if tag == WAVE_FORMAT_PCM {
        match bits {
            16 => SampleEncoding::I16,
            32 => SampleEncoding::I32,
            other => return Err(format!("unsupported PCM bit depth: {other}")),
        }
    } else if tag == WAVE_FORMAT_EXTENSIBLE {
        let ext = unsafe { &*(wfx as *const WAVEFORMATEX as *const WAVEFORMATEXTENSIBLE) };
        let sub: GUID = ext.SubFormat;
        if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT && bits == 32 {
            SampleEncoding::F32
        } else if sub == KSDATAFORMAT_SUBTYPE_PCM && bits == 16 {
            SampleEncoding::I16
        } else if sub == KSDATAFORMAT_SUBTYPE_PCM && bits == 32 {
            SampleEncoding::I32
        } else {
            return Err(format!("unsupported WAVE_FORMAT_EXTENSIBLE bits={bits}"));
        }
    } else {
        return Err(format!("unsupported WAVEFORMATEX tag: {tag}"));
    };

    Ok(CaptureFormat {
        sample_rate,
        channels,
        encoding,
    })
}

#[cfg(windows)]
fn activate_process_loopback_client(target_pid: u32) -> Result<IAudioClient, String> {
    let event = unsafe {
        CreateEventW(None, false, false, None)
            .map_err(|e| format!("CreateEventW failed: {e}"))?
    };
    let _event_guard = HandleGuard(event);

    let handler_impl = ActivationCompletionHandler {
        event,
        result: Mutex::new(None),
    };
    let handler: IActivateAudioInterfaceCompletionHandler = handler_impl.into();

    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: target_pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    let propvar = BlobPropVariant::from_blob_ptr(
        &mut params as *mut AUDIOCLIENT_ACTIVATION_PARAMS as *mut u8,
        mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
    );

    let _op = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(propvar.as_propvariant()),
            &handler,
        )
        .map_err(|e| format!("ActivateAudioInterfaceAsync failed: {e}"))?
    };

    let wait = unsafe { WaitForSingleObject(event, 5000) };
    if wait != WAIT_OBJECT_0 {
        return Err("timed out waiting for WASAPI process loopback activation".to_string());
    }

    // Retrieve result via the underlying implementation struct.
    let impl_ref: &ActivationCompletionHandler =
        unsafe { windows::core::AsImpl::as_impl(&handler) };
    let outcome = impl_ref
        .result
        .lock()
        .map_err(|_| "activation result lock poisoned".to_string())?
        .take()
        .ok_or_else(|| "activation completed without result".to_string())?;
    outcome
}

#[cfg(windows)]
fn init_process_loopback(target_pid: u32) -> Result<(IAudioClient, CaptureFormat), String> {
    let client = activate_process_loopback_client(target_pid)?;
    // Never call GetMixFormat() on VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK (returns E_NOTIMPL).
    let float_fmt = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
        nChannels: 2,
        nSamplesPerSec: 48_000,
        nAvgBytesPerSec: 48_000 * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
    let init_float = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            0,
            0,
            &float_fmt,
            None,
        )
    };
    if init_float.is_ok() {
        return Ok((
            client,
            CaptureFormat {
                sample_rate: 48_000,
                channels: 2,
                encoding: SampleEncoding::F32,
            },
        ));
    }

    // Fallback to 16-bit PCM 48 kHz stereo if float is rejected.
    let pcm_fmt = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 2,
        nSamplesPerSec: 48_000,
        nAvgBytesPerSec: 48_000 * 4,
        nBlockAlign: 4,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    unsafe {
        client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, &pcm_fmt, None)
            .map_err(|e| format!("IAudioClient::Initialize(process loopback) failed: {e}"))?;
    }
    Ok((
        client,
        CaptureFormat {
            sample_rate: 48_000,
            channels: 2,
            encoding: SampleEncoding::I16,
        },
    ))
}

#[cfg(windows)]
fn init_system_loopback() -> Result<(IAudioClient, CaptureFormat), String> {
    let enumerator: IMMDeviceEnumerator = unsafe {
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(|e| format!("CoCreateInstance(MMDeviceEnumerator) failed: {e}"))?
    };
    let device = unsafe {
        enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|e| format!("GetDefaultAudioEndpoint(eRender, eConsole) failed: {e}"))?
    };
    let client: IAudioClient = unsafe {
        device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("IMMDevice::Activate(IAudioClient) failed: {e}"))?
    };
    let mix_ptr = unsafe {
        client
            .GetMixFormat()
            .map_err(|e| format!("IAudioClient::GetMixFormat failed: {e}"))?
    };
    let _mix_guard = CoTaskMemGuard(mix_ptr as *mut _);
    let fmt = parse_wave_format(unsafe { &*mix_ptr })?;
    let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
    unsafe {
        client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, mix_ptr, None)
            .map_err(|e| format!("IAudioClient::Initialize(system loopback) failed: {e}"))?;
    }
    Ok((client, fmt))
}

/// Active WASAPI loopback capture running on a dedicated MTA COM thread.
#[cfg(windows)]
pub struct LoopbackCapture {
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

#[cfg(windows)]
impl LoopbackCapture {
    pub fn start(
        target: LoopbackTarget,
        tx: Sender<AudioChunk>,
        on_error: impl FnOnce(String) + Send + 'static,
    ) -> Result<Self, String> {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop_flag);
        let (init_tx, init_rx) = mpsc::channel::<Result<(), String>>();

        let handle = thread::Builder::new()
            .name("tinyquill-loopback".into())
            .spawn(move || {
                loopback_thread_main(target, tx, stop_bg, init_tx, Box::new(on_error));
            })
            .map_err(|e| format!("failed to spawn loopback capture thread: {e}"))?;

        match init_rx.recv_timeout(Duration::from_secs(6)) {
            Ok(Ok(())) => Ok(Self {
                stop_flag,
                handle: Some(handle),
            }),
            Ok(Err(err)) => {
                let _ = handle.join();
                Err(err)
            }
            Err(_) => {
                stop_flag.store(true, Ordering::Relaxed);
                let _ = handle.join();
                Err("timed out initializing WASAPI loopback capture".to_string())
            }
        }
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(windows)]
impl Drop for LoopbackCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
fn loopback_thread_main(
    target: LoopbackTarget,
    tx: Sender<AudioChunk>,
    stop_flag: Arc<AtomicBool>,
    init_tx: Sender<Result<(), String>>,
    on_error: Box<dyn FnOnce(String) + Send>,
) {
    let _com = match ComGuard::init_mta() {
        Ok(g) => g,
        Err(e) => {
            let _ = init_tx.send(Err(e));
            return;
        }
    };

    let (client, fmt) = match &target {
        LoopbackTarget::Process(app) => match init_process_loopback(app.pid) {
            Ok(pair) => pair,
            Err(e) => {
                let _ = init_tx.send(Err(e));
                return;
            }
        },
        LoopbackTarget::SystemAudio => match init_system_loopback() {
            Ok(pair) => pair,
            Err(e) => {
                let _ = init_tx.send(Err(e));
                return;
            }
        },
    };

    let event = match unsafe { CreateEventW(None, false, false, None) } {
        Ok(e) => e,
        Err(e) => {
            let _ = init_tx.send(Err(format!("CreateEventW failed: {e}")));
            return;
        }
    };
    let _event_guard = HandleGuard(event);

    if let Err(e) = unsafe { client.SetEventHandle(event) } {
        let _ = init_tx.send(Err(format!("IAudioClient::SetEventHandle failed: {e}")));
        return;
    }

    let capture: IAudioCaptureClient = match unsafe { client.GetService() } {
        Ok(c) => c,
        Err(e) => {
            let _ = init_tx.send(Err(format!(
                "IAudioClient::GetService(IAudioCaptureClient) failed: {e}"
            )));
            return;
        }
    };

    if let Err(e) = unsafe { client.Start() } {
        let _ = init_tx.send(Err(format!("IAudioClient::Start failed: {e}")));
        return;
    }

    tracing::info!(
        "WASAPI loopback started: target={} rate={} ch={} enc={:?}",
        target.display_label(),
        fmt.sample_rate,
        fmt.channels,
        fmt.encoding
    );
    let _ = init_tx.send(Ok(()));

    let channel = target.capture_channel();
    let mut resampler = MonoResampler::new(fmt.sample_rate, TARGET_SAMPLE_RATE, fmt.channels);
    let start_instant = Instant::now();
    let mut emitted_16k_samples: u64 = 0;
    let mut scratch_f32: Vec<f32> = Vec::new();
    let mut on_error = Some(on_error);

    while !stop_flag.load(Ordering::Relaxed) {
        unsafe {
            let _ = WaitForSingleObject(event, 20);
        }

        loop {
            let next_len = match unsafe { capture.GetNextPacketSize() } {
                Ok(n) => n,
                Err(e) => {
                    tracing::warn!("WASAPI loopback GetNextPacketSize error: {e}");
                    if let Some(cb) = on_error.take() {
                        cb(format!("loopback stream error: {e}"));
                    }
                    stop_flag.store(true, Ordering::Relaxed);
                    break;
                }
            };
            if next_len == 0 {
                break;
            }

            let mut data_ptr: *mut u8 = std::ptr::null_mut();
            let mut num_frames: u32 = 0;
            let mut flags: u32 = 0;
            if let Err(e) =
                unsafe { capture.GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None) }
            {
                tracing::warn!("WASAPI loopback GetBuffer error: {e}");
                if let Some(cb) = on_error.take() {
                    cb(format!("loopback buffer error: {e}"));
                }
                stop_flag.store(true, Ordering::Relaxed);
                break;
            }

            let samples_16k = if num_frames > 0 {
                let sample_count = (num_frames as usize) * (fmt.channels as usize);
                if (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data_ptr.is_null() {
                    scratch_f32.clear();
                    scratch_f32.resize(sample_count, 0.0);
                    resampler.push_f32(&scratch_f32)
                } else {
                    match fmt.encoding {
                        SampleEncoding::F32 => {
                            let slice = unsafe {
                                std::slice::from_raw_parts(data_ptr as *const f32, sample_count)
                            };
                            resampler.push_f32(slice)
                        }
                        SampleEncoding::I16 => {
                            let slice = unsafe {
                                std::slice::from_raw_parts(data_ptr as *const i16, sample_count)
                            };
                            resampler.push_i16(slice)
                        }
                        SampleEncoding::I32 => {
                            let slice = unsafe {
                                std::slice::from_raw_parts(data_ptr as *const i32, sample_count)
                            };
                            scratch_f32.clear();
                            scratch_f32.extend(slice.iter().map(|&s| (s as f32) / 2147483648.0));
                            resampler.push_f32(&scratch_f32)
                        }
                    }
                }
            } else {
                Vec::new()
            };

            let _ = unsafe { capture.ReleaseBuffer(num_frames) };

            if !samples_16k.is_empty() {
                emitted_16k_samples += samples_16k.len() as u64;
                if tx
                    .send(AudioChunk {
                        source: channel.clone(),
                        timestamp_ms: start_instant.elapsed().as_millis() as u64,
                        samples_16k,
                    })
                    .is_err()
                {
                    stop_flag.store(true, Ordering::Relaxed);
                    break;
                }
            }
        }

        if stop_flag.load(Ordering::Relaxed) {
            break;
        }

        // Wall-clock silence fill: WASAPI loopback emits zero packets while the target app is
        // silent. Pad silence when > 60 ms behind wall clock so Silero VAD triggers end-of-turn
        // promptly and word timestamps stay aligned 1:1 with wall-clock time.
        let target_samples =
            (start_instant.elapsed().as_secs_f64() * TARGET_SAMPLE_RATE as f64) as u64;
        if target_samples > emitted_16k_samples + SILENCE_BEHIND_THRESHOLD_SAMPLES {
            let gap = (target_samples - emitted_16k_samples) as usize;
            let pad = gap.min(MAX_SILENCE_PAD_SAMPLES);
            emitted_16k_samples += pad as u64;
            if tx
                .send(AudioChunk {
                    source: channel.clone(),
                    timestamp_ms: start_instant.elapsed().as_millis() as u64,
                    samples_16k: vec![0.0; pad],
                })
                .is_err()
            {
                break;
            }
        }
    }

    let _ = unsafe { client.Stop() };
    tracing::info!("WASAPI loopback stopped: target={}", target.display_label());
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_pipewire_dump_json(raw: &str) -> Vec<AudioAppTarget> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let mut dedup: HashMap<(String, u32), AudioAppTarget> = HashMap::new();
    for item in items {
        if item.get("type").and_then(|v| v.as_str()) != Some("PipeWire:Interface:Node") {
            continue;
        }
        let Some(info) = item.get("info") else {
            continue;
        };
        let Some(props) = info.get("props") else {
            continue;
        };
        if props.get("media.class").and_then(|v| v.as_str()) != Some("Stream/Output/Audio") {
            continue;
        }
        let pid = props
            .get("application.process.id")
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse::<u64>().ok()))
            .unwrap_or(0) as u32;
        let exe_name = props
            .get("application.process.binary")
            .or_else(|| props.get("node.name"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("app")
            .to_string();
        let label = props
            .get("application.name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| friendly_app_label(&exe_name));
        let active = info.get("state").and_then(|v| v.as_str()) == Some("running");
        let key = (exe_name.to_ascii_lowercase(), pid);
        dedup
            .entry(key)
            .and_modify(|e| e.active |= active)
            .or_insert(AudioAppTarget {
                pid,
                exe_name,
                label,
                active,
            });
    }
    let mut apps: Vec<AudioAppTarget> = dedup.into_values().collect();
    apps.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    apps
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_pactl_sink_inputs(raw: &str) -> Vec<AudioAppTarget> {
    let mut dedup: HashMap<(String, u32), AudioAppTarget> = HashMap::new();
    let mut in_block = false;
    let mut active = false;
    let mut pid = 0u32;
    let mut app_name: Option<String> = None;
    let mut binary: Option<String> = None;

    let flush = |dedup: &mut HashMap<(String, u32), AudioAppTarget>,
                 in_block: bool,
                 active: bool,
                 pid: u32,
                 app_name: &mut Option<String>,
                 binary: &mut Option<String>| {
        if !in_block {
            return;
        }
        let exe_name = binary
            .take()
            .or_else(|| app_name.clone())
            .unwrap_or_else(|| "app".to_string());
        let label = app_name
            .take()
            .unwrap_or_else(|| friendly_app_label(&exe_name));
        let key = (exe_name.to_ascii_lowercase(), pid);
        dedup
            .entry(key)
            .and_modify(|e| e.active |= active)
            .or_insert(AudioAppTarget {
                pid,
                exe_name,
                label,
                active,
            });
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Sink Input #") {
            flush(&mut dedup, in_block, active, pid, &mut app_name, &mut binary);
            in_block = true;
            active = false;
            pid = 0;
            app_name = None;
            binary = None;
            continue;
        }
        if !in_block {
            continue;
        }
        if let Some(val) = trimmed.strip_prefix("Corked:") {
            active = val.trim().eq_ignore_ascii_case("no");
        } else if let Some(val) = trimmed.strip_prefix("application.process.id =") {
            pid = val.trim().trim_matches('"').parse::<u32>().unwrap_or(0);
        } else if let Some(val) = trimmed.strip_prefix("application.name =") {
            let s = val.trim().trim_matches('"');
            if !s.is_empty() {
                app_name = Some(s.to_string());
            }
        } else if let Some(val) = trimmed.strip_prefix("application.process.binary =") {
            let s = val.trim().trim_matches('"');
            if !s.is_empty() {
                binary = Some(s.to_string());
            }
        }
    }
    flush(&mut dedup, in_block, active, pid, &mut app_name, &mut binary);

    let mut apps: Vec<AudioAppTarget> = dedup.into_values().collect();
    apps.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    apps
}

#[cfg(target_os = "linux")]
pub fn list_audio_apps() -> Result<Vec<AudioAppTarget>, String> {
    if let Ok(out) = std::process::Command::new("pw-dump").output()
        && out.status.success()
    {
        let raw = String::from_utf8_lossy(&out.stdout);
        return Ok(parse_pipewire_dump_json(&raw));
    }
    if let Ok(out) = std::process::Command::new("pactl")
        .args(["list", "sink-inputs"])
        .output()
        && out.status.success()
    {
        let raw = String::from_utf8_lossy(&out.stdout);
        return Ok(parse_pactl_sink_inputs(&raw));
    }
    tracing::info!("neither pw-dump nor pactl found; returning empty audio app list");
    Ok(Vec::new())
}

#[cfg(target_os = "linux")]
pub struct LoopbackCapture {
    stop_flag: Arc<AtomicBool>,
    child: Arc<std::sync::Mutex<Option<std::process::Child>>>,
    handle: Option<JoinHandle<()>>,
}

#[cfg(target_os = "linux")]
impl LoopbackCapture {
    pub fn start(
        target: LoopbackTarget,
        tx: Sender<AudioChunk>,
        on_error: impl FnOnce(String) + Send + 'static,
    ) -> Result<Self, String> {
        use std::io::Read;
        use std::process::{Command, Stdio};

        let mut cmd = match &target {
            LoopbackTarget::SystemAudio => {
                if command_exists("parec") {
                    let mut c = Command::new("parec");
                    c.args([
                        "--rate=16000",
                        "--channels=1",
                        "--format=s16le",
                        "--device=@DEFAULT_MONITOR@",
                    ]);
                    c
                } else if command_exists("pw-record") {
                    let mut c = Command::new("pw-record");
                    c.args([
                        "--rate",
                        "16000",
                        "--channels",
                        "1",
                        "--format",
                        "s16",
                        "-",
                    ]);
                    c
                } else {
                    return Err("neither parec nor pw-record found (install pulseaudio-utils or pipewire-utils, or use --record-meeting --mic-only)".to_string());
                }
            }
            LoopbackTarget::Process(app) => {
                if command_exists("pw-record") {
                    let mut c = Command::new("pw-record");
                    c.args([
                        "--rate",
                        "16000",
                        "--channels",
                        "1",
                        "--format",
                        "s16",
                        "--target",
                        &app.pid.to_string(),
                        "-",
                    ]);
                    c
                } else if command_exists("parec") {
                    let mut c = Command::new("parec");
                    c.args([
                        "--rate=16000",
                        "--channels=1",
                        "--format=s16le",
                        "--device=@DEFAULT_MONITOR@",
                    ]);
                    c
                } else {
                    return Err("neither pw-record nor parec found (install pipewire-utils or pulseaudio-utils, or use --record-meeting --mic-only)".to_string());
                }
            }
        };

        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to start Linux loopback capture: {e}"))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "loopback capture stdout unavailable".to_string())?;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop_flag);
        let child_arc = Arc::new(std::sync::Mutex::new(Some(child)));
        let child_bg = Arc::clone(&child_arc);
        let channel = target.capture_channel();

        let handle = thread::Builder::new()
            .name("tinyquill-linux-loopback".into())
            .spawn(move || {
                let start = std::time::Instant::now();
                let mut buf = [0u8; 6400]; // 200 ms at 16 kHz s16le mono
                let mut on_error = Some(on_error);
                while !stop_bg.load(Ordering::Relaxed) {
                    match stdout.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let even = n & !1;
                            if even == 0 {
                                continue;
                            }
                            let samples_16k: Vec<f32> = buf[..even]
                                .chunks_exact(2)
                                .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
                                .collect();
                            if tx
                                .send(AudioChunk {
                                    source: channel.clone(),
                                    timestamp_ms: start.elapsed().as_millis() as u64,
                                    samples_16k,
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(e) => {
                            if !stop_bg.load(Ordering::Relaxed)
                                && let Some(cb) = on_error.take()
                            {
                                cb(format!("Linux loopback read error: {e}"));
                            }
                            break;
                        }
                    }
                }
                if let Ok(mut g) = child_bg.lock()
                    && let Some(mut c) = g.take()
                {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            })
            .map_err(|e| format!("failed to spawn Linux loopback thread: {e}"))?;

        Ok(Self {
            stop_flag,
            child: child_arc,
            handle: Some(handle),
        })
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Ok(mut g) = self.child.lock()
            && let Some(mut c) = g.take()
        {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for LoopbackCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(target_os = "linux")]
fn command_exists(bin: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| dir.join(bin).is_file())
}

#[cfg(target_os = "macos")]
pub fn list_audio_apps() -> Result<Vec<AudioAppTarget>, String> {
    Ok(Vec::new())
}

#[cfg(target_os = "macos")]
pub struct LoopbackCapture;

#[cfg(target_os = "macos")]
impl LoopbackCapture {
    pub fn start(
        _target: LoopbackTarget,
        _tx: std::sync::mpsc::Sender<crate::audio::AudioChunk>,
        _on_error: impl FnOnce(String) + Send + 'static,
    ) -> Result<Self, String> {
        Err("macOS per-app/system loopback capture is not yet implemented (planned via CoreAudio Process Taps); use --record-meeting --mic-only to transcribe from your microphone".to_string())
    }

    pub fn stop(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn raw_blob_propvariant_matches_propvariant_layout() {
        assert_eq!(
            mem::size_of::<RawBlobPropVariant>(),
            mem::size_of::<PROPVARIANT>()
        );
        assert_eq!(
            mem::align_of::<RawBlobPropVariant>(),
            mem::align_of::<PROPVARIANT>()
        );
        assert_eq!(
            mem::size_of::<BlobPropVariant>(),
            mem::size_of::<PROPVARIANT>()
        );
    }

    #[test]
    fn parse_pipewire_dump_extracts_audio_output_streams() {
        let sample = r#"[
            {"type":"PipeWire:Interface:Node","info":{"state":"running","props":{"media.class":"Stream/Output/Audio","application.process.id":"1234","application.process.binary":"discord","application.name":"Discord"}}},
            {"type":"PipeWire:Interface:Node","info":{"state":"idle","props":{"media.class":"Stream/Output/Audio","application.process.id":5678,"node.name":"firefox"}}},
            {"type":"PipeWire:Interface:Node","info":{"state":"running","props":{"media.class":"Audio/Sink","node.name":"speaker"}}}
        ]"#;
        let apps = parse_pipewire_dump_json(sample);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].label, "Discord");
        assert_eq!(apps[0].pid, 1234);
        assert!(apps[0].active);
        assert_eq!(apps[1].label, "firefox");
        assert!(!apps[1].active);
    }

    #[test]
    fn parse_pactl_sink_inputs_extracts_active_and_corked() {
        let sample = r#"
Sink Input #42
	Corked: no
	Properties:
		application.name = "Zoom"
		application.process.id = "9001"
		application.process.binary = "zoom"

Sink Input #43
	Corked: yes
	Properties:
		application.name = "MusicPlayer"
		application.process.id = "9002"
		application.process.binary = "musicplayer"
"#;
        let apps = parse_pactl_sink_inputs(sample);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].label, "Zoom");
        assert!(apps[0].active);
        assert_eq!(apps[1].label, "MusicPlayer");
        assert!(!apps[1].active);
    }

    #[test]
    fn resolve_root_pid_walks_same_exe_tree_and_guards_cycles() {
        let mut procs = HashMap::new();
        procs.insert(10, (1, "explorer.exe".to_string()));
        procs.insert(100, (10, "Discord.exe".to_string()));
        procs.insert(200, (100, "discord.exe".to_string()));
        procs.insert(300, (200, "Discord.exe".to_string()));
        assert_eq!(resolve_root_pid(300, &procs), 100);
        assert_eq!(resolve_root_pid(100, &procs), 100);
        assert_eq!(resolve_root_pid(999, &procs), 999);

        // Cycle guard: 500 -> 501 -> 500
        procs.insert(500, (501, "App.exe".to_string()));
        procs.insert(501, (500, "App.exe".to_string()));
        let resolved = resolve_root_pid(500, &procs);
        assert!(resolved == 500 || resolved == 501);
    }

    #[test]
    fn friendly_app_label_maps_known_and_unknown_apps() {
        assert_eq!(friendly_app_label("Discord.exe"), "Discord");
        assert_eq!(friendly_app_label("ms-teams.exe"), "Teams");
        assert_eq!(friendly_app_label("Teams.exe"), "Teams");
        assert_eq!(friendly_app_label("Zoom.exe"), "Zoom");
        assert_eq!(friendly_app_label("CustomAudioApp.exe"), "CustomAudioApp");
        assert_eq!(friendly_app_label("NoExt"), "NoExt");
    }

    #[test]
    fn select_default_target_prefers_saved_then_call_apps_then_system() {
        let apps = vec![
            AudioAppTarget {
                pid: 101,
                exe_name: "Spotify.exe".into(),
                label: "Spotify".into(),
                active: true,
            },
            AudioAppTarget {
                pid: 102,
                exe_name: "Discord.exe".into(),
                label: "Discord".into(),
                active: true,
            },
            AudioAppTarget {
                pid: 103,
                exe_name: "Zoom.exe".into(),
                label: "Zoom".into(),
                active: false,
            },
        ];

        // Saved active app wins.
        assert_eq!(
            select_default_target(&apps, Some("Spotify.exe")),
            LoopbackTarget::Process(apps[0].clone())
        );
        // Saved "system" wins.
        assert_eq!(
            select_default_target(&apps, Some("system")),
            LoopbackTarget::SystemAudio
        );
        // Saved inactive app falls through to active known call app (Discord).
        assert_eq!(
            select_default_target(&apps, Some("Zoom.exe")),
            LoopbackTarget::Process(apps[1].clone())
        );
        // No saved default picks active known call app.
        assert_eq!(
            select_default_target(&apps, None),
            LoopbackTarget::Process(apps[1].clone())
        );
        // No active call apps falls back to SystemAudio.
        let non_call = vec![apps[0].clone()];
        assert_eq!(
            select_default_target(&non_call, None),
            LoopbackTarget::SystemAudio
        );
    }
}
