use crate::audio::{AudioChunk, CaptureChannel, MonoResampler, TARGET_SAMPLE_RATE};
use crate::config::MicMode;
use crate::errors::{self, MicErrorInfo, MicErrorKind};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, SampleFormat, Stream, StreamConfig};
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const BACKOFF_MS: [u64; 4] = [500, 1000, 2000, 5000];
const RECONNECT_LOG_SUMMARY_INTERVAL: Duration = Duration::from_secs(300);

/// Unique identifier for an active microphone subscriber.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SubscriberId(u64);

/// Current operational health of the microphone capture worker.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum MicHealth {
    Ready,
    Unavailable(MicErrorInfo),
}

/// Asynchronous notifications emitted by [`MicCapture`] on health transitions or manual retries.
#[derive(Debug, Clone)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum MicEvent {
    HealthChanged { health: MicHealth, recovered: bool },
    RetryResult { result: Result<(), MicErrorInfo> },
}

pub type MicObserver = Arc<dyn Fn(MicEvent) + Send + Sync>;

/// Bounded RAM-only ring buffer for `MicMode::WarmPreRoll`.
pub struct PreRollBuffer {
    cap: usize,
    buf: VecDeque<f32>,
}

impl PreRollBuffer {
    pub fn new(pre_roll_ms: u32) -> Self {
        let cap = ((pre_roll_ms as usize) * (TARGET_SAMPLE_RATE as usize) / 1000).max(1);
        Self {
            cap,
            buf: VecDeque::with_capacity(cap),
        }
    }

    pub fn set_duration_ms(&mut self, pre_roll_ms: u32) {
        self.cap = ((pre_roll_ms as usize) * (TARGET_SAMPLE_RATE as usize) / 1000).max(1);
        while self.buf.len() > self.cap {
            self.buf.pop_front();
        }
    }

    pub fn push(&mut self, samples: &[f32]) {
        if samples.len() >= self.cap {
            self.buf.clear();
            self.buf.extend(&samples[samples.len() - self.cap..]);
            return;
        }
        let overflow = (self.buf.len() + samples.len()).saturating_sub(self.cap);
        for _ in 0..overflow {
            self.buf.pop_front();
        }
        self.buf.extend(samples);
    }

    pub fn drain_all(&mut self) -> Vec<f32> {
        self.buf.drain(..).collect()
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
}

type FirstFrameCb = Box<dyn FnOnce() + Send>;
type DisconnectCb = Box<dyn FnOnce(MicErrorInfo) + Send>;

struct MicSubscriber {
    id: SubscriberId,
    tx: Sender<AudioChunk>,
    on_first_frame: Option<FirstFrameCb>,
    on_disconnect: Option<DisconnectCb>,
    session_start: Instant,
}

struct CaptureState {
    subscribers: Vec<MicSubscriber>,
    pre_roll: PreRollBuffer,
}

impl CaptureState {
    fn new(pre_roll_ms: u32) -> Self {
        Self {
            subscribers: Vec::new(),
            pre_roll: PreRollBuffer::new(pre_roll_ms),
        }
    }

    fn add_subscriber(
        &mut self,
        id: SubscriberId,
        tx: Sender<AudioChunk>,
        use_pre_roll: bool,
        stream_warm: bool,
        on_first_frame: FirstFrameCb,
        on_disconnect: Option<DisconnectCb>,
    ) -> Option<FirstFrameCb> {
        let now = Instant::now();
        if use_pre_roll && stream_warm {
            let buf = self.pre_roll.drain_all();
            if !buf.is_empty() {
                let _ = tx.send(AudioChunk {
                    source: CaptureChannel::Mic,
                    timestamp_ms: 0,
                    samples_16k: buf,
                });
            }
            self.subscribers.push(MicSubscriber {
                id,
                tx,
                on_first_frame: None,
                on_disconnect,
                session_start: now,
            });
            Some(on_first_frame)
        } else {
            self.subscribers.push(MicSubscriber {
                id,
                tx,
                on_first_frame: Some(on_first_frame),
                on_disconnect,
                session_start: now,
            });
            None
        }
    }

    fn remove_subscriber(&mut self, id: SubscriberId) {
        self.subscribers.retain(|s| s.id != id);
    }

    /// Remove session subscribers (those with `on_disconnect`) so their channels close
    /// immediately, while preserving persistent subscribers (like Meeting Mode).
    fn take_disconnected_subscribers(&mut self) -> Vec<DisconnectCb> {
        let mut cbs = Vec::new();
        let mut keep = Vec::with_capacity(self.subscribers.len());
        for mut sub in self.subscribers.drain(..) {
            if let Some(cb) = sub.on_disconnect.take() {
                cbs.push(cb);
            } else {
                keep.push(sub);
            }
        }
        self.subscribers = keep;
        cbs
    }
}

fn lock_state(state: &Mutex<CaptureState>) -> MutexGuard<'_, CaptureState> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LogDecision {
    LogFirst,
    LogChanged,
    LogSummary { total_failures: u32 },
    Suppress,
}

