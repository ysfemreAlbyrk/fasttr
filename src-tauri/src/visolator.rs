//! Streaming target-speaker voice isolation (Scicom "voice-isolator-cpu" port).
//!
//! Rust port of the reference `onnx_stream.py`: an STFT front-end, a streaming
//! transformer step (KV rings + LSTM states threaded through the ONNX graph),
//! inverse STFT with overlap-add. Enrollment is explicit — the caller embeds a
//! reference clip once and locks the stream to it, so the live-enrollment rule
//! of the original is not needed here.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use ndarray::Array2;
use ort::session::Session;
use ort::value::{Tensor, TensorRef};
use rustfft::num_complex::Complex32;
use rustfft::Fft;

const MAX_FRAMES: usize = 8; // frames per step, as the reference caps them

static ENV: OnceLock<ort::environment::Environment> = OnceLock::new();

fn ort_env(dll_dir: &Path) -> Result<&'static ort::environment::Environment, String> {
    if let Some(env) = ENV.get() {
        return Ok(env);
    }
    let dll = dll_dir.join("onnxruntime.dll");
    let builder = ort::init_from(&dll).map_err(|e| format!("ort load {dll:?}: {e}"))?;
    let env = builder.build().map_err(|e| format!("ort env: {e}"))?;
    Ok(ENV.get_or_init(|| env))
}

#[derive(serde::Deserialize)]
struct ViJson {
    win: usize,
    hop: usize,
    window: usize,
    layers: usize,
    heads: usize,
    head_dim: usize,
    rope_base: f64,
    null: Vec<f32>,
    states: Vec<ViState>,
    step_file: String,
    enroll_file: String,
}

#[derive(serde::Deserialize)]
struct ViState {
    name: String,
    shape: Vec<usize>,
}

fn sqrt_hann(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos();
            (w as f32).sqrt()
        })
        .collect()
}

pub struct VoiceIsolator {
    step: Session,
    enroll: Session,
    win: usize,
    hop: usize,
    delay: usize,
    window: usize,
    layers: usize,
    heads: usize,
    hd: usize,
    ring: usize, // window - 1
    w: Vec<f32>,
    norm: f32,
    inv: Vec<f64>,
    null: Vec<f32>,
    state_shapes: Vec<(String, Vec<usize>)>,
    fft_fwd: std::sync::Arc<dyn Fft<f32>>,
    fft_inv: std::sync::Arc<dyn Fft<f32>>,
    // --- per-call state ---
    emb: Vec<f32>,
    inbuf: Vec<f32>,
    outbuf: Vec<f32>,
    k: Vec<Vec<f32>>, // per layer flat [heads, ring, hd]
    v: Vec<Vec<f32>>,
    pos: Vec<i64>,
    t: i64,
    states: HashMap<String, Vec<f32>>,
    pending: Vec<f32>,
}

impl VoiceIsolator {
    /// Load the model pair from `model_dir`; `dll_dir` is where onnxruntime.dll lives.
    pub fn new(model_dir: &Path, dll_dir: &Path) -> Result<Self, String> {
        let env = ort_env(dll_dir)?;
        let cfg_text = std::fs::read_to_string(model_dir.join("config.json"))
            .map_err(|e| format!("config.json: {e}"))?;
        let cfg: ViJson = serde_json::from_str(&cfg_text).map_err(|e| format!("config json: {e}"))?;

        let mut builder = Session::builder(env).map_err(|e| format!("session builder: {e}"))?;
        let step = builder
            .commit_from_file(model_dir.join(&cfg.step_file))
            .map_err(|e| format!("step.onnx: {e}"))?;
        let mut builder = Session::builder(env).map_err(|e| format!("session builder: {e}"))?;
        let enroll = builder
            .commit_from_file(model_dir.join(&cfg.enroll_file))
            .map_err(|e| format!("enroll.onnx: {e}"))?;

        let win = cfg.win;
        let hop = cfg.hop;
        let w = sqrt_hann(win);
        // overlap-add normalisation, computed exactly like the reference
        let mut ola = vec![0f64; win];
        let mut kshift = 0;
        while kshift < win {
            for i in 0..win {
                let src = (i + win - kshift) % win; // np.roll(w2, kshift)[i] = w2[i - kshift]
                ola[i] += (w[src] as f64) * (w[src] as f64);
            }
            kshift += hop;
        }
        let norm = (ola.iter().sum::<f64>() / win as f64) as f32;

        let hd = cfg.head_dim;
        let inv: Vec<f64> = (0..hd / 2)
            .map(|j| cfg.rope_base.powf(-(2.0 * j as f64) / hd as f64))
            .collect();

        let mut planner = rustfft::FftPlanner::new();
        let fft_fwd = planner.plan_fft_forward(win);
        let fft_inv = planner.plan_fft_inverse(win);

        let ring = cfg.window - 1;
        let state_shapes: Vec<(String, Vec<usize>)> = cfg
            .states
            .iter()
            .map(|s| (s.name.clone(), s.shape.clone()))
            .collect();

        let mut vi = VoiceIsolator {
            step,
            enroll,
            win,
            hop,
            delay: win - hop,
            window: cfg.window,
            layers: cfg.layers,
            heads: cfg.heads,
            hd,
            ring,
            w,
            norm,
            inv,
            null: cfg.null.clone(),
            state_shapes,
            fft_fwd,
            fft_inv,
            emb: cfg.null.clone(),
            inbuf: vec![0.0; win - hop],
            outbuf: vec![0.0; win - hop],
            k: vec![vec![0.0; cfg.heads * ring * hd]; cfg.layers],
            v: vec![vec![0.0; cfg.heads * ring * hd]; cfg.layers],
            pos: vec![-1; ring],
            t: 0,
            states: HashMap::new(),
            pending: Vec::new(),
        };
        vi.reset_states();
        Ok(vi)
    }

