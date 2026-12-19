//! Microphone enumeration and a background input-level monitor.
//!
//! Device identifiers are the exact trimmed device names reported by cpal's
//! `Device::description().name()`, matching DeskDive's `DESKDIVE_INPUT_DEVICE`
//! contract. The UI never opens an audio device on its own thread: a monitor
//! worker owns the stream and reports levels/errors over an mpsc channel.

use std::collections::BTreeSet;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SampleFormat, Stream};

/// RMS floor: `20 * log10(1e-6) == -120` dBFS.
pub const FLOOR_DBFS: f32 = -120.0;
const RMS_FLOOR_LINEAR: f32 = 1e-6;

/// Below this peak level the input is treated as silent (muted or no signal).
pub const NO_SIGNAL_PEAK_DBFS: f32 = -60.0;
/// RMS at or above this level is considered a healthy speaking level.
pub const GOOD_RMS_DBFS: f32 = -35.0;
/// Peak at or above this level is treated as clipping (near full scale).
pub const CLIPPING_PEAK_DBFS: f32 = -1.0;
/// Lower bound of the visual meter bar (RMS in dBFS).
pub const METER_MIN_DBFS: f32 = -60.0;

const MONITOR_WAIT: Duration = Duration::from_millis(15);

/// Qualitative interpretation of a measured input level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LevelStatus {
    NoSignal,
    Quiet,
    Good,
    Clipping,
}

impl LevelStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::NoSignal => "No signal",
            Self::Quiet => "Quiet",
            Self::Good => "Good",
            Self::Clipping => "Clipping",
        }
    }
}

/// One level measurement computed from a single audio callback buffer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputLevel {
    pub rms_dbfs: f32,
    pub peak_dbfs: f32,
}

impl InputLevel {
    /// Compute the level for interleaved mono or multi-channel samples.
    ///
    /// Channels are mixed down to mono by averaging each frame, then RMS and
    /// peak are converted to dBFS. Non-finite samples are ignored.
    pub fn from_interleaved(samples: &[f32], channels: usize) -> Option<Self> {
        if channels == 0 {
            return None;
        }
        let mut accumulator = LevelAccumulator::new();
        for frame in samples.chunks_exact(channels) {
            let mono = frame.iter().copied().sum::<f32>() / channels as f32;
            accumulator.push(mono);
        }
        accumulator.finish()
    }

    pub fn status(&self) -> LevelStatus {
        if self.peak_dbfs < NO_SIGNAL_PEAK_DBFS {
            LevelStatus::NoSignal
        } else if self.peak_dbfs >= CLIPPING_PEAK_DBFS {
            LevelStatus::Clipping
        } else if self.rms_dbfs >= GOOD_RMS_DBFS {
            LevelStatus::Good
        } else {
            LevelStatus::Quiet
        }
    }

    /// Fraction of the visual meter bar (RMS mapped from -60..=0 dBFS).
    pub fn meter_fraction(&self) -> f32 {
        ((self.rms_dbfs.max(METER_MIN_DBFS) - METER_MIN_DBFS) / -METER_MIN_DBFS).clamp(0.0, 1.0)
    }
}

struct LevelAccumulator {
    sum_squares: f64,
    peak: f32,
    frames: u64,
}

impl LevelAccumulator {
    fn new() -> Self {
        Self {
            sum_squares: 0.0,
            peak: 0.0,
            frames: 0,
        }
    }

    fn push(&mut self, mono: f32) {
        if !mono.is_finite() {
            return;
        }
        let sample = f64::from(mono);
        self.sum_squares += sample * sample;
        self.peak = self.peak.max(mono.abs());
        self.frames += 1;
    }

    fn finish(&self) -> Option<InputLevel> {
        if self.frames == 0 {
            return None;
        }
        let rms = (self.sum_squares / self.frames as f64).sqrt() as f32;
        Some(InputLevel {
            rms_dbfs: amplitude_to_dbfs(rms),
            peak_dbfs: amplitude_to_dbfs(self.peak),
        })
    }
}

fn amplitude_to_dbfs(amplitude: f32) -> f32 {
    let floored = amplitude.abs().max(RMS_FLOOR_LINEAR);
    20.0 * floored.log10()
}

/// Input devices reported by cpal, plus the resolved system default name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceCatalog {
    pub default_device: Option<String>,
    pub devices: Vec<String>,
}