/// Deduplicates repeated identical reconnect errors while still logging changes and periodic summaries.
#[derive(Debug, Default)]
struct ReconnectLogState {
    last_key: Option<(MicErrorKind, Option<String>, String)>,
    suppressed: u32,
    total_failures: u32,
    last_summary_at: Option<Instant>,
}

impl ReconnectLogState {
    fn record_failure(&mut self, info: &MicErrorInfo, now: Instant) -> LogDecision {
        let (kind, code, raw) = info.dedupe_key();
        let key = (kind, code.map(str::to_string), raw.to_string());
        self.total_failures = self.total_failures.saturating_add(1);

        match &self.last_key {
            None => {
                self.last_key = Some(key);
                self.last_summary_at = Some(now);
                self.suppressed = 0;
                LogDecision::LogFirst
            }
            Some(prev) if prev != &key => {
                self.last_key = Some(key);
                self.last_summary_at = Some(now);
                self.suppressed = 0;
                LogDecision::LogChanged
            }
            Some(_) => {
                self.suppressed = self.suppressed.saturating_add(1);
                let due = self
                    .last_summary_at
                    .is_some_and(|t| now.saturating_duration_since(t) >= RECONNECT_LOG_SUMMARY_INTERVAL);
                if due {
                    self.last_summary_at = Some(now);
                    self.suppressed = 0;
                    LogDecision::LogSummary {
                        total_failures: self.total_failures,
                    }
                } else {
                    LogDecision::Suppress
                }
            }
        }
    }

    fn record_recovery(&mut self) -> Option<u32> {
        if self.total_failures == 0 {
            return None;
        }
        let prior = self.total_failures;
        self.last_key = None;
        self.suppressed = 0;
        self.total_failures = 0;
        self.last_summary_at = None;
        Some(prior)
    }
}

fn log_failure(log_state: &mut ReconnectLogState, info: &MicErrorInfo, delay_ms: Option<u64>) {
    let retry_note = match delay_ms {
        Some(ms) => format!("retrying in {ms} ms"),
        None => "stream idle".to_string(),
    };
    match log_state.record_failure(info, Instant::now()) {
        LogDecision::LogFirst => {
            tracing::warn!(
                "mic unavailable ({:?}): {}; {retry_note}",
                info.kind,
                info.raw
            );
        }
        LogDecision::LogChanged => {
            tracing::warn!(
                "mic error changed ({:?}): {}; {retry_note}",
                info.kind,
                info.raw
            );
        }
        LogDecision::LogSummary { total_failures } => {
            tracing::warn!(
                "mic still unavailable after {total_failures} failed attempts ({:?}): {}; {retry_note}",
                info.kind,
                info.raw
            );
        }
        LogDecision::Suppress => {}
    }
}

fn log_recovery(log_state: &mut ReconnectLogState) {
    if let Some(prior) = log_state.record_recovery() {
        tracing::info!("mic stream recovered after {prior} failed attempt(s)");
    }
}

fn publish_health(current: &mut MicHealth, next: MicHealth, observer: &MicObserver) {
    let changed = match (&*current, &next) {
        (MicHealth::Ready, MicHealth::Ready) => false,
        (MicHealth::Unavailable(a), MicHealth::Unavailable(b)) => {
            a.kind != b.kind || a.code != b.code
        }
        _ => true,
    };
    if !changed {
        return;
    }
    let recovered = matches!(&*current, MicHealth::Unavailable(_)) && matches!(&next, MicHealth::Ready);
    *current = next.clone();
    observer(MicEvent::HealthChanged {
        health: next,
        recovered,
    });
}

enum MicCommand {
    Subscribe {
        id: SubscriberId,
        tx: Sender<AudioChunk>,
        use_pre_roll: bool,
        on_first_frame: FirstFrameCb,
        on_error: Box<dyn FnOnce(MicErrorInfo) + Send>,
        on_disconnect: Option<DisconnectCb>,
    },
    Unsubscribe {
        id: SubscriberId,
    },
    SetMode {
        mode: MicMode,
        pre_roll_ms: u32,
    },
    RetryNow,
    StreamError {
        generation: u64,
        info: MicErrorInfo,
        immediate_retry: bool,
    },
    Shutdown,
}

/// Pure reconnect backoff progression capped at 5000 ms.
pub(crate) fn backoff_delay_ms(attempt: u32) -> u64 {
    BACKOFF_MS[(attempt as usize).min(BACKOFF_MS.len() - 1)]
}

/// Owns `cpal::Stream` on a dedicated thread because WASAPI streams are `!Send`.
pub struct MicCapture {
    cmd_tx: Sender<MicCommand>,
    observer: MicObserver,
    next_sub_id: AtomicU64,
    _thread: JoinHandle<()>,
}

