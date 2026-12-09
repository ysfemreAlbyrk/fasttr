//! Microphone capture (cpal / WASAPI) + streaming windowed-sinc resampler.
//!
//! The capture callback converts whatever the device gives us (f32/i16,
//! any channel count, typically 44.1/48 kHz) to mono f32 and pushes it into
//! a lock-free ring buffer. The engine thread pulls from the consumer side,
//! resamples to 16 kHz and feeds sherpa-onnx.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, StreamConfig};
use ringbuf::traits::{Producer, Split};
use ringbuf::HeapRb;

pub const TARGET_SAMPLE_RATE: u32 = 16000;

/// cpal's Display impl panics through `to_string()` when a backend can't
/// resolve the device name (observed with macOS virtual audio devices).
fn device_label(device: &cpal::Device) -> String {
    device
        .description()
        .map(|d| d.name().to_owned())
        .unwrap_or_else(|_| "unknown input".to_string())
}

pub struct AudioCapture {
    stream: cpal::Stream,
    pub input_sample_rate: u32,
    pub device_name: String,
}

impl AudioCapture {
    pub fn set_active(&self, active: bool) -> Result<(), String> {
        let result = if active {
            self.stream.play()
        } else {
            self.stream.pause()
        };
        result.map_err(|e| format!("mikrofon akışı güncellenemedi: {e}"))
    }
}

/// Open the given (or default) input device without starting the stream.
/// The backend starts capture only for dictation/calibration so macOS does
/// not report continuous microphone use while fasttr is merely running.
pub fn start_capture(
    device_name_filter: Option<&str>,
) -> Result<(AudioCapture, ringbuf::HeapCons<f32>), String> {
    let host = cpal::default_host();

    let device = match device_name_filter {
        Some(name) if !name.is_empty() => {
            let mut found = None;
            if let Ok(devices) = host.input_devices() {
                for d in devices {
                    if device_label(&d) == name {
                        found = Some(d);
                        break;
                    }
                }
            }
            match found {
                Some(d) => d,
                // Device unplugged (Bluetooth off, etc.) — fall back to the
                // system default rather than capturing nothing.
                None => {
                    eprintln!("[audio] '{name}' bulunamadı, varsayılan mikrofona düşülüyor");
                    host.default_input_device()
                        .ok_or_else(|| format!("mikrofon bulunamadı: {name}"))?
                }
            }
        }
        _ => host
            .default_input_device()
            .ok_or_else(|| "varsayılan mikrofon yok".to_string())?,
    };

    let device_name = device_label(&device);

    let supported = device
        .default_input_config()
        .map_err(|e| format!("mikrofon yapılandırması alınamadı: {e}"))?;

    let sample_rate = supported.sample_rate();
    let channels = supported.channels() as usize;
    let format = supported.sample_format();

    // ~1.5 s of headroom; engine drains continuously while listening.
    let capacity = (sample_rate as usize) * 2;
    let rb = HeapRb::<f32>::new(capacity.max(65536));
    let (prod, cons) = rb.split();
    let prod = Arc::new(std::sync::Mutex::new(prod));
    let overflow_warned = Arc::new(AtomicBool::new(false));

    let config: StreamConfig = supported.config();

    let err_cb = |e| eprintln!("[audio] stream error: {e}");

    // The callback receives samples in the device-native format; normalize to
    // f32 first, then downmix in the shared helper. Only one arm ever runs.
    let stream = match format {
        SampleFormat::F32 => {
            let prod = prod.clone();
            let warned = overflow_warned.clone();
            device
                .build_input_stream(
                    config,
                    move |data: &[f32], _| push_mono(data, channels, &prod, &warned),
                    err_cb,
                    None,
                )
                .map_err(|e| format!("mikrofon akışı açılamadı: {e}"))?
        }
        SampleFormat::I16 => {
            let prod = prod.clone();
            let warned = overflow_warned.clone();
            device
                .build_input_stream(
                    config,
                    move |data: &[i16], _| {
                        let f: Vec<f32> =
                            data.iter().map(|s| *s as f32 / i16::MAX as f32).collect();
                        push_mono(&f, channels, &prod, &warned);
                    },
                    err_cb,
                    None,
                )
                .map_err(|e| format!("mikrofon akışı açılamadı: {e}"))?
        }
        SampleFormat::U16 => {
            let prod = prod.clone();
            let warned = overflow_warned.clone();
            device
                .build_input_stream(
                    config,
                    move |data: &[u16], _| {
                        let f: Vec<f32> = data
                            .iter()
                            .map(|s| (*s as f32 / u16::MAX as f32) * 2.0 - 1.0)
                            .collect();
                        push_mono(&f, channels, &prod, &warned);
                    },
                    err_cb,
                    None,
                )
                .map_err(|e| format!("mikrofon akışı açılamadı: {e}"))?
        }
        other => return Err(format!("desteklenmeyen örnek formatı: {other:?}")),
    };

    Ok((
        AudioCapture {
            stream,
            input_sample_rate: sample_rate,
            device_name,
        },
        cons,
    ))
}

/// Downmix interleaved frames to mono and push into the ring buffer.
/// Module-level fn so cpal callbacks don't fight over closure captures.
fn push_mono(
    data: &[f32],
    ch: usize,
    prod: &Arc<std::sync::Mutex<ringbuf::HeapProd<f32>>>,
    warned: &Arc<AtomicBool>,
) {
    if data.is_empty() {
        return;
    }
    let frames = data.len() / ch;
    let mut mono = Vec::with_capacity(frames);
    if ch == 1 {
        mono.extend_from_slice(data);
    } else {
        let inv = 1.0 / ch as f32;
        for f in 0..frames {
            let mut acc = 0.0f32;
            for c in 0..ch {
                acc += data[f * ch + c];
            }
            mono.push(acc * inv);
        }
    }
    let mut p = prod.lock().unwrap();
    let pushed = p.push_slice(&mono);
    if pushed < mono.len() && !warned.swap(true, Ordering::Relaxed) {
        eprintln!("[audio] ring buffer saturated — dropping samples");
    }
}

