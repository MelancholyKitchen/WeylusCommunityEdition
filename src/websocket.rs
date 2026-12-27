use fastwebsockets::{FragmentCollectorRead, Frame, OpCode, WebSocket, WebSocketError};
use hyper::upgrade::Upgraded;
use hyper_util::rt::TokioIo;
use std::convert::Infallible;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{spawn, JoinHandle};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::channel;
use tracing::{error, info, trace, warn};

use crate::capturable::{get_capturables, Capturable, Recorder};
use crate::input::device::{InputDevice, InputDeviceType};
use crate::protocol::{
    ClientConfiguration, KeyboardEvent, MessageInbound, MessageOutbound, PointerEvent,
    WeylusReceiver, WeylusSender, WheelEvent,
};

use crate::cerror::CErrorCode;
use crate::video::{EncoderOptions, VideoEncoder};

#[derive(Clone)]
struct VideoConfig {
    capturable: Box<dyn Capturable>,
    capture_cursor: bool,
    max_width: usize,
    max_height: usize,
    frame_rate: f64,
    bitrate_kbps: u32,
    codec_family: u32,
}

fn codec_family_id(name: &str) -> u32 {
    match name {
        "hevc" | "h265" => 1,
        "vp9" => 2,
        "av1" => 3,
        _ => 0,
    }
}

enum VideoCommands {
    Start(VideoConfig),
    Pause,
    Resume,
    Restart,
}

// Desktop Duplication on some drivers (and virtual display adapters) only permits one active
// duplication per output at a time. The most recently configured client owns screen capture; older
// clients release their recorder and pause streaming instead of fighting over DuplicateOutput.
static NEXT_VIDEO_SESSION_ID: AtomicUsize = AtomicUsize::new(1);
static ACTIVE_VIDEO_SESSION_ID: AtomicUsize = AtomicUsize::new(0);

fn send_message<S>(sender: &mut S, message: MessageOutbound)
where
    S: WeylusSender,
{
    if let Err(err) = sender.send_message(message) {
        warn!("Failed to send message to client: {err}");
    }
}

pub struct WeylusClientHandler<S, R, FnUInput> {
    sender: S,
    receiver: Option<R>,
    video_sender: mpsc::Sender<VideoCommands>,
    input_device: Option<Box<dyn InputDevice>>,
    capturables: Vec<Box<dyn Capturable>>,
    on_uinput_inaccessible: FnUInput,
    config: WeylusClientConfig,
    #[cfg(target_os = "linux")]
    capture_cursor: bool,
    client_name: Option<String>,
    video_thread: JoinHandle<()>,
    video_session_id: usize,
    pointer_event_count: u64,
}

#[derive(Clone, Copy)]
pub struct WeylusClientConfig {
    pub encoder_options: EncoderOptions,
    #[cfg(target_os = "linux")]
    pub wayland_support: bool,
    pub no_gui: bool,
}

impl<S, R, FnUInput> WeylusClientHandler<S, R, FnUInput> {
    pub fn new(
        sender: S,
        receiver: R,
        on_uinput_inaccessible: FnUInput,
        config: WeylusClientConfig,
    ) -> Self
    where
        R: WeylusReceiver,
        S: WeylusSender + Clone + Send + Sync + 'static,
    {
        let (video_sender, video_receiver) = mpsc::channel::<VideoCommands>();
        let video_session_id = NEXT_VIDEO_SESSION_ID.fetch_add(1, Ordering::Relaxed);
        let video_thread = {
            let sender = sender.clone();
            // offload creating the videostream to another thread to avoid blocking the thread that
            // is receiving messages from the websocket
            spawn(move || handle_video(video_receiver, sender, config.encoder_options, video_session_id))
        };

        Self {
            sender,
            receiver: Some(receiver),
            video_sender,
            input_device: None,
            capturables: vec![],
            on_uinput_inaccessible,
            config,
            #[cfg(target_os = "linux")]
            capture_cursor: false,
            client_name: None,
            video_thread,
            video_session_id,
            pointer_event_count: 0,
        }
    }