    fn reset_states(&mut self) {
        self.states = self
            .state_shapes
            .iter()
            .map(|(n, shape)| {
                let len: usize = shape.iter().product();
                (n.clone(), vec![0.0; len])
            })
            .collect();
    }

    /// New dictation session: streaming state back to zero, enrollment kept.
    pub fn reset(&mut self) {
        self.inbuf.fill(0.0);
        self.outbuf.fill(0.0);
        for layer in self.k.iter_mut().chain(self.v.iter_mut()) {
            layer.fill(0.0);
        }
        self.pos.fill(-1);
        self.t = 0;
        self.pending.clear();
        self.reset_states();
    }

    /// Drop the enrollment back to the model's learned null vector.
    pub fn clear_enrollment(&mut self) {
        self.emb = self.null.clone();
    }

    fn rfft_rows(&self, rows: &Array2<f32>) -> (Vec<f32>, Vec<f32>, usize) {
        // rows: [T, win] real → rfft bins [T, win/2+1], returned as separate re/im flats
        let bins = self.win / 2 + 1;
        let t_rows = rows.nrows();
        let mut re = vec![0.0f32; t_rows * bins];
        let mut im = vec![0.0f32; t_rows * bins];
        let mut buf: Vec<Complex32> = vec![Complex32::default(); self.win];
        for r in 0..t_rows {
            for i in 0..self.win {
                buf[i] = Complex32::new(rows[[r, i]], 0.0);
            }
            self.fft_fwd.process(&mut buf);
            for b in 0..bins {
                re[r * bins + b] = buf[b].re;
                im[r * bins + b] = buf[b].im;
            }
        }
        (re, im, bins)
    }

    /// Speaker embedding of a 16 kHz mono f32 clip (a few seconds of the target alone).
    pub fn embed(&mut self, clip: &[f32]) -> Result<Vec<f32>, String> {
        let s_len = clip.len();
        if s_len < self.hop {
            return Err("enrollment clip too short".into());
        }
        let tail = self.delay + (self.hop - (s_len % self.hop)) % self.hop;
        let mut x = vec![0.0f32; self.delay + s_len + tail];
        x[self.delay..self.delay + s_len].copy_from_slice(clip);
        let t_frames = (x.len() - self.win) / self.hop + 1;
        // frame the clip: [T, win] windowed
        let mut rows = Array2::<f32>::zeros((t_frames, self.win));
        for fr in 0..t_frames {
            let base = fr * self.hop;
            for i in 0..self.win {
                rows[[fr, i]] = x[base + i] * self.w[i];
            }
        }
        let (re, im, bins) = self.rfft_rows(&rows);
        let mut logpow = Array2::<f32>::zeros((t_frames, bins));
        for idx in 0..t_frames * bins {
            let p = re[idx] * re[idx] + im[idx] * im[idx] + 1e-8;
            logpow.as_slice_mut().unwrap()[idx] = p.ln();
        }
        let valid_len = t_frames.min((s_len / self.hop).max(1));
        let mut mask = vec![0.0f32; t_frames];
        for m in mask.iter_mut().take(valid_len) {
            *m = 1.0;
        }

        let lp_shape = vec![1i64, t_frames as i64, bins as i64];
        let lp_data: Vec<f32> = logpow.iter().copied().collect();
        let mk_shape = vec![1i64, t_frames as i64];

        let lp = Tensor::from_array((lp_shape, lp_data)).map_err(|e| format!("tensor: {e}"))?;
        let mk = Tensor::from_array((mk_shape, mask)).map_err(|e| format!("tensor: {e}"))?;
        let outputs = self
            .enroll
            .run(ort::inputs![ "logpow" => lp, "mask" => mk ])
            .map_err(|e| format!("enroll run: {e}"))?;
        let (_shape, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("enroll out: {e}"))?;
        Ok(data.to_vec())
    }