/// List available input device names for the settings UI.
pub fn list_input_devices() -> Vec<String> {
    let host = cpal::default_host();
    let mut out = Vec::new();
    if let Ok(devices) = host.input_devices() {
        for d in devices {
            out.push(device_label(&d));
        }
    }
    if let Some(def) = host.default_input_device() {
        let name = device_label(&def);
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Streaming windowed-sinc resampler (mono f32, arbitrary ratio, decimating).
// ---------------------------------------------------------------------------

pub struct Resampler {
    ratio: f64, // input samples per output sample
    kernel: Vec<f32>,
    kernel_len: usize, // taps on each side, in input samples
    lut_scale: f64,    // table entries per input sample
    history: Vec<f32>, // input samples, oldest first
    base: f64,         // stream position of history[0]
    next_out: f64,     // stream position of the next output sample
    primed: bool,
}

impl Resampler {
    pub fn new(input_rate: u32, output_rate: u32) -> Self {
        let ratio = input_rate as f64 / output_rate as f64;
        // Zero crossings per side — 8 gives ~70 dB stopband with Blackman.
        let crossings = 8usize;
        let kernel_len = (ratio * crossings as f64).ceil() as usize + 2;

        // Oversampled LUT of windowed sinc: h(t) for t in input samples,
        // cutoff at output Nyquist. Resolution: 128 steps per input sample.
        let lut_per_sample = 128.0f64;
        let lut_len = kernel_len * lut_per_sample as usize + 2;
        let mut kernel = vec![0f32; lut_len];
        for i in 0..lut_len {
            let t = i as f64 / lut_per_sample; // distance in input samples, >= 0
                                               // Ideal decimating sinc, cutoff scaled by 1/ratio.
            let x = t / ratio;
            let sinc = if x.abs() < 1e-9 {
                1.0
            } else {
                (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
            };
            // Blackman window across ±kernel_len.
            let w = {
                let n = t / kernel_len as f64; // 0..1 over support
                if n >= 1.0 {
                    0.0
                } else {
                    0.42 - 0.5 * (std::f64::consts::PI * (1.0 - n)).cos()
                        + 0.08 * (2.0 * std::f64::consts::PI * (1.0 - n)).cos()
                }
            };
            kernel[i] = (sinc * w) as f32;
        }

        Self {
            ratio,
            kernel,
            kernel_len,
            lut_scale: lut_per_sample,
            history: Vec::with_capacity(16384),
            base: 0.0,
            next_out: 0.0,
            primed: false,
        }
    }

    pub fn reset(&mut self) {
        self.history.clear();
        self.base = 0.0;
        self.next_out = 0.0;
        self.primed = false;
    }

    #[inline]
    fn tap(&self, dist: f64) -> f32 {
        if dist >= self.kernel_len as f64 {
            return 0.0;
        }
        let idx = dist * self.lut_scale;
        let i0 = idx as usize;
        let frac = idx - i0 as f64;
        let a = self.kernel.get(i0).copied().unwrap_or(0.0) as f64;
        let b = self.kernel.get(i0 + 1).copied().unwrap_or(0.0) as f64;
        (a + (b - a) * frac) as f32
    }

    /// Append input samples; returns whatever output samples are ready.
    pub fn push(&mut self, input: &[f32]) -> Vec<f32> {
        if input.is_empty() {
            return Vec::new();
        }
        if !self.primed {
            // First output centered half a kernel in, so both sides have data.
            self.next_out = self.base + self.kernel_len as f64;
            self.primed = true;
        }
        self.history.extend_from_slice(input);
        let end = self.base + self.history.len() as f64;
        let mut out = Vec::new();

        while self.next_out + self.kernel_len as f64 <= end - 1.0 {
            let center = self.next_out;
            let lo = (center - self.kernel_len as f64).max(self.base);
            let hi = (center + self.kernel_len as f64).min(end - 1.0);
            let mut acc = 0.0f32;
            let mut n = lo.floor() as i64;
            let mut norm = 0.0f32;
            while (n as f64) <= hi {
                let idx = (n as f64 - self.base) as usize;
                if idx < self.history.len() {
                    let d = (n as f64 - center).abs();
                    let w = self.tap(d);
                    acc += self.history[idx] * w;
                    norm += w;
                }
                n += 1;
            }
            if norm.abs() > 1e-6 {
                acc /= norm;
            }
            out.push(acc);
            self.next_out += self.ratio;
        }

        // Drop history that can no longer contribute.
        let keep_from = self.next_out - self.kernel_len as f64 - 2.0;
        let drop_count = (keep_from - self.base).max(0.0) as usize;
        if drop_count > 0 {
            let drop_count = drop_count.min(self.history.len());
            self.history.drain(..drop_count);
            self.base += drop_count as f64;
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::Resampler;

    #[test]
    fn resampler_produces_finite_output_near_rate_ratio() {
        let mut rs = Resampler::new(48_000, 16_000);
        let input: Vec<f32> = (0..4_800).map(|i| (i as f32 * 0.03).sin() * 0.4).collect();
        let out = rs.push(&input);
        assert!(!out.is_empty());
        assert!(out.iter().all(|x| x.is_finite()));
        let ratio = out.len() as f32 / input.len() as f32;
        assert!((0.27..0.40).contains(&ratio), "ratio was {ratio}");
    }
}