impl MicCapture {
    pub fn new(initial_mode: MicMode, pre_roll_ms: u32) -> Self {
        Self::new_with_observer(initial_mode, pre_roll_ms, |_| {})
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn new_with_observer<O>(initial_mode: MicMode, pre_roll_ms: u32, on_event: O) -> Self
    where
        O: Fn(MicEvent) + Send + Sync + 'static,
    {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let err_tx = cmd_tx.clone();
        let observer: MicObserver = Arc::new(on_event);
        let obs_bg = Arc::clone(&observer);
        let thread = thread::Builder::new()
            .name("tinyquill-mic".into())
            .spawn(move || mic_thread_main(cmd_rx, err_tx, obs_bg, initial_mode, pre_roll_ms))
            .expect("failed to spawn mic thread");
        Self {
            cmd_tx,
            observer,
            next_sub_id: AtomicU64::new(1),
            _thread: thread,
        }
    }

    /// Persistent subscription (stays attached across background reconnects, e.g., Meeting Mode).
    pub fn subscribe<F, E>(
        &self,
        tx: Sender<AudioChunk>,
        use_pre_roll: bool,
        on_first_frame: F,
        on_error: E,
    ) -> SubscriberId
    where
        F: FnOnce() + Send + 'static,
        E: FnOnce(MicErrorInfo) + Send + 'static,
    {
        self.subscribe_inner(tx, use_pre_roll, on_first_frame, on_error, None)
    }

    /// Session subscription (notifies `on_disconnect` and closes channel if the mic drops mid-stream).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn subscribe_session<F, E, D>(
        &self,
        tx: Sender<AudioChunk>,
        use_pre_roll: bool,
        on_first_frame: F,
        on_error: E,
        on_disconnect: D,
    ) -> SubscriberId
    where
        F: FnOnce() + Send + 'static,
        E: FnOnce(MicErrorInfo) + Send + 'static,
        D: FnOnce(MicErrorInfo) + Send + 'static,
    {
        self.subscribe_inner(
            tx,
            use_pre_roll,
            on_first_frame,
            on_error,
            Some(Box::new(on_disconnect)),
        )
    }

    fn subscribe_inner<F, E>(
        &self,
        tx: Sender<AudioChunk>,
        use_pre_roll: bool,
        on_first_frame: F,
        on_error: E,
        on_disconnect: Option<DisconnectCb>,
    ) -> SubscriberId
    where
        F: FnOnce() + Send + 'static,
        E: FnOnce(MicErrorInfo) + Send + 'static,
    {
        let id = SubscriberId(self.next_sub_id.fetch_add(1, Ordering::Relaxed));
        let cmd = MicCommand::Subscribe {
            id,
            tx,
            use_pre_roll,
            on_first_frame: Box::new(on_first_frame),
            on_error: Box::new(on_error),
            on_disconnect,
        };
        if let Err(mpsc::SendError(MicCommand::Subscribe { on_error, .. })) =
            self.cmd_tx.send(cmd)
        {
            on_error(MicErrorInfo::worker_unavailable(
                "microphone worker thread is not running",
            ));
        }
        id
    }

    pub fn unsubscribe(&self, id: SubscriberId) {
        let _ = self.cmd_tx.send(MicCommand::Unsubscribe { id });
    }

    pub fn set_mode(&self, mode: MicMode, pre_roll_ms: u32) {
        let _ = self.cmd_tx.send(MicCommand::SetMode { mode, pre_roll_ms });
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn retry_now(&self) {
        if self.cmd_tx.send(MicCommand::RetryNow).is_err() {
            (self.observer)(MicEvent::RetryResult {
                result: Err(MicErrorInfo::worker_unavailable(
                    "microphone worker thread is not running",
                )),
            });
        }
    }
}

impl Drop for MicCapture {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(MicCommand::Shutdown);
    }
}

struct MicRuntime {
    state: Arc<Mutex<CaptureState>>,
    cmd_tx: Sender<MicCommand>,
    observer: MicObserver,
    mode: MicMode,
    pre_roll_ms: u32,
    stream: Option<Stream>,
    current_gen: u64,
    reconnect_at: Option<Instant>,
    reconnect_attempt: u32,
    health: MicHealth,
    log_state: ReconnectLogState,
}

impl MicRuntime {
    fn schedule_reconnect(&mut self, info: &MicErrorInfo) {
        let delay = backoff_delay_ms(self.reconnect_attempt);
        log_failure(&mut self.log_state, info, Some(delay));
        self.reconnect_attempt = self.reconnect_attempt.saturating_add(1);
        self.reconnect_at = Some(Instant::now() + Duration::from_millis(delay));
    }

    fn disconnect_session_subscribers(&self, info: &MicErrorInfo) {
        let cbs = lock_state(&self.state).take_disconnected_subscribers();
        for cb in cbs {
            cb(info.clone());
        }
    }