    pub fn run(mut self)
    where
        R: WeylusReceiver,
        S: WeylusSender + Clone + Send + Sync + 'static,
        FnUInput: Fn(),
    {
        for message in self.receiver.take().unwrap() {
            match message {
                Ok(message) => {
                    trace!("Received message: {message:?}");
                    match message {
                        MessageInbound::PointerEvent(event) => self.process_pointer_event(&event),
                        MessageInbound::WheelEvent(event) => self.process_wheel_event(&event),
                        MessageInbound::KeyboardEvent(event) => self.process_keyboard_event(&event),
                        MessageInbound::GetCapturableList => self.send_capturable_list(),
                        MessageInbound::Config(config) => self.update_config(config),
                        MessageInbound::PauseVideo => {
                            self.video_sender.send(VideoCommands::Pause).unwrap()
                        }
                        MessageInbound::ResumeVideo => {
                            self.video_sender.send(VideoCommands::Resume).unwrap()
                        }
                        MessageInbound::RestartVideo => {
                            self.video_sender.send(VideoCommands::Restart).unwrap()
                        }
                        MessageInbound::ClientLog(msg) => {
                            info!(client_session = self.video_session_id, "Browser diag: {}", msg);
                        }
                        MessageInbound::ChooseCustomInputAreas => {
                            let (sender, receiver) = std::sync::mpsc::channel();
                            crate::gui::get_input_area(self.config.no_gui, sender);
                            let mut sender = self.sender.clone();
                            spawn(move || {
                                while let Ok(areas) = receiver.recv() {
                                    send_message(
                                        &mut sender,
                                        MessageOutbound::CustomInputAreas(areas),
                                    );
                                }
                            });
                        }
                    }
                }
                Err(err) => {
                    warn!("Failed to read message {err}!");
                    self.send_message(MessageOutbound::Error(
                        "Failed to read message!".to_string(),
                    ));
                }
            }
        }

        drop(self.video_sender);
        if let Err(err) = self.video_thread.join() {
            warn!("Failed to join video thread: {err:?}");
        }
    }

    fn send_message(&mut self, message: MessageOutbound)
    where
        S: WeylusSender,
    {
        send_message(&mut self.sender, message)
    }

    fn process_wheel_event(&mut self, event: &WheelEvent) {
        match &mut self.input_device {
            Some(i) => i.send_wheel_event(event),
            None => warn!("Input device is not initalized, can not process WheelEvent!"),
        }
    }

    fn process_pointer_event(&mut self, event: &PointerEvent) {
        self.pointer_event_count += 1;
        let n = self.pointer_event_count;
        if matches!(event.event_type, crate::protocol::PointerEventType::DOWN | crate::protocol::PointerEventType::UP | crate::protocol::PointerEventType::CANCEL)
            || n <= 5
            || n % 60 == 0
        {
            trace!(
                "PointerIn n={} kind={:?} ty={:?} id={} xy=({:.3},{:.3}) pressure={:.4} tilt=({},{}) btn={:?} btns={:?}",
                n, event.event_type, event.pointer_type, event.pointer_id, event.x, event.y,
                event.pressure, event.tilt_x, event.tilt_y, event.button, event.buttons
            );
        }
        if self.input_device.is_some() {
            self.input_device
                .as_mut()
                .unwrap()
                .send_pointer_event(event)
        } else {
            warn!("Input device is not initalized, can not process PointerEvent!");
        }
    }

    fn process_keyboard_event(&mut self, event: &KeyboardEvent) {
        if self.input_device.is_some() {
            self.input_device
                .as_mut()
                .unwrap()
                .send_keyboard_event(event)
        } else {
            warn!("Input device is not initalized, can not process KeyboardEvent!");
        }
    }

    fn send_capturable_list(&mut self)
    where
        S: WeylusSender,
    {
        let mut windows = Vec::<String>::new();
        self.capturables = get_capturables(
            #[cfg(target_os = "linux")]
            self.config.wayland_support,
            #[cfg(target_os = "linux")]
            self.capture_cursor,
        );
        self.capturables.iter().for_each(|c| {
            windows.push(c.name());
        });
        self.send_message(MessageOutbound::CapturableList(windows));
    }