/// Enumerate input devices without touching any stream.
pub fn enumerate_input_devices() -> Result<DeviceCatalog, String> {
    let host = cpal::default_host();
    let default_device = host
        .default_input_device()
        .and_then(|device| device.description().ok())
        .map(|description| description.name().trim().to_owned())
        .filter(|name| !name.is_empty());
    let input_devices = host
        .input_devices()
        .map_err(|error| format!("Could not enumerate input devices: {error}"))?;
    let devices = dedupe_input_device_names(input_devices.filter_map(|device| {
        device
            .description()
            .ok()
            .map(|description| description.name().trim().to_owned())
    }));
    Ok(DeviceCatalog {
        default_device,
        devices,
    })
}

/// Trim names, drop empty ones, and de-duplicate case-insensitively (first
/// spelling wins), mirroring DeskDive's trimmed case-insensitive matching.
pub fn dedupe_input_device_names(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut devices = Vec::new();
    for name in names {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_lowercase()) {
            devices.push(trimmed.to_owned());
        }
    }
    devices
}

/// Index of the device whose trimmed, case-insensitive name equals `requested`.
/// Mirrors DeskDive's `DESKDIVE_INPUT_DEVICE` lookup.
pub fn matching_device_index<'a>(
    requested: &str,
    names: impl IntoIterator<Item = &'a str>,
) -> Option<usize> {
    let requested = requested.trim().to_lowercase();
    if requested.is_empty() {
        return None;
    }
    names
        .into_iter()
        .position(|name| name.trim().to_lowercase() == requested)
}

/// Label for the first selector entry, showing the resolved default device.
pub fn system_default_label(default_device: Option<&str>) -> String {
    match default_device
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        Some(name) => format!("System default — {name}"),
        None => "System default".to_owned(),
    }
}

/// True when a saved named device is present in the enumerated list.
pub fn input_device_available(selected: &str, devices: &[String]) -> bool {
    matching_device_index(selected, devices.iter().map(String::as_str)).is_some()
}

enum AudioSignal {
    Level(InputLevel),
    Error(String),
}

enum MonitorCommand {
    Start {
        generation: u64,
        device: Option<String>,
    },
    Stop,
    Shutdown,
}

/// Events emitted by the background monitor worker.
#[derive(Clone, Debug, PartialEq)]
pub enum MonitorEvent {
    Started {
        generation: u64,
        resolved_device: String,
    },
    Level {
        generation: u64,
        level: InputLevel,
    },
    Failed {
        generation: u64,
        message: String,
    },
    Stopped {
        generation: u64,
    },
}

/// Handle to the background microphone monitor worker.
pub struct Monitor {
    commands: Sender<MonitorCommand>,
    events: Receiver<MonitorEvent>,
    worker: Option<JoinHandle<()>>,
}

impl Monitor {
    pub fn new() -> Self {
        let (command_tx, command_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || monitor_worker(command_rx, event_tx));
        Self {
            commands: command_tx,
            events: event_rx,
            worker: Some(worker),
        }
    }

    pub fn start(&self, generation: u64, device: Option<String>) -> Result<(), String> {
        self.commands
            .send(MonitorCommand::Start { generation, device })
            .map_err(|_| "Microphone monitor worker is unavailable.".to_owned())
    }

    pub fn stop(&self) -> Result<(), String> {
        self.commands
            .send(MonitorCommand::Stop)
            .map_err(|_| "Microphone monitor worker is unavailable.".to_owned())
    }

    pub fn try_recv(&self) -> Result<MonitorEvent, TryRecvError> {
        self.events.try_recv()
    }