    /// Lock the stream to the voice in `clip`. Returns false if embedding failed.
    pub fn set_enrollment(&mut self, clip: &[f32]) -> bool {
        match self.embed(clip) {
            Ok(emb) => {
                self.emb = emb;
                true
            }
            Err(_) => false,
        }
    }

    /// Feed 16 kHz mono samples; returns whatever whole hops are ready.
    pub fn push(&mut self, samples: &[f32]) -> Vec<f32> {
        self.pending.extend_from_slice(samples);
        let mut out = Vec::new();
        while self.pending.len() >= self.hop {
            let n = (self.pending.len() / self.hop).min(MAX_FRAMES);
            let take = n * self.hop;
            let chunk: Vec<f32> = self.pending.drain(..take).collect();
            match self.step_once(&chunk) {
                Ok(part) => out.extend_from_slice(&part),
                Err(e) => {
                    eprintln!("[isolator] step error: {e}");
                    // pass the dry audio through rather than dropping it
                    out.extend_from_slice(&chunk);
                }
            }
        }
        out
    }

    /// End of stream: drain the ring tail with silence.
    pub fn flush(&mut self) -> Vec<f32> {
        let zeros = vec![0.0f32; self.delay + self.hop];
        self.push(&zeros)
    }

    fn step_once(&mut self, chunk: &[f32]) -> Result<Vec<f32>, String> {
        let hop = self.hop;
        let win = self.win;
        let ring = self.ring;
        let c_frames = chunk.len() / hop;

        // ---- STFT of the C new frames ----
        let mut x = Vec::with_capacity(self.delay + chunk.len());
        x.extend_from_slice(&self.inbuf);
        x.extend_from_slice(chunk);
        self.inbuf = x[x.len() - self.delay..].to_vec();

        let mut rows = Array2::<f32>::zeros((c_frames, win));
        for fr in 0..c_frames {
            let base = fr * self.hop;
            for i in 0..win {
                rows[[fr, i]] = x[base + i] * self.w[i];
            }
        }
        let (re, im, bins) = self.rfft_rows(&rows);

        // ---- rotary angles ----
        let two_pi = 2.0 * std::f64::consts::PI;
        let half = self.hd / 2;
        let mut cos = vec![0.0f32; c_frames * half];
        let mut sin = vec![0.0f32; c_frames * half];
        let mut pframes = vec![0i64; c_frames];
        for c in 0..c_frames {
            let p = self.t + c as i64;
            pframes[c] = p;
            for j in 0..half {
                let ang = (p as f64 * self.inv[j]).rem_euclid(two_pi);
                cos[c * half + j] = ang.cos() as f32;
                sin[c * half + j] = ang.sin() as f32;
            }
        }

        // ---- attention bias [1, 1, C, R+C] ----
        let width = ring + c_frames;
        let mut bias = vec![-1e9f32; c_frames * width];
        for c in 0..c_frames {
            let p = pframes[c];
            for r in 0..ring {
                if self.pos[r] >= 0 && self.pos[r] > p - self.window as i64 {
                    bias[c * width + r] = 0.0;
                }
            }
            for c2 in 0..=c {
                bias[c * width + ring + c2] = 0.0;
            }
        }

        // ---- assemble inputs ----
        let re_t = Tensor::from_array((vec![1i64, c_frames as i64, bins as i64], re))
            .map_err(|e| e.to_string())?;
        let im_t = Tensor::from_array((vec![1i64, c_frames as i64, bins as i64], im))
            .map_err(|e| e.to_string())?;
        let emb_t = Tensor::from_array((vec![1i64, self.emb.len() as i64], self.emb.clone()))
            .map_err(|e| e.to_string())?;
        let cos_t = Tensor::from_array((vec![c_frames as i64, half as i64], cos))
            .map_err(|e| e.to_string())?;
        let sin_t = Tensor::from_array((vec![c_frames as i64, half as i64], sin))
            .map_err(|e| e.to_string())?;
        let bias_t = Tensor::from_array((
            vec![1i64, 1i64, c_frames as i64, width as i64],
            bias,
        ))
        .map_err(|e| e.to_string())?;

        let mut inputs: Vec<(std::borrow::Cow<'_, str>, ort::session::SessionInputValue<'_>)> = vec![
            ("re".into(), re_t.into()),
            ("im".into(), im_t.into()),
            ("emb".into(), emb_t.into()),
            ("cos".into(), cos_t.into()),
            ("sin".into(), sin_t.into()),
            ("bias".into(), bias_t.into()),
        ];

        // LSTM states — small enough to copy in
        let mut state_tensors = Vec::new();
        for (name, shape) in &self.state_shapes {
            let data = self
                .states
                .get(name)
                .cloned()
                .unwrap_or_else(|| vec![0.0; shape.iter().product()]);
            let shape_i64: Vec<i64> = shape.iter().map(|d| *d as i64).collect();
            let t = Tensor::from_array((shape_i64, data)).map_err(|e| e.to_string())?;
            state_tensors.push((name.clone(), t));
        }
        for (name, t) in state_tensors {
            inputs.push((name.into(), t.into()));
        }

        // k/v rings — zero-copy views, they are large
        let ring_shape = vec![1i64, self.heads as i64, ring as i64, self.hd as i64];
        for i in 0..self.layers {
            let kt = TensorRef::from_array_view((ring_shape.clone(), &self.k[i][..]))
                .map_err(|e| e.to_string())?;
            let vt = TensorRef::from_array_view((ring_shape.clone(), &self.v[i][..]))
                .map_err(|e| e.to_string())?;
            inputs.push((format!("k{i}").into(), kt.into()));
            inputs.push((format!("v{i}").into(), vt.into()));
        }

        let outputs = self.step.run(inputs).map_err(|e| format!("step run: {e}"))?;

        // ---- unpack outputs: yre, yim, knew, vnew, states... ----
        let (_s, yre) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| e.to_string())?;
        let yre = yre.to_vec();
        let (_s, yim) = outputs[1]
            .try_extract_tensor::<f32>()
            .map_err(|e| e.to_string())?;
        let yim = yim.to_vec();
        let (_ks, knew) = outputs[2]
            .try_extract_tensor::<f32>()
            .map_err(|e| e.to_string())?;
        let knew = knew.to_vec();
        let (_vs, vnew) = outputs[3]
            .try_extract_tensor::<f32>()
            .map_err(|e| e.to_string())?;
        let vnew = vnew.to_vec();
        let n_states = self.state_shapes.len();
        let mut new_states = Vec::new();
        for si in 0..n_states {
            let (_sh, data) = outputs[4 + si]
                .try_extract_tensor::<f32>()
                .map_err(|e| e.to_string())?;
            new_states.push(data.to_vec());
        }
        drop(outputs);

