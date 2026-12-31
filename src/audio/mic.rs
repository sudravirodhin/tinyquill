use crate::audio::{AudioChunk, CaptureChannel, MonoResampler, TARGET_SAMPLE_RATE};
use crate::config::MicMode;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const BACKOFF_MS: [u64; 4] = [500, 1000, 2000, 5000];

/// Unique identifier for an active microphone subscriber.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SubscriberId(u64);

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

struct MicSubscriber {
    id: SubscriberId,
    tx: Sender<AudioChunk>,
    on_first_frame: Option<FirstFrameCb>,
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
                session_start: now,
            });
            Some(on_first_frame)
        } else {
            self.subscribers.push(MicSubscriber {
                id,
                tx,
                on_first_frame: Some(on_first_frame),
                session_start: now,
            });
            None
        }
    }

    fn remove_subscriber(&mut self, id: SubscriberId) {
        self.subscribers.retain(|s| s.id != id);
    }
}

enum MicCommand {
    Subscribe {
        id: SubscriberId,
        tx: Sender<AudioChunk>,
        use_pre_roll: bool,
        on_first_frame: FirstFrameCb,
        on_error: Box<dyn FnOnce(String) + Send>,
    },
    Unsubscribe {
        id: SubscriberId,
    },
    SetMode {
        mode: MicMode,
        pre_roll_ms: u32,
    },
    StreamError {
        generation: u64,
        error: String,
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
    next_sub_id: AtomicU64,
    _thread: JoinHandle<()>,
}

impl MicCapture {
    pub fn new(initial_mode: MicMode, pre_roll_ms: u32) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let err_tx = cmd_tx.clone();
        let thread = thread::Builder::new()
            .name("tinyquill-mic".into())
            .spawn(move || mic_thread_main(cmd_rx, err_tx, initial_mode, pre_roll_ms))
            .expect("failed to spawn mic thread");
        Self {
            cmd_tx,
            next_sub_id: AtomicU64::new(1),
            _thread: thread,
        }
    }

    /// Subscribe to resampled 16 kHz mono mic chunks. Returns a `SubscriberId` synchronously.
    pub fn subscribe<F, E>(
        &self,
        tx: Sender<AudioChunk>,
        use_pre_roll: bool,
        on_first_frame: F,
        on_error: E,
    ) -> SubscriberId
    where
        F: FnOnce() + Send + 'static,
        E: FnOnce(String) + Send + 'static,
    {
        let id = SubscriberId(self.next_sub_id.fetch_add(1, Ordering::Relaxed));
        let _ = self.cmd_tx.send(MicCommand::Subscribe {
            id,
            tx,
            use_pre_roll,
            on_first_frame: Box::new(on_first_frame),
            on_error: Box::new(on_error),
        });
        id
    }

    pub fn unsubscribe(&self, id: SubscriberId) {
        let _ = self.cmd_tx.send(MicCommand::Unsubscribe { id });
    }

    pub fn set_mode(&self, mode: MicMode, pre_roll_ms: u32) {
        let _ = self.cmd_tx.send(MicCommand::SetMode { mode, pre_roll_ms });
    }
}

impl Drop for MicCapture {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(MicCommand::Shutdown);
    }
}