    fn handle_reconnect_tick(&mut self) {
        self.reconnect_at = None;
        let should_open =
            self.mode == MicMode::WarmPreRoll || !lock_state(&self.state).subscribers.is_empty();
        if !should_open || self.stream.is_some() {
            return;
        }
        self.current_gen = self.current_gen.wrapping_add(1);
        match open_default_mic_stream(
            Arc::clone(&self.state),
            self.cmd_tx.clone(),
            self.current_gen,
        ) {
            Ok(s) => {
                self.stream = Some(s);
                self.reconnect_attempt = 0;
                log_recovery(&mut self.log_state);
                publish_health(&mut self.health, MicHealth::Ready, &self.observer);
            }
            Err(info) => {
                publish_health(
                    &mut self.health,
                    MicHealth::Unavailable(info.clone()),
                    &self.observer,
                );
                self.schedule_reconnect(&info);
            }
        }
    }

    fn handle_command(&mut self, cmd: MicCommand) -> bool {
        match cmd {
            MicCommand::Subscribe {
                id,
                tx,
                use_pre_roll,
                on_first_frame,
                on_error,
                on_disconnect,
            } => {
                if self.stream.is_some() {
                    let sync_cb = lock_state(&self.state).add_subscriber(
                        id,
                        tx,
                        use_pre_roll,
                        true,
                        on_first_frame,
                        on_disconnect,
                    );
                    if let Some(cb) = sync_cb {
                        cb();
                    }
                } else {
                    {
                        let mut st = lock_state(&self.state);
                        if self.mode == MicMode::OpenOnPress && st.subscribers.is_empty() {
                            st.pre_roll.drain_all();
                        }
                        st.add_subscriber(
                            id,
                            tx,
                            use_pre_roll,
                            false,
                            on_first_frame,
                            on_disconnect,
                        );
                    }
                    self.current_gen = self.current_gen.wrapping_add(1);
                    match open_default_mic_stream(
                        Arc::clone(&self.state),
                        self.cmd_tx.clone(),
                        self.current_gen,
                    ) {
                        Ok(s) => {
                            self.stream = Some(s);
                            self.reconnect_attempt = 0;
                            self.reconnect_at = None;
                            log_recovery(&mut self.log_state);
                            publish_health(&mut self.health, MicHealth::Ready, &self.observer);
                        }
                        Err(info) => {
                            lock_state(&self.state).remove_subscriber(id);
                            publish_health(
                                &mut self.health,
                                MicHealth::Unavailable(info.clone()),
                                &self.observer,
                            );
                            if self.mode == MicMode::WarmPreRoll && self.reconnect_at.is_none() {
                                self.schedule_reconnect(&info);
                            } else {
                                log_failure(&mut self.log_state, &info, None);
                            }
                            on_error(info);
                        }
                    }
                }
            }
            MicCommand::Unsubscribe { id } => {
                let empty = {
                    let mut st = lock_state(&self.state);
                    st.remove_subscriber(id);
                    let is_empty = st.subscribers.is_empty();
                    if self.mode == MicMode::OpenOnPress && is_empty {
                        st.pre_roll.drain_all();
                    }
                    is_empty
                };
                if self.mode == MicMode::OpenOnPress && empty {
                    // Drop stream only when no subscribers remain so Windows clears the mic indicator.
                    self.stream = None;
                    self.reconnect_at = None;
                    self.reconnect_attempt = 0;
                }
            }
            MicCommand::SetMode {
                mode: new_mode,
                pre_roll_ms: new_ms,
            } => {
                self.mode = new_mode;
                self.pre_roll_ms = new_ms;
                let has_subscribers = {
                    let mut st = lock_state(&self.state);
                    st.pre_roll.set_duration_ms(self.pre_roll_ms);
                    !st.subscribers.is_empty()
                };
                match self.mode {
                    MicMode::OpenOnPress => {
                        if !has_subscribers {
                            self.stream = None;
                            self.reconnect_at = None;
                            self.reconnect_attempt = 0;
                            lock_state(&self.state).pre_roll.drain_all();
                        }
                    }
                    MicMode::WarmPreRoll => {
                        if self.stream.is_none() {
                            self.current_gen = self.current_gen.wrapping_add(1);
                            match open_default_mic_stream(
                                Arc::clone(&self.state),
                                self.cmd_tx.clone(),
                                self.current_gen,
                            ) {
                                Ok(s) => {
                                    self.stream = Some(s);
                                    self.reconnect_attempt = 0;
                                    self.reconnect_at = None;
                                    log_recovery(&mut self.log_state);
                                    publish_health(
                                        &mut self.health,
                                        MicHealth::Ready,
                                        &self.observer,
                                    );
                                }
                                Err(info) => {
                                    publish_health(
                                        &mut self.health,
                                        MicHealth::Unavailable(info.clone()),
                                        &self.observer,
                                    );
                                    self.schedule_reconnect(&info);
                                }
                            }
                        }
                    }
                }
            }
            MicCommand::RetryNow => {
                self.reconnect_attempt = 0;
                self.reconnect_at = None;
                if self.stream.is_some() {
                    log_recovery(&mut self.log_state);
                    publish_health(&mut self.health, MicHealth::Ready, &self.observer);
                    (self.observer)(MicEvent::RetryResult { result: Ok(()) });
                    return true;
                }
                let keep_open = self.mode == MicMode::WarmPreRoll
                    || !lock_state(&self.state).subscribers.is_empty();
                self.current_gen = self.current_gen.wrapping_add(1);
                match open_default_mic_stream(
                    Arc::clone(&self.state),
                    self.cmd_tx.clone(),
                    self.current_gen,
                ) {
                    Ok(s) => {
                        if keep_open {
                            self.stream = Some(s);
                        } else {
                            drop(s);
                        }
                        log_recovery(&mut self.log_state);
                        publish_health(&mut self.health, MicHealth::Ready, &self.observer);
                        (self.observer)(MicEvent::RetryResult { result: Ok(()) });
                    }
                    Err(info) => {
                        publish_health(
                            &mut self.health,
                            MicHealth::Unavailable(info.clone()),
                            &self.observer,
                        );
                        if keep_open {
                            self.schedule_reconnect(&info);
                        } else {
                            log_failure(&mut self.log_state, &info, None);
                        }
                        (self.observer)(MicEvent::RetryResult { result: Err(info) });
                    }
                }
            }
            MicCommand::StreamError {
                generation,
                info,
                immediate_retry,
            } => {
                if generation != self.current_gen {
                    return true;
                }
                self.stream = None;
                let should_open = self.mode == MicMode::WarmPreRoll
                    || !lock_state(&self.state).subscribers.is_empty();
                let failure_info = if immediate_retry && should_open {
                    self.current_gen = self.current_gen.wrapping_add(1);
                    match open_default_mic_stream(
                        Arc::clone(&self.state),
                        self.cmd_tx.clone(),
                        self.current_gen,
                    ) {
                        Ok(s) => {
                            self.stream = Some(s);
                            self.reconnect_attempt = 0;
                            self.reconnect_at = None;
                            self.log_state.record_recovery();
                            tracing::info!("mic stream seamlessly switched to new default device");
                            publish_health(&mut self.health, MicHealth::Ready, &self.observer);
                            return true;
                        }
                        Err(reopen_err) => reopen_err,
                    }
                } else {
                    info
                };

                self.disconnect_session_subscribers(&failure_info);
                publish_health(
                    &mut self.health,
                    MicHealth::Unavailable(failure_info.clone()),
                    &self.observer,
                );

                let should_reconnect = self.mode == MicMode::WarmPreRoll
                    || !lock_state(&self.state).subscribers.is_empty();
                if should_reconnect {
                    self.schedule_reconnect(&failure_info);
                } else {
                    log_failure(&mut self.log_state, &failure_info, None);
                }
            }
            MicCommand::Shutdown => {
                lock_state(&self.state).subscribers.clear();
                drop(self.stream.take());
                return false;
            }
        }
        true
    }
}