    fn update_config(&mut self, config: ClientConfiguration)
    where
        S: WeylusSender,
        FnUInput: Fn(),
    {
        let client_name_changed = if self.client_name != config.client_name {
            self.client_name = config.client_name;
            true
        } else {
            false
        };
        if config.capturable_id < self.capturables.len() {
            let capturable = self.capturables[config.capturable_id].clone();

            #[cfg(target_os = "linux")]
            {
                self.capture_cursor = config.capture_cursor;
            }

            #[cfg(target_os = "linux")]
            if config.uinput_support {
                if self.input_device.as_ref().map_or(true, |d| {
                    client_name_changed || d.device_type() != InputDeviceType::UInputDevice
                }) {
                    let device = crate::input::uinput_device::UInputDevice::new(
                        capturable.clone(),
                        &self.client_name,
                    );
                    match device {
                        Ok(d) => self.input_device = Some(Box::new(d)),
                        Err(e) => {
                            error!("Failed to create uinput device: {}", e);
                            if let CErrorCode::UInputNotAccessible = e.to_enum() {
                                (self.on_uinput_inaccessible)();
                            }
                            self.send_message(MessageOutbound::ConfigError(
                                "Failed to create uinput device!".to_string(),
                            ));
                            return;
                        }
                    }
                } else if let Some(d) = self.input_device.as_mut() {
                    d.set_capturable(capturable.clone());
                }
            } else if self.input_device.as_ref().map_or(true, |d| {
                d.device_type() != InputDeviceType::AutoPilotDevice
            }) {
                self.input_device = Some(Box::new(
                    crate::input::autopilot_device::AutoPilotDevice::new(capturable.clone()),
                ));
            } else if let Some(d) = self.input_device.as_mut() {
                d.set_capturable(capturable.clone());
            }

            #[cfg(target_os = "macos")]
            if self.input_device.is_none() {
                self.input_device = Some(Box::new(
                    crate::input::autopilot_device::AutoPilotDevice::new(capturable.clone()),
                ));
            } else {
                self.input_device
                    .as_mut()
                    .map(|d| d.set_capturable(capturable.clone()));
            }
            #[cfg(target_os = "windows")]
            if self.input_device.is_none() {
                self.input_device = Some(Box::new(
                    crate::input::autopilot_device_win::WindowsInput::new(capturable.clone()),
                ));
            } else {
                self.input_device
                    .as_mut()
                    .map(|d| d.set_capturable(capturable.clone()));
            }

            ACTIVE_VIDEO_SESSION_ID.store(self.video_session_id, Ordering::Relaxed);
            self.video_sender
                .send(VideoCommands::Start(VideoConfig {
                    capturable,
                    capture_cursor: config.capture_cursor,
                    max_width: config.max_width,
                    max_height: config.max_height,
                    frame_rate: config.frame_rate,
                    bitrate_kbps: config.bitrate_kbps,
                    codec_family: codec_family_id(&config.codec_family),
                }))
                .unwrap();
        } else {
            error!("Got invalid id for capturable: {}", config.capturable_id);
            self.send_message(MessageOutbound::ConfigError(
                "Invalid id for capturable!".to_string(),
            ));
        }
    }
}