fn mic_thread_main(
    cmd_rx: Receiver<MicCommand>,
    cmd_tx: Sender<MicCommand>,
    mut mode: MicMode,
    mut pre_roll_ms: u32,
) {
    let state = Arc::new(Mutex::new(CaptureState::new(pre_roll_ms)));
    let mut stream: Option<Stream> = None;
    let mut current_gen: u64 = 0;
    let mut reconnect_at: Option<Instant> = None;
    let mut reconnect_attempt: u32 = 0;

    if mode == MicMode::WarmPreRoll {
        current_gen = current_gen.wrapping_add(1);
        match open_default_mic_stream(Arc::clone(&state), cmd_tx.clone(), current_gen) {
            Ok(s) => stream = Some(s),
            Err(e) => {
                let delay = backoff_delay_ms(reconnect_attempt);
                tracing::warn!(
                    "failed to open warm mic stream at startup ({e}); retrying in {delay} ms"
                );
                reconnect_attempt = reconnect_attempt.saturating_add(1);
                reconnect_at = Some(Instant::now() + Duration::from_millis(delay));
            }
        }
    }

    loop {
        let next_cmd = if let Some(deadline) = reconnect_at {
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

        let Some(cmd) = next_cmd else {
            // Reconnect backoff timer elapsed.
            reconnect_at = None;
            let should_open =
                mode == MicMode::WarmPreRoll || !state.lock().unwrap().subscribers.is_empty();
            if should_open && stream.is_none() {
                current_gen = current_gen.wrapping_add(1);
                match open_default_mic_stream(Arc::clone(&state), cmd_tx.clone(), current_gen) {
                    Ok(s) => {
                        stream = Some(s);
                        reconnect_attempt = 0;
                        tracing::info!("mic stream recovered successfully");
                    }
                    Err(e) => {
                        let delay = backoff_delay_ms(reconnect_attempt);
                        tracing::warn!(
                            "mic reconnect attempt {} failed ({e}); retrying in {delay} ms",
                            reconnect_attempt + 1
                        );
                        reconnect_attempt = reconnect_attempt.saturating_add(1);
                        reconnect_at = Some(Instant::now() + Duration::from_millis(delay));
                    }
                }
            }
            continue;
        };

        match cmd {
            MicCommand::Subscribe {
                id,
                tx,
                use_pre_roll,
                on_first_frame,
                on_error,
            } => {
                if stream.is_some() {
                    let sync_cb = {
                        let mut st = state.lock().unwrap();
                        st.add_subscriber(id, tx, use_pre_roll, true, on_first_frame)
                    };
                    if let Some(cb) = sync_cb {
                        cb();
                    }
                } else {
                    {
                        let mut st = state.lock().unwrap();
                        if mode == MicMode::OpenOnPress && st.subscribers.is_empty() {
                            st.pre_roll.drain_all();
                        }
                        st.add_subscriber(id, tx, use_pre_roll, false, on_first_frame);
                    }
                    current_gen = current_gen.wrapping_add(1);
                    match open_default_mic_stream(Arc::clone(&state), cmd_tx.clone(), current_gen) {
                        Ok(s) => {
                            stream = Some(s);
                            reconnect_attempt = 0;
                            reconnect_at = None;
                        }
                        Err(e) => {
                            state.lock().unwrap().remove_subscriber(id);
                            on_error(e);
                            if mode == MicMode::WarmPreRoll && reconnect_at.is_none() {
                                let delay = backoff_delay_ms(reconnect_attempt);
                                reconnect_attempt = reconnect_attempt.saturating_add(1);
                                reconnect_at = Some(Instant::now() + Duration::from_millis(delay));
                            }
                        }
                    }
                }
            }
            MicCommand::Unsubscribe { id } => {
                let empty = {
                    let mut st = state.lock().unwrap();
                    st.remove_subscriber(id);
                    let is_empty = st.subscribers.is_empty();
                    if mode == MicMode::OpenOnPress && is_empty {
                        st.pre_roll.drain_all();
                    }
                    is_empty
                };
                if mode == MicMode::OpenOnPress && empty {
                    // Drop stream only when no subscribers remain so Windows clears the mic indicator.
                    stream = None;
                    reconnect_at = None;
                    reconnect_attempt = 0;
                }
            }
            MicCommand::SetMode {
                mode: new_mode,
                pre_roll_ms: new_ms,
            } => {
                mode = new_mode;
                pre_roll_ms = new_ms;
                let has_subscribers = {
                    let mut st = state.lock().unwrap();
                    st.pre_roll.set_duration_ms(pre_roll_ms);
                    !st.subscribers.is_empty()
                };
                match mode {
                    MicMode::OpenOnPress => {
                        if !has_subscribers {
                            stream = None;
                            reconnect_at = None;
                            reconnect_attempt = 0;
                            state.lock().unwrap().pre_roll.drain_all();
                        }
                    }
                    MicMode::WarmPreRoll => {
                        if stream.is_none() {
                            current_gen = current_gen.wrapping_add(1);
                            match open_default_mic_stream(
                                Arc::clone(&state),
                                cmd_tx.clone(),
                                current_gen,
                            ) {
                                Ok(s) => {
                                    stream = Some(s);
                                    reconnect_attempt = 0;
                                    reconnect_at = None;
                                }
                                Err(e) => {
                                    let delay = backoff_delay_ms(reconnect_attempt);
                                    tracing::warn!(
                                        "failed to open warm mic stream ({e}); retrying in {delay} ms"
                                    );
                                    reconnect_attempt = reconnect_attempt.saturating_add(1);
                                    reconnect_at =
                                        Some(Instant::now() + Duration::from_millis(delay));
                                }
                            }
                        }
                    }
                }
            }
            MicCommand::StreamError { generation, error } => {
                if generation != current_gen {
                    continue;
                }
                stream = None;
                let should_reconnect =
                    mode == MicMode::WarmPreRoll || !state.lock().unwrap().subscribers.is_empty();
                if should_reconnect {
                    let delay = backoff_delay_ms(reconnect_attempt);
                    tracing::warn!(
                        "mic stream error ({error}); scheduling reconnect in {delay} ms"
                    );
                    reconnect_attempt = reconnect_attempt.saturating_add(1);
                    reconnect_at = Some(Instant::now() + Duration::from_millis(delay));
                } else {
                    tracing::warn!("mic stream error ({error}); stream idle");
                }
            }
            MicCommand::Shutdown => {
                state.lock().unwrap().subscribers.clear();
                drop(stream);
                break;
            }
        }
    }
}

fn open_default_mic_stream(
    state: Arc<Mutex<CaptureState>>,
    cmd_tx: Sender<MicCommand>,
    generation: u64,
) -> Result<Stream, String> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| "no default microphone input device found".to_string())?;
    let supported = device
        .default_input_config()
        .map_err(|e| format!("failed to query default mic config: {e}"))?;
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let in_rate = config.sample_rate.0;
    let channels = config.channels;
    tracing::info!(
        "opening mic input: {} Hz, {} ch, {:?}",
        in_rate,
        channels,
        sample_format
    );

    let err_fn = move |err: cpal::StreamError| {
        let _ = cmd_tx.send(MicCommand::StreamError {
            generation,
            error: err.to_string(),
        });
    };

    let stream = match sample_format {
        SampleFormat::F32 => {
            let mut resampler = MonoResampler::new(in_rate, TARGET_SAMPLE_RATE, channels);
            device.build_input_stream(
                &config,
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
                &config,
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
                &config,
                move |data: &[u16], _| {
                    let samples = resampler.push_u16(data);
                    dispatch_samples(&state, samples);
                },
                err_fn,
                None,
            )
        }
        other => return Err(format!("unsupported mic sample format: {other:?}")),
    }
    .map_err(|e| format!("failed to build mic stream: {e}"))?;

    stream
        .play()
        .map_err(|e| format!("failed to start mic stream: {e}"))?;
    Ok(stream)
}