fn mic_thread_main(
    cmd_rx: Receiver<MicCommand>,
    cmd_tx: Sender<MicCommand>,
    observer: MicObserver,
    mode: MicMode,
    pre_roll_ms: u32,
) {
    let mut rt = MicRuntime {
        state: Arc::new(Mutex::new(CaptureState::new(pre_roll_ms))),
        cmd_tx,
        observer,
        mode,
        pre_roll_ms,
        stream: None,
        current_gen: 0,
        reconnect_at: None,
        reconnect_attempt: 0,
        health: MicHealth::Ready,
        log_state: ReconnectLogState::default(),
    };

    if rt.mode == MicMode::WarmPreRoll {
        rt.current_gen = rt.current_gen.wrapping_add(1);
        match open_default_mic_stream(Arc::clone(&rt.state), rt.cmd_tx.clone(), rt.current_gen) {
            Ok(s) => rt.stream = Some(s),
            Err(info) => {
                publish_health(
                    &mut rt.health,
                    MicHealth::Unavailable(info.clone()),
                    &rt.observer,
                );
                rt.schedule_reconnect(&info);
            }
        }
    }

    loop {
        let next_cmd = if let Some(deadline) = rt.reconnect_at {
            let wait = deadline.saturating_duration_since(Instant::now());
            match cmd_rx.recv_timeout(wait) {
                Ok(cmd) => Some(cmd),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match cmd_rx.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => break,
            }
        };

        let keep_running = match catch_unwind(AssertUnwindSafe(|| match next_cmd {
            Some(cmd) => rt.handle_command(cmd),
            None => {
                rt.handle_reconnect_tick();
                true
            }
        })) {
            Ok(cont) => cont,
            Err(_) => {
                tracing::error!("mic worker caught unexpected panic; resetting stream state");
                rt.stream = None;
                let info = MicErrorInfo::worker_unavailable(
                    "microphone worker caught unexpected panic",
                );
                rt.disconnect_session_subscribers(&info);
                publish_health(
                    &mut rt.health,
                    MicHealth::Unavailable(info.clone()),
                    &rt.observer,
                );
                if rt.mode == MicMode::WarmPreRoll
                    || !lock_state(&rt.state).subscribers.is_empty()
                {
                    rt.schedule_reconnect(&info);
                }
                true
            }
        };

        if !keep_running {
            break;
        }
    }
}