#[cfg(target_os = "windows")]
fn is_capture_timeout(err: &(dyn std::error::Error + 'static)) -> bool {
    crate::capturable::win_dxgi::is_dxgi_timeout_error(err)
}

#[cfg(not(target_os = "windows"))]
fn is_capture_timeout(_err: &(dyn std::error::Error + 'static)) -> bool {
    false
}

fn frame_interval(rate: f64) -> Duration {
    if !rate.is_finite() || rate <= 0.0 {
        Duration::from_secs(3600)
    } else {
        Duration::from_secs_f64(1.0 / rate).clamp(Duration::from_millis(1), Duration::from_secs(3600))
    }
}

fn advance_deadline(next: &mut Instant, interval: Duration) {
    if interval >= Duration::from_secs(3600) {
        *next = Instant::now() + interval;
        return;
    }
    let now = Instant::now();
    if *next <= now {
        let mut steps = 0u32;
        while *next <= now && steps < 8 {
            *next += interval;
            steps += 1;
        }
        if *next <= now {
            *next = now + interval;
        }
    }
}

fn handle_video<S: WeylusSender + Clone + 'static>(
    receiver: mpsc::Receiver<VideoCommands>,
    mut sender: S,
    encoder_options: EncoderOptions,
    video_session_id: usize,
) {
    const EFFECTIVE_INFINITY: Duration = Duration::from_secs(3600 * 24 * 365 * 200);
    const MAX_PENDING_VIDEO_MESSAGES: usize = 3;

    let mut recorder: Option<Box<dyn Recorder>> = None;
    let mut video_encoder: Option<Box<VideoEncoder>> = None;
    let mut active_config: Option<VideoConfig> = None;
    let mut next_capture_retry = Instant::now();
    let mut consecutive_capture_errors = 0u32;

    let mut max_width = 1920;
    let mut max_height = 1080;
    let mut bitrate_kbps = 0u32;
    let mut codec_family = 0u32;
    let mut last_encoded_params: (u32, u32) = (u32::MAX, u32::MAX);
    let mut frame_duration = frame_interval(30.0);
    let mut next_frame_at = Instant::now();
    let mut paused = false;

    loop {
        let wait_timeout = if paused {
            EFFECTIVE_INFINITY
        } else {
            next_frame_at.saturating_duration_since(Instant::now())
        };

        match receiver.recv_timeout(wait_timeout) {
            Ok(VideoCommands::Start(config)) => {
                if ACTIVE_VIDEO_SESSION_ID.load(Ordering::Relaxed) != video_session_id {
                    trace!("Ignoring stale Start for non-owner video session {}", video_session_id);
                    continue;
                }
                let same_source_reuse = recorder.is_some()
                    && !cfg!(target_os = "linux")
                    && active_config
                        .as_ref()
                        .map(|old| {
                            old.capturable.name() == config.capturable.name()
                                && old.capture_cursor == config.capture_cursor
                        })
                        .unwrap_or(false);
                max_width = config.max_width.max(2);
                max_height = config.max_height.max(2);
                bitrate_kbps = config.bitrate_kbps;
                codec_family = config.codec_family;
                frame_duration = frame_interval(config.frame_rate);
                next_frame_at = Instant::now() + frame_duration;

                if same_source_reuse {
                    // Reuse existing DXGI duplication when only scaling/frame rate changed.
                    active_config = Some(config);
                    send_message(&mut sender, MessageOutbound::ConfigOk);
                    continue;
                }

                // Drop old recorder before creating a new one (required by PipeWire and DXGI).
                recorder = None;
                video_encoder = None;
                // Give any previous owner's video thread a tick to release its DXGI duplication.
                std::thread::sleep(Duration::from_millis(80));
                active_config = Some(config.clone());

                match config.capturable.recorder(config.capture_cursor) {
                    Ok(r) => {
                        recorder = Some(r);
                        consecutive_capture_errors = 0;
                        send_message(&mut sender, MessageOutbound::ConfigOk);
                    }
                    Err(err) => {
                        warn!("Failed to init screen cast (will retry automatically): {}", err);
                        next_capture_retry = Instant::now() + Duration::from_millis(1000);
                        send_message(
                            &mut sender,
                            MessageOutbound::Error(
                                "Failed to init screen cast; retrying in background.".into(),
                            ),
                        );
                    }
                }
            }
            Ok(VideoCommands::Pause) => {
                paused = true;
            }
            Ok(VideoCommands::Resume) => {
                paused = false;
                next_frame_at = Instant::now();
            }
            Ok(VideoCommands::Restart) => {
                video_encoder = None;
            }
            Err(RecvTimeoutError::Timeout) => {
                if paused {
                    continue;
                }
                if ACTIVE_VIDEO_SESSION_ID.load(Ordering::Relaxed) != video_session_id {
                    if recorder.is_some() || video_encoder.is_some() {
                        trace!("Video session {} yielding capture ownership", video_session_id);
                    }
                    recorder = None;
                    video_encoder = None;
                    active_config = None;
                    continue;
                }
                advance_deadline(&mut next_frame_at, frame_duration);
                if frame_duration >= Duration::from_secs(3600) {
                    continue;
                }

                // Congestion control before encoding: drop source frames, never encoded P-frames,
                // so the H.264 reference chain stays intact while latency does not accumulate.
                if sender.pending_video_messages() > MAX_PENDING_VIDEO_MESSAGES {
                    trace!(
                        "Skipping source frame due to network backlog ({} pending)",
                        sender.pending_video_messages()
                    );
                    continue;
                }

                if recorder.is_none() {
                    if let Some(cfg) = active_config.clone() {
                        if Instant::now() >= next_capture_retry {
                            match cfg.capturable.recorder(cfg.capture_cursor) {
                                Ok(r) => {
                                    recorder = Some(r);
                                    consecutive_capture_errors = 0;
                                    send_message(&mut sender, MessageOutbound::ConfigOk);
                                }
                                Err(err) => {
                                    next_capture_retry =
                                        Instant::now() + Duration::from_millis(2000);
                                    warn!("Retrying screen cast init failed: {}", err);
                                }
                            }
                        }
                    }
                    continue;
                }

                let pixel_data = match recorder.as_mut().unwrap().capture() {
                    Ok(data) => {
                        consecutive_capture_errors = 0;
                        data
                    }
                    Err(err) => {
                        if is_capture_timeout(err.as_ref()) {
                            trace!("Capture timeout (idle screen): {}", err);
                        } else {
                            consecutive_capture_errors += 1;
                            if consecutive_capture_errors <= 3 || consecutive_capture_errors % 30 == 0
                            {
                                warn!("Error capturing screen: {}", err);
                            }
                            if consecutive_capture_errors >= 8 {
                                warn!("Resetting capture recorder after repeated errors");
                                recorder = None;
                                consecutive_capture_errors = 0;
                                next_capture_retry = Instant::now() + Duration::from_millis(500);
                            }
                        }
                        continue;
                    }
                };
                let (width_in, height_in) = pixel_data.size();
                if width_in == 0 || height_in == 0 {
                    continue;
                }
                let scale =
                    (max_width as f64 / width_in as f64).min(max_height as f64 / height_in as f64);
                // limit video to 4K
                let scale_max = (3840.0 / width_in as f64).min(2160.0 / height_in as f64);
                let scale = scale.min(scale_max).min(1.0);
                let mut width_out = width_in;
                let mut height_out = height_in;
                if scale < 1.0 {
                    width_out = ((width_out as f64 * scale) as usize) & !1;
                    height_out = ((height_out as f64 * scale) as usize) & !1;
                }

                if video_encoder.is_none()
                    || !video_encoder
                        .as_ref()
                        .unwrap()
                        .check_size(width_in, height_in, width_out, height_out)
                    || last_encoded_params != (bitrate_kbps, codec_family)
                {
                    send_message(&mut sender, MessageOutbound::NewVideo);
                    let mut sender = sender.clone();
                    let res = VideoEncoder::new(
                        width_in,
                        height_in,
                        width_out,
                        height_out,
                        move |data| {
                            if let Err(err) = sender.send_video(data) {
                                warn!("Failed to send video frame: {err}!");
                            }
                        },
                        encoder_options,
                        bitrate_kbps,
                        codec_family,
                    );
                    match res {
                        Ok(r) => {
                            last_encoded_params = (bitrate_kbps, codec_family);
                            video_encoder = Some(r);
                        }
                        Err(e) => {
                            warn!("Failed to create video encoder: {}", e);
                            video_encoder = None;
                            continue;
                        }
                    };
                }
                let video_encoder = video_encoder.as_mut().unwrap();
                video_encoder.encode(pixel_data);
            }
            // stop thread once the channel is closed
            Err(RecvTimeoutError::Disconnected) => return,
        };
    }
}

pub struct WsWeylusReceiver {
    recv: tokio::sync::mpsc::Receiver<MessageInbound>,
}

impl Iterator for WsWeylusReceiver {
    type Item = Result<MessageInbound, Infallible>;

    fn next(&mut self) -> Option<Self::Item> {
        self.recv.blocking_recv().map(Ok)
    }
}

impl WeylusReceiver for WsWeylusReceiver {
    type Error = Infallible;
}

pub enum WsMessage {
    Frame(Frame<'static>),
    Video(Vec<u8>),
    MessageOutbound(MessageOutbound),
}

unsafe impl Send for WsMessage {}

#[derive(Clone)]
pub struct WsWeylusSender {
    sender: tokio::sync::mpsc::Sender<WsMessage>,
    pending_video: Arc<AtomicUsize>,
}

impl WeylusSender for WsWeylusSender {
    type Error = tokio::sync::mpsc::error::SendError<WsMessage>;

    fn send_message(&mut self, message: MessageOutbound) -> Result<(), Self::Error> {
        self.sender
            .blocking_send(WsMessage::MessageOutbound(message))
    }

    fn send_video(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        self.pending_video.fetch_add(1, Ordering::Relaxed);
        match self.sender.blocking_send(WsMessage::Video(bytes.to_vec())) {
            Ok(()) => Ok(()),
            Err(err) => {
                self.pending_video.fetch_sub(1, Ordering::Relaxed);
                Err(err)
            }
        }
    }

    fn pending_video_messages(&self) -> usize {
        self.pending_video.load(Ordering::Relaxed)
    }
}

pub fn weylus_websocket_channel(
    websocket: WebSocket<TokioIo<Upgraded>>,
    semaphore_shutdown: Arc<tokio::sync::Semaphore>,
) -> (WsWeylusSender, WsWeylusReceiver) {
    let (rx, mut tx) = websocket.split(|ws| tokio::io::split(ws));

    let mut rx = FragmentCollectorRead::new(rx);

    let (sender_inbound, receiver_inbound) = channel::<MessageInbound>(32);
    let (sender_outbound, mut receiver_outbound) = channel::<WsMessage>(32);
    let pending_video = Arc::new(AtomicUsize::new(0));
    let pending_video_writer = pending_video.clone();

    {
        let sender_outbound = sender_outbound.clone();
        tokio::spawn(async move {
            let mut send_fn = |frame| async {
                if let Err(err) = sender_outbound.send(WsMessage::Frame(frame)).await {
                    warn!("Failed to send websocket frame while receiving fragmented frame: {err}.")
                };
                Ok(())
            };

            loop {
                let fut = rx.read_frame::<_, WebSocketError>(&mut send_fn);

                let frame = tokio::select! {
                    _ = semaphore_shutdown.acquire() => break,
                    frame = fut => match frame {
                        Ok(frame) => frame,
                        Err(err) => {
                            warn!("Invalid websocket frame: {err}.");
                            break;
                        },
                    },
                };
                match frame.opcode {
                    OpCode::Close => break,
                    OpCode::Text => match serde_json::from_slice(&frame.payload) {
                        Ok(msg) => {
                            if let Err(err) = sender_inbound.send(msg).await {
                                warn!("Failed to forward inbound message to WeylusClientHandler: {err}.");
                            }
                        }
                        Err(err) => warn!("Failed to parse message: {err}"),
                    },
                    _ => {}
                }
            }
        });
    }

    tokio::spawn(async move {
        loop {
            let msg = if let Some(msg) = receiver_outbound.recv().await {
                msg
            } else {
                break;
            };

            match msg {
                WsMessage::Frame(frame) => {
                    if let Err(err) = tx.write_frame(frame).await {
                        if let WebSocketError::ConnectionClosed = err {
                            break;
                        }
                        warn!("Failed to send frame: {err}");
                    }
                }
                WsMessage::Video(data) => {
                    let write_result = tx.write_frame(Frame::binary(data.into())).await;
                    pending_video_writer.fetch_sub(1, Ordering::Relaxed);
                    if let Err(err) = write_result {
                        if let WebSocketError::ConnectionClosed = err {
                            break;
                        }
                        warn!("Failed to send video frame: {err}");
                    }
                }
                WsMessage::MessageOutbound(msg) => {
                    let json_string = serde_json::to_string(&msg).unwrap();
                    let data = json_string.as_bytes();
                    if let Err(err) = tx.write_frame(Frame::text(data.into())).await {
                        if let WebSocketError::ConnectionClosed = err {
                            break;
                        }
                        warn!("Failed to send outbound message: {err}");
                    }
                }
            }
        }
    });

    (
        WsWeylusSender {
            sender: sender_outbound,
            pending_video,
        },
        WsWeylusReceiver {
            recv: receiver_inbound,
        },
    )
}