        for ((name, _), data) in self.state_shapes.iter().zip(new_states) {
            self.states.insert(name.clone(), data);
        }

        // ---- write the new k/v rows into the rings ----
        // knew/vnew layout: [layers, heads, C, hd]
        let hd = self.hd;
        let heads = self.heads;
        for i in 0..self.layers {
            for c in 0..c_frames {
                let slot = (pframes[c] % ring as i64) as usize;
                for h in 0..heads {
                    let src = ((i * heads + h) * c_frames + c) * hd;
                    let dst = (h * ring + slot) * hd;
                    self.k[i][dst..dst + hd].copy_from_slice(&knew[src..src + hd]);
                    self.v[i][dst..dst + hd].copy_from_slice(&vnew[src..src + hd]);
                }
                self.pos[slot] = pframes[c];
            }
        }
        self.t += c_frames as i64;

        // ---- inverse STFT ----
        let mut frames_out = Array2::<f32>::zeros((c_frames, win));
        let inv_scale = 1.0 / win as f32;
        let mut buf: Vec<Complex32> = vec![Complex32::default(); win];
        for c in 0..c_frames {
            for b in 0..bins {
                buf[b] = Complex32::new(yre[c * bins + b], yim[c * bins + b]);
            }
            // hermitian mirror: bins 1..win/2-1 reflected to the upper half
            for b in 1..(win / 2) {
                buf[win - b] = Complex32::new(buf[b].re, -buf[b].im);
            }
            self.fft_inv.process(&mut buf);
            for i in 0..win {
                frames_out[[c, i]] = buf[i].re * inv_scale * self.w[i] / self.norm;
            }
        }

        // ---- overlap-add ----
        let total = (c_frames - 1) * hop + win;
        let mut acc = vec![0.0f32; total];
        for i in 0..self.delay {
            acc[i] += self.outbuf[i];
        }
        for c in 0..c_frames {
            for i in 0..win {
                acc[c * hop + i] += frames_out[[c, i]];
            }
        }
        self.outbuf = acc[c_frames * hop..].to_vec();
        Ok(acc[..c_frames * hop].to_vec())
    }
}