fn open_default_mic_stream(
    state: Arc<Mutex<CaptureState>>,
    cmd_tx: Sender<MicCommand>,
    generation: u64,
) -> Result<Stream, MicErrorInfo> {
    match catch_unwind(AssertUnwindSafe(|| {
        open_default_mic_stream_inner(state, cmd_tx, generation)
    })) {
        Ok(res) => res,
        Err(_) => Err(MicErrorInfo {
            kind: MicErrorKind::DriverOrApo,
            code: None,
            raw: "unexpected panic while opening microphone stream".to_string(),
        }),
    }
}

fn open_default_mic_stream_inner(
    state: Arc<Mutex<CaptureState>>,
    cmd_tx: Sender<MicCommand>,
    generation: u64,
) -> Result<Stream, MicErrorInfo> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| errors::classify_cpal_error(
            ErrorKind::DeviceNotAvailable,
            "no default microphone input device found",
        ))?;
    let supported = device.default_input_config().map_err(|e| {
        errors::classify_cpal_error(e.kind(), format!("failed to query default mic config: {e}"))
    })?;
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let in_rate = config.sample_rate;
    let channels = config.channels;
    tracing::info!(
        "opening mic input: {} Hz, {} ch, {:?}",
        in_rate,
        channels,
        sample_format
    );

    let err_fn = move |err: cpal::Error| match err.kind() {
        ErrorKind::Xrun => {
            tracing::debug!("mic stream xrun: {err}");
        }
        ErrorKind::RealtimeDenied => {
            tracing::debug!("mic realtime priority denied: {err}");
        }
        ErrorKind::DeviceChanged => {
            tracing::info!("mic stream rerouted automatically: {err}");
        }
        ErrorKind::StreamInvalidated => {
            let _ = cmd_tx.send(MicCommand::StreamError {
                generation,
                info: errors::classify_cpal_error(err.kind(), err.to_string()),
                immediate_retry: true,
            });
        }
        kind => {
            let _ = cmd_tx.send(MicCommand::StreamError {
                generation,
                info: errors::classify_cpal_error(kind, err.to_string()),
                immediate_retry: false,
            });
        }
    };

    let stream = match sample_format {
        SampleFormat::F32 => {
            let mut resampler = MonoResampler::new(in_rate, TARGET_SAMPLE_RATE, channels);
            device.build_input_stream(
                config,
                move |data: &[f32], _| {
                    let samples = resampler.push_f32(data);
                    dispatch_samples(&state, samples);
                },
                err_fn,
                None,
            )
        }
        SampleFormat::I16 => {
            let mut resampler = MonoResampler::new(in_rate, TARGET_SAMPLE_RATE, channels);
            device.build_input_stream(
                config,
                move |data: &[i16], _| {
                    let samples = resampler.push_i16(data);
                    dispatch_samples(&state, samples);
                },
                err_fn,
                None,
            )
        }
        SampleFormat::U16 => {
            let mut resampler = MonoResampler::new(in_rate, TARGET_SAMPLE_RATE, channels);
            device.build_input_stream(
                config,
                move |data: &[u16], _| {
                    let samples = resampler.push_u16(data);
                    dispatch_samples(&state, samples);
                },
                err_fn,
                None,
            )
        }
        SampleFormat::I32 => {
            let mut resampler = MonoResampler::new(in_rate, TARGET_SAMPLE_RATE, channels);
            device.build_input_stream(
                config,
                move |data: &[i32], _| {
                    let samples = resampler.push_i32(data);
                    dispatch_samples(&state, samples);
                },
                err_fn,
                None,
            )
        }
        SampleFormat::F64 => {
            let mut resampler = MonoResampler::new(in_rate, TARGET_SAMPLE_RATE, channels);
            device.build_input_stream(
                config,
                move |data: &[f64], _| {
                    let samples = resampler.push_f64(data);
                    dispatch_samples(&state, samples);
                },
                err_fn,
                None,
            )
        }
        other => {
            return Err(errors::classify_cpal_error(
                ErrorKind::UnsupportedConfig,
                format!("unsupported mic sample format: {other:?}"),
            ));
        }
    }
    .map_err(|e| errors::classify_cpal_error(e.kind(), format!("failed to build mic stream: {e}")))?;

    stream
        .play()
        .map_err(|e| errors::classify_cpal_error(e.kind(), format!("failed to start mic stream: {e}")))?;
    Ok(stream)
}