fn dispatch_samples(state: &Arc<Mutex<CaptureState>>, samples: Vec<f32>) {
    if samples.is_empty() {
        return;
    }
    let ready_cbs: Vec<FirstFrameCb> = {
        let mut st = state.lock().unwrap();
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
            let mut st = state.lock().unwrap();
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
            );
            st.add_subscriber(
                SubscriberId(2),
                tx2,
                false,
                true,
                Box::new(move || {
                    c2_cl.fetch_add(1, Ordering::SeqCst);
                }),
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
            let mut st = state.lock().unwrap();
            st.add_subscriber(SubscriberId(1), tx1, false, true, Box::new(|| {}));
            st.add_subscriber(SubscriberId(2), tx2, false, true, Box::new(|| {}));
            st.add_subscriber(SubscriberId(3), tx3, false, true, Box::new(|| {}));
            st.remove_subscriber(SubscriberId(1));
        }
        // Drop receiver 2 to simulate dead channel.
        drop(rx2);

        dispatch_samples(&state, vec![1.0, 2.0]);
        assert!(rx1.try_recv().is_err());
        assert_eq!(rx3.try_recv().unwrap().samples_16k, vec![1.0, 2.0]);
        assert_eq!(state.lock().unwrap().subscribers.len(), 1);
        assert_eq!(state.lock().unwrap().subscribers[0].id, SubscriberId(3));
    }

    #[test]
    fn pre_roll_stays_populated_while_non_pre_roll_subscriber_is_active() {
        let state = Arc::new(Mutex::new(CaptureState::new(100)));
        let (meeting_tx, meeting_rx) = mpsc::channel();

        {
            let mut st = state.lock().unwrap();
            let cb = st.add_subscriber(SubscriberId(1), meeting_tx, false, true, Box::new(|| {}));
            assert!(cb.is_none());
        }

        dispatch_samples(&state, vec![0.25, 0.5, 0.75]);
        assert_eq!(meeting_rx.try_recv().unwrap().samples_16k, vec![0.25, 0.5, 0.75]);
        assert_eq!(state.lock().unwrap().pre_roll.len(), 3);

        // Now attach a dictation subscriber with use_pre_roll = true while warm.
        let (dict_tx, dict_rx) = mpsc::channel();
        let fired = Arc::new(AtomicUsize::new(0));
        let fired_cl = Arc::clone(&fired);
        let sync_cb = state.lock().unwrap().add_subscriber(
            SubscriberId(2),
            dict_tx,
            true,
            true,
            Box::new(move || {
                fired_cl.fetch_add(1, Ordering::SeqCst);
            }),
        );
        sync_cb.expect("expected sync first-frame cb for warm pre-roll")();
        assert_eq!(fired.load(Ordering::SeqCst), 1);
        assert_eq!(dict_rx.try_recv().unwrap().samples_16k, vec![0.25, 0.5, 0.75]);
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