    /// Stop any active stream and join the worker. Safe to call more than once.
    pub fn shutdown(&mut self) {
        let _ = self.commands.send(MonitorCommand::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct ActiveStream {
    _stream: Stream,
    audio_rx: Receiver<AudioSignal>,
    generation: u64,
}

fn monitor_worker(commands: Receiver<MonitorCommand>, events: Sender<MonitorEvent>) {
    let mut active: Option<ActiveStream> = None;
    loop {
        let command = if active.is_some() {
            match commands.try_recv() {
                Ok(command) => Some(command),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => break,
            }
        } else {
            match commands.recv() {
                Ok(command) => Some(command),
                Err(_) => break,
            }
        };

        if let Some(command) = command {
            match command {
                MonitorCommand::Start { generation, device } => {
                    if let Some(previous) = active.take() {
                        let previous_generation = previous.generation;
                        drop(previous);
                        let _ = events.send(MonitorEvent::Stopped {
                            generation: previous_generation,
                        });
                    }
                    let (signal_tx, signal_rx) = mpsc::channel();
                    match open_input_stream(device.as_deref(), signal_tx) {
                        Ok((stream, resolved_device)) => {
                            let _ = events.send(MonitorEvent::Started {
                                generation,
                                resolved_device,
                            });
                            active = Some(ActiveStream {
                                _stream: stream,
                                audio_rx: signal_rx,
                                generation,
                            });
                        }
                        Err(message) => {
                            let _ = events.send(MonitorEvent::Failed {
                                generation,
                                message,
                            });
                        }
                    }
                }
                MonitorCommand::Stop => {
                    if let Some(previous) = active.take() {
                        let generation = previous.generation;
                        drop(previous);
                        let _ = events.send(MonitorEvent::Stopped { generation });
                    }
                }
                MonitorCommand::Shutdown => {
                    drop(active.take());
                    break;
                }
            }
            continue;
        }

        let received = active.as_ref().map(|active| {
            (
                active.generation,
                active.audio_rx.recv_timeout(MONITOR_WAIT),
            )
        });
        let Some((generation, result)) = received else {
            continue;
        };
        match result {
            Ok(AudioSignal::Level(level)) => {
                let _ = events.send(MonitorEvent::Level { generation, level });
            }
            Ok(AudioSignal::Error(message)) => {
                let _ = events.send(MonitorEvent::Failed {
                    generation,
                    message,
                });
                active = None;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                let _ = events.send(MonitorEvent::Failed {
                    generation,
                    message: "Audio input stream stopped unexpectedly.".to_owned(),
                });
                active = None;
            }
        }
    }
}

macro_rules! build_monitor_stream {
    ($sample:ty, $device:expr, $config:expr, $channels:expr, $signal_tx:expr) => {{
        let tx = $signal_tx;
        let error_tx = tx.clone();
        let error_callback = move |error: cpal::Error| {
            if error.kind() == cpal::ErrorKind::Xrun {
                return;
            }
            let _ = error_tx.send(AudioSignal::Error(format!("Input stream error: {error}")));
        };
        let channels = $channels;
        $device
            .build_input_stream::<$sample, _, _>(
                $config,
                move |data: &[$sample], _: &cpal::InputCallbackInfo| {
                    let mut accumulator = LevelAccumulator::new();
                    if channels > 0 {
                        for frame in data.chunks_exact(channels) {
                            let mut mono = 0.0f32;
                            for &sample in frame {
                                mono += f32::from_sample(sample);
                            }
                            accumulator.push(mono / channels as f32);
                        }
                    }
                    if let Some(level) = accumulator.finish() {
                        let _ = tx.send(AudioSignal::Level(level));
                    }
                },
                error_callback,
                None,
            )
            .map_err(|error| error.to_string())
    }};
}

fn open_input_stream(
    device_name: Option<&str>,
    signal_tx: Sender<AudioSignal>,
) -> Result<(Stream, String), String> {
    let host = cpal::default_host();
    let (device, resolved_name) = match device_name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(requested) => select_input_device(&host, requested)?,
        None => {
            let device = host.default_input_device().ok_or_else(|| {
                "No default input device is available. Connect or enable a microphone in the OS, then press Refresh."
                    .to_owned()
            })?;
            let name = device
                .description()
                .ok()
                .map(|description| description.name().trim().to_owned())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "system default input".to_owned());
            (device, name)
        }
    };

    let supported = device
        .default_input_config()
        .map_err(|error| format!("Could not open input device '{resolved_name}': {error}"))?;
    let sample_format = supported.sample_format();
    let config = supported.config();
    let channels = usize::from(config.channels);

    let stream = match sample_format {
        SampleFormat::F32 => build_monitor_stream!(f32, &device, config, channels, signal_tx),
        SampleFormat::F64 => build_monitor_stream!(f64, &device, config, channels, signal_tx),
        SampleFormat::I8 => build_monitor_stream!(i8, &device, config, channels, signal_tx),
        SampleFormat::I16 => build_monitor_stream!(i16, &device, config, channels, signal_tx),
        SampleFormat::I24 => {
            build_monitor_stream!(cpal::I24, &device, config, channels, signal_tx)
        }
        SampleFormat::I32 => build_monitor_stream!(i32, &device, config, channels, signal_tx),
        SampleFormat::I64 => build_monitor_stream!(i64, &device, config, channels, signal_tx),
        SampleFormat::U8 => build_monitor_stream!(u8, &device, config, channels, signal_tx),
        SampleFormat::U16 => build_monitor_stream!(u16, &device, config, channels, signal_tx),
        SampleFormat::U24 => {
            build_monitor_stream!(cpal::U24, &device, config, channels, signal_tx)
        }
        SampleFormat::U32 => build_monitor_stream!(u32, &device, config, channels, signal_tx),
        SampleFormat::U64 => build_monitor_stream!(u64, &device, config, channels, signal_tx),
        other => Err(format!(
            "Unsupported input sample format '{other}' on device '{resolved_name}'."
        )),
    }
    .map_err(|error| format!("Could not open input stream on '{resolved_name}': {error}"))?;

    stream
        .play()
        .map_err(|error| format!("Could not start input stream on '{resolved_name}': {error}"))?;
    Ok((stream, resolved_name))
}

fn select_input_device(
    host: &cpal::Host,
    requested: &str,
) -> Result<(cpal::Device, String), String> {
    let requested = requested.trim();
    let input_devices = host
        .input_devices()
        .map_err(|error| format!("Could not enumerate input devices: {error}"))?;
    let mut devices = Vec::new();
    for device in input_devices {
        if let Ok(description) = device.description() {
            let name = description.name().trim().to_owned();
            if !name.is_empty() {
                devices.push((device, name));
            }
        }
    }
    let index = matching_device_index(requested, devices.iter().map(|(_, name)| name.as_str()))
        .ok_or_else(|| {
            let available = if devices.is_empty() {
                "none".to_owned()
            } else {
                devices
                    .iter()
                    .map(|(_, name)| name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!(
                "Configured input device not found: {requested}. Available input devices: {available}. Choose another microphone or System default."
            )
        })?;
    let (device, name) = devices.swap_remove(index);
    Ok((device, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 0.05,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn level_mixes_channels_to_mono_and_handles_silence() {
        let level = InputLevel::from_interleaved(&[0.0, 0.0, 0.0, 0.0], 2).unwrap();
        assert_eq!(level.rms_dbfs, FLOOR_DBFS);
        assert_eq!(level.peak_dbfs, FLOOR_DBFS);
        assert_eq!(level.status(), LevelStatus::NoSignal);
        assert_eq!(level.meter_fraction(), 0.0);

        // Opposite left/right cancels in the mono mix.
        let level = InputLevel::from_interleaved(&[1.0, -1.0, 1.0, -1.0], 2).unwrap();
        assert_eq!(level.rms_dbfs, FLOOR_DBFS);
        assert_eq!(level.peak_dbfs, FLOOR_DBFS);
        assert_eq!(level.status(), LevelStatus::NoSignal);

        // A single repeated mono value keeps its amplitude after the mix.
        let level = InputLevel::from_interleaved(&[0.5, 0.5, -0.5, -0.5], 2).unwrap();
        approx(level.rms_dbfs, -6.02);
        approx(level.peak_dbfs, -6.02);
        assert_eq!(level.status(), LevelStatus::Good);

        assert_eq!(InputLevel::from_interleaved(&[], 2), None);
        assert_eq!(InputLevel::from_interleaved(&[0.1, 0.2], 0), None);
        // Non-finite samples are ignored rather than poisoning the result.
        let level = InputLevel::from_interleaved(&[f32::NAN, f32::INFINITY, 0.0, 0.0], 2).unwrap();
        assert_eq!(level.peak_dbfs, FLOOR_DBFS);
    }

    #[test]
    fn level_math_reports_rms_peak_and_floored_dbfs() {
        let level = InputLevel::from_interleaved(&[1.0, -1.0], 1).unwrap();
        assert_eq!(level.peak_dbfs, 0.0);
        approx(level.rms_dbfs, 0.0);

        let sine: Vec<f32> = (0..1000)
            .map(|i| (std::f32::consts::TAU * i as f32 / 1000.0).sin())
            .collect();
        let level = InputLevel::from_interleaved(&sine, 1).unwrap();
        approx(level.rms_dbfs, -3.01);
        approx(level.peak_dbfs, 0.0);
        assert_eq!(level.status(), LevelStatus::Clipping);
        approx(level.meter_fraction(), 0.9498);

        // Tiny amplitudes floor at -120 dBFS instead of -infinity.
        let level = InputLevel::from_interleaved(&[1e-9, -1e-9], 1).unwrap();
        assert_eq!(level.rms_dbfs, FLOOR_DBFS);
        assert_eq!(level.peak_dbfs, FLOOR_DBFS);
    }

    #[test]
    fn status_thresholds_cover_no_signal_quiet_good_and_clipping() {
        let status = |rms_dbfs, peak_dbfs| {
            InputLevel {
                rms_dbfs,
                peak_dbfs,
            }
            .status()
        };
        assert_eq!(status(-80.0, -60.1), LevelStatus::NoSignal);
        assert_eq!(status(-80.0, -60.0), LevelStatus::Quiet);
        assert_eq!(status(-36.0, -6.0), LevelStatus::Quiet);
        assert_eq!(status(-35.0, -6.0), LevelStatus::Good);
        assert_eq!(status(-20.0, -1.0), LevelStatus::Clipping);
        assert_eq!(status(-20.0, 0.0), LevelStatus::Clipping);
        assert_eq!(status(-30.0, -1.1), LevelStatus::Good);
    }

    #[test]
    fn meter_maps_rms_from_minus_sixty_to_zero_dbfs() {
        let meter = |rms_dbfs| {
            InputLevel {
                rms_dbfs,
                peak_dbfs: rms_dbfs,
            }
            .meter_fraction()
        };
        assert_eq!(meter(-120.0), 0.0);
        assert_eq!(meter(-60.0), 0.0);
        approx(meter(-30.0), 0.5);
        assert_eq!(meter(0.0), 1.0);
        assert_eq!(meter(6.0), 1.0);
    }

    #[test]
    fn device_names_trim_and_dedupe_case_insensitively() {
        let names = dedupe_input_device_names([
            "  Microphone Array  ".to_owned(),
            "USB Headset".to_owned(),
            "microphone array".to_owned(),
            "".to_owned(),
            "   ".to_owned(),
            "USB HEADSET".to_owned(),
            "Line In".to_owned(),
        ]);
        assert_eq!(
            names,
            vec![
                "Microphone Array".to_owned(),
                "USB Headset".to_owned(),
                "Line In".to_owned()
            ]
        );
    }

    #[test]
    fn device_matching_mirrors_deskdive_case_insensitive_exact_names() {
        let names = ["Microphone Array", "USB Headset", "Mikrofon Ä"];
        assert_eq!(matching_device_index("Microphone Array", names), Some(0));
        assert_eq!(
            matching_device_index("  microphone array  ", names),
            Some(0)
        );
        assert_eq!(matching_device_index("\tUSB HEADSET\n", names), Some(1));
        assert_eq!(matching_device_index("mikrofon ä", names), Some(2));
        assert_eq!(matching_device_index("USB", names), None);
        assert_eq!(matching_device_index("USB Headset 2", names), None);
        assert_eq!(matching_device_index("", names), None);
        assert_eq!(matching_device_index("   ", names), None);
        assert_eq!(matching_device_index("USB Headset", [] as [&str; 0]), None);
    }

    #[test]
    fn system_default_label_includes_resolved_name_when_known() {
        assert_eq!(
            system_default_label(Some("USB Headset")),
            "System default — USB Headset"
        );
        assert_eq!(
            system_default_label(Some("  USB Headset  ")),
            "System default — USB Headset"
        );
        assert_eq!(system_default_label(None), "System default");
        assert_eq!(system_default_label(Some("   ")), "System default");
    }

    #[test]
    fn availability_check_matches_selected_device_against_catalog() {
        let devices = vec!["USB Headset".to_owned(), "Microphone Array".to_owned()];
        assert!(input_device_available("usb headset", &devices));
        assert!(input_device_available("  Microphone Array ", &devices));
        assert!(!input_device_available("Missing Mic", &devices));
        assert!(!input_device_available("", &devices));
    }
}