fn dispatch_samples(state: &Arc<Mutex<CaptureState>>, samples: Vec<f32>) {
    if samples.is_empty() {
        return;
    }
    let ready_cbs: Vec<FirstFrameCb> = {
        let mut st = lock_state(state);
        // Always feed pre-roll so dictation gets warm audio even while a non-pre-roll subscriber is active.
        st.pre_roll.push(&samples);
        let mut cbs = Vec::new();
        st.subscribers.retain_mut(|sub| {
            let ts = sub.session_start.elapsed().as_millis() as u64;
            let sent = sub
                .tx
                .send(AudioChunk {
                    source: CaptureChannel::Mic,
                    timestamp_ms: ts,
                    samples_16k: samples.clone(),
                })
                .is_ok();
            if sent {
                if let Some(cb) = sub.on_first_frame.take() {
                    cbs.push(cb);
                }
            }
            sent
        });
        cbs
    };
    for cb in ready_cbs {
        cb();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn pre_roll_buffer_caps_and_drains_chronologically() {
        let mut buf = PreRollBuffer::new(100); // 1600 samples at 16 kHz
        let first: Vec<f32> = (0..1000).map(|i| i as f32).collect();
        let second: Vec<f32> = (1000..2200).map(|i| i as f32).collect();
        buf.push(&first);
        buf.push(&second);
        assert_eq!(buf.len(), 1600);
        let drained = buf.drain_all();
        assert_eq!(drained.len(), 1600);
        assert_eq!(drained[0], 600.0);
        assert_eq!(*drained.last().unwrap(), 2199.0);
        assert_eq!(buf.len(), 0);
    }

    #[test]
    fn pre_roll_buffer_handles_oversized_chunk() {
        let mut buf = PreRollBuffer::new(10); // 160 samples
        let chunk: Vec<f32> = (0..500).map(|i| i as f32).collect();
        buf.push(&chunk);
        let drained = buf.drain_all();
        assert_eq!(drained.len(), 160);
        assert_eq!(drained[0], 340.0);
        assert_eq!(*drained.last().unwrap(), 499.0);
    }

    #[test]
    fn multi_subscriber_fan_out_fires_first_frame_once_and_delivers_identical_chunks() {
        let state = Arc::new(Mutex::new(CaptureState::new(100)));
        let (tx1, rx1) = mpsc::channel();
        let (tx2, rx2) = mpsc::channel();
        let c1 = Arc::new(AtomicUsize::new(0));
        let c2 = Arc::new(AtomicUsize::new(0));

        {
            let mut st = lock_state(&state);
            let c1_cl = Arc::clone(&c1);
            let c2_cl = Arc::clone(&c2);
            st.add_subscriber(
                SubscriberId(1),
                tx1,
                false,
                true,
                Box::new(move || {
                    c1_cl.fetch_add(1, Ordering::SeqCst);
                }),
                None,
            );
            st.add_subscriber(
                SubscriberId(2),
                tx2,
                false,
                true,
                Box::new(move || {
                    c2_cl.fetch_add(1, Ordering::SeqCst);
                }),
                None,
            );
        }

        dispatch_samples(&state, vec![0.1, 0.2, 0.3]);
        dispatch_samples(&state, vec![0.4, 0.5]);

        assert_eq!(c1.load(Ordering::SeqCst), 1);
        assert_eq!(c2.load(Ordering::SeqCst), 1);
        assert_eq!(rx1.try_recv().unwrap().samples_16k, vec![0.1, 0.2, 0.3]);
        assert_eq!(rx1.try_recv().unwrap().samples_16k, vec![0.4, 0.5]);
        assert_eq!(rx2.try_recv().unwrap().samples_16k, vec![0.1, 0.2, 0.3]);
        assert_eq!(rx2.try_recv().unwrap().samples_16k, vec![0.4, 0.5]);
    }

    #[test]
    fn unsubscribe_and_dead_channel_cleanup_preserve_other_subscribers() {
        let state = Arc::new(Mutex::new(CaptureState::new(100)));
        let (tx1, rx1) = mpsc::channel();
        let (tx2, rx2) = mpsc::channel();
        let (tx3, rx3) = mpsc::channel();

        {
            let mut st = lock_state(&state);
            st.add_subscriber(SubscriberId(1), tx1, false, true, Box::new(|| {}), None);
            st.add_subscriber(SubscriberId(2), tx2, false, true, Box::new(|| {}), None);
            st.add_subscriber(SubscriberId(3), tx3, false, true, Box::new(|| {}), None);
            st.remove_subscriber(SubscriberId(1));
        }
        // Drop receiver 2 to simulate dead channel.
        drop(rx2);

        dispatch_samples(&state, vec![1.0, 2.0]);
        assert!(rx1.try_recv().is_err());
        assert_eq!(rx3.try_recv().unwrap().samples_16k, vec![1.0, 2.0]);
        assert_eq!(lock_state(&state).subscribers.len(), 1);
        assert_eq!(lock_state(&state).subscribers[0].id, SubscriberId(3));
    }

    #[test]
    fn pre_roll_stays_populated_while_non_pre_roll_subscriber_is_active() {
        let state = Arc::new(Mutex::new(CaptureState::new(100)));
        let (meeting_tx, meeting_rx) = mpsc::channel();

        {
            let mut st = lock_state(&state);
            let cb =
                st.add_subscriber(SubscriberId(1), meeting_tx, false, true, Box::new(|| {}), None);
            assert!(cb.is_none());
        }

        dispatch_samples(&state, vec![0.25, 0.5, 0.75]);
        assert_eq!(meeting_rx.try_recv().unwrap().samples_16k, vec![0.25, 0.5, 0.75]);
        assert_eq!(lock_state(&state).pre_roll.len(), 3);

        // Now attach a dictation subscriber with use_pre_roll = true while warm.
        let (dict_tx, dict_rx) = mpsc::channel();
        let fired = Arc::new(AtomicUsize::new(0));
        let fired_cl = Arc::clone(&fired);
        let sync_cb = lock_state(&state).add_subscriber(
            SubscriberId(2),
            dict_tx,
            true,
            true,
            Box::new(move || {
                fired_cl.fetch_add(1, Ordering::SeqCst);
            }),
            None,
        );
        sync_cb.expect("expected sync first-frame cb for warm pre-roll")();
        assert_eq!(fired.load(Ordering::SeqCst), 1);
        assert_eq!(dict_rx.try_recv().unwrap().samples_16k, vec![0.25, 0.5, 0.75]);
    }

    #[test]
    fn disconnect_removes_session_subscribers_and_preserves_persistent_ones() {
        let mut st = CaptureState::new(100);
        let (persist_tx, _persist_rx) = mpsc::channel();
        let (sess_tx, sess_rx) = mpsc::channel();
        let fired = Arc::new(AtomicUsize::new(0));
        let fired_cl = Arc::clone(&fired);

        st.add_subscriber(SubscriberId(1), persist_tx, false, true, Box::new(|| {}), None);
        st.add_subscriber(
            SubscriberId(2),
            sess_tx,
            false,
            true,
            Box::new(|| {}),
            Some(Box::new(move |info| {
                assert_eq!(info.kind, MicErrorKind::NoDevice);
                fired_cl.fetch_add(1, Ordering::SeqCst);
            })),
        );

        let cbs = st.take_disconnected_subscribers();
        assert_eq!(cbs.len(), 1);
        assert_eq!(st.subscribers.len(), 1);
        assert_eq!(st.subscribers[0].id, SubscriberId(1));

        // Session sender is dropped when its subscriber is removed, so rx sees Disconnected.
        assert!(sess_rx.try_recv().is_err());

        let err = errors::classify_cpal_error(ErrorKind::DeviceNotAvailable, "unplugged");
        for cb in cbs {
            cb(err.clone());
        }
        assert_eq!(fired.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn reconnect_log_state_dedupes_detects_changes_summarizes_and_resets() {
        let mut log = ReconnectLogState::default();
        let t0 = Instant::now();
        let err_a = errors::classify_cpal_error(ErrorKind::BackendError, "fail (0x80040110)");
        let err_b = errors::classify_cpal_error(ErrorKind::DeviceBusy, "in use (0x8889000A)");

        assert_eq!(log.record_failure(&err_a, t0), LogDecision::LogFirst);
        assert_eq!(
            log.record_failure(&err_a, t0 + Duration::from_secs(5)),
            LogDecision::Suppress
        );
        assert_eq!(
            log.record_failure(&err_a, t0 + Duration::from_secs(301)),
            LogDecision::LogSummary { total_failures: 3 }
        );
        assert_eq!(
            log.record_failure(&err_b, t0 + Duration::from_secs(305)),
            LogDecision::LogChanged
        );
        assert_eq!(log.record_recovery(), Some(4));
        assert_eq!(log.record_recovery(), None);
        assert_eq!(
            log.record_failure(&err_b, t0 + Duration::from_secs(310)),
            LogDecision::LogFirst
        );
    }

    #[test]
    fn lock_state_recovers_from_poisoned_mutex() {
        let state = Arc::new(Mutex::new(CaptureState::new(100)));
        let poisoned = Arc::clone(&state);
        let _ = thread::spawn(move || {
            let _g = poisoned.lock().unwrap();
            panic!("simulate panic while holding mutex");
        })
        .join();
        assert!(state.is_poisoned());
        let st = lock_state(&state);
        assert!(st.subscribers.is_empty());
    }

    #[test]
    fn backoff_delay_progresses_and_caps_at_5000ms() {
        assert_eq!(backoff_delay_ms(0), 500);
        assert_eq!(backoff_delay_ms(1), 1000);
        assert_eq!(backoff_delay_ms(2), 2000);
        assert_eq!(backoff_delay_ms(3), 5000);
        assert_eq!(backoff_delay_ms(4), 5000);
        assert_eq!(backoff_delay_ms(99), 5000);
    }
}
