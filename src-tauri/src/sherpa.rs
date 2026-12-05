//! sherpa-onnx C API bindings — streaming (online) transducer recognition.
//!
//! Struct layouts transcribed 1:1 from sherpa-onnx v2.0.3 `c-api.h`.
//! Linked against the official prebuilt `sherpa-onnx-c-api` import library.

#![allow(non_snake_case)]
use std::ffi::{c_char, c_float, c_int, c_void};
use std::path::Path;
use crate::audio::TARGET_SAMPLE_RATE;

#[repr(C)]
#[derive(Default)]
pub struct OnlineTransducerModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
    pub joiner: *const c_char,
}

#[repr(C)]
#[derive(Default)]
pub struct OnlineParaformerModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
}

#[repr(C)]
#[derive(Default)]
pub struct OnlineZipformer2CtcModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
#[derive(Default)]
pub struct OnlineNemoCtcModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
#[derive(Default)]
pub struct OnlineToneCtcModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
#[derive(Default)]
pub struct OnlineModelConfig {
    pub transducer: OnlineTransducerModelConfig,
    pub paraformer: OnlineParaformerModelConfig,
    pub zipformer2_ctc: OnlineZipformer2CtcModelConfig,
    pub tokens: *const c_char,
    pub num_threads: c_int,
    pub provider: *const c_char,
    pub debug: c_int,
    pub model_type: *const c_char,
    pub modeling_unit: *const c_char,
    pub bpe_vocab: *const c_char,
    pub tokens_buf: *const c_char,
    pub tokens_buf_size: c_int,
    pub nemo_ctc: OnlineNemoCtcModelConfig,
    pub t_one_ctc: OnlineToneCtcModelConfig,
}

#[repr(C)]
#[derive(Default)]
pub struct FeatureConfig {
    pub sample_rate: c_int,
    pub feature_dim: c_int,
}

#[repr(C)]
#[derive(Default)]
pub struct OnlineCtcFstDecoderConfig {
    pub graph: *const c_char,
    pub max_active: c_int,
}

#[repr(C)]
#[derive(Default)]
pub struct HomophoneReplacerConfig {
    pub dict_dir: *const c_char,
    pub lexicon: *const c_char,
    pub rule_fsts: *const c_char,
}

#[repr(C)]
#[derive(Default)]
pub struct OnlineRecognizerConfig {
    pub feat_config: FeatureConfig,
    pub model_config: OnlineModelConfig,
    pub decoding_method: *const c_char,
    pub max_active_paths: c_int,
    pub enable_endpoint: c_int,
    pub rule1_min_trailing_silence: c_float,
    pub rule2_min_trailing_silence: c_float,
    pub rule3_min_utterance_length: c_float,
    pub hotwords_file: *const c_char,
    pub hotwords_score: c_float,
    pub ctc_fst_decoder_config: OnlineCtcFstDecoderConfig,
    pub rule_fsts: *const c_char,
    pub rule_fars: *const c_char,
    pub blank_penalty: c_float,
    pub hotwords_buf: *const c_char,
    pub hotwords_buf_size: c_int,
    pub hr: HomophoneReplacerConfig,
}

#[repr(C)]
pub struct OnlineRecognizerResult {
    pub text: *const c_char,
    pub tokens: *const c_char,
    pub tokens_arr: *const *const c_char,
    pub timestamps: *mut c_float,
    pub count: c_int,
    pub json: *const c_char,
}

pub enum OnlineRecognizer {}
pub enum OnlineStream {}

#[link(name = "sherpa-onnx-c-api")]
unsafe extern "C" {
    fn SherpaOnnxCreateOnlineRecognizer(config: *const OnlineRecognizerConfig) -> *const OnlineRecognizer;
    fn SherpaOnnxDestroyOnlineRecognizer(recognizer: *const OnlineRecognizer);
    fn SherpaOnnxCreateOnlineStream(recognizer: *const OnlineRecognizer) -> *const OnlineStream;
    fn SherpaOnnxDestroyOnlineStream(stream: *const OnlineStream);
    fn SherpaOnnxOnlineStreamAcceptWaveform(
        stream: *const OnlineStream,
        sample_rate: c_int,
        samples: *const c_float,
        n: c_int,
    );
    fn SherpaOnnxIsOnlineStreamReady(
        recognizer: *const OnlineRecognizer,
        stream: *const OnlineStream,
    ) -> c_int;
    fn SherpaOnnxDecodeOnlineStream(recognizer: *const OnlineRecognizer, stream: *const OnlineStream);
    fn SherpaOnnxGetOnlineStreamResult(
        recognizer: *const OnlineRecognizer,
        stream: *const OnlineStream,
    ) -> *const OnlineRecognizerResult;
    fn SherpaOnnxDestroyOnlineRecognizerResult(result: *const OnlineRecognizerResult);
    fn SherpaOnnxOnlineStreamReset(recognizer: *const OnlineRecognizer, stream: *const OnlineStream);
    fn SherpaOnnxOnlineStreamInputFinished(stream: *const OnlineStream);
    fn SherpaOnnxOnlineStreamIsEndpoint(
        recognizer: *const OnlineRecognizer,
        stream: *const OnlineStream,
    ) -> c_int;
}

// ---------------------------------------------------------------------------
// Safe-ish wrapper
// ---------------------------------------------------------------------------

use std::ffi::{CStr, CString};

pub struct Recognizer {
    ptr: *const OnlineRecognizer,
}

// The recognizer handle is only driven from the engine thread (guarded by the
// engine's ownership), but the handle itself is plain heap state in C++ land.
unsafe impl Send for Recognizer {}

impl Recognizer {
    pub fn new(model_dir: &Path, num_threads: i32, hotwords: Option<&str>) -> Result<Self, String> {
        let p = |f: &str| CString::new(model_dir.join(f).to_string_lossy().into_owned()).unwrap();
        let encoder = p("encoder.int8.onnx");
        let decoder = p("decoder.int8.onnx");
        let joiner = p("joiner.int8.onnx");
        let tokens = p("tokens.txt");
        let provider = CString::new("cpu").unwrap();
        let decoding = CString::new("modified_beam_search").unwrap();

        let mut config = OnlineRecognizerConfig::default();
        config.feat_config.sample_rate = 16000;
        config.feat_config.feature_dim = 80;
        config.model_config.transducer.encoder = encoder.as_ptr();
        config.model_config.transducer.decoder = decoder.as_ptr();
        config.model_config.transducer.joiner = joiner.as_ptr();
        config.model_config.tokens = tokens.as_ptr();
        config.model_config.num_threads = num_threads;
        config.model_config.provider = provider.as_ptr();
        config.model_config.debug = 0;
        // NOTE: modeling_unit / bpe_vocab are intentionally left unset —
        // the models' official usage doesn't pass them, and setting "bpe"
        // makes sherpa validate a bpe_vocab file some models don't ship.
        // Personal dictionary biasing — one phrase per line, in-memory.
        let hw = hotwords
            .filter(|h| !h.trim().is_empty())
            .map(|h| CString::new(h).unwrap());
        if let Some(buf) = &hw {
            config.hotwords_buf = buf.as_ptr();
            config.hotwords_buf_size = buf.as_bytes().len() as c_int;
            config.hotwords_score = 1.5;
        }
        config.decoding_method = decoding.as_ptr();
        config.max_active_paths = 4;
        config.enable_endpoint = 1;
        config.rule1_min_trailing_silence = 2.4;
        config.rule2_min_trailing_silence = 1.2;
        config.rule3_min_utterance_length = 20.0;

        let ptr = unsafe { SherpaOnnxCreateOnlineRecognizer(&config) };
        if ptr.is_null() {
            return Err("SherpaOnnxCreateOnlineRecognizer returned null — model files missing or corrupt?".into());
        }
        Ok(Self { ptr })
    }

    pub fn create_stream(&self) -> Stream {
        let ptr = unsafe { SherpaOnnxCreateOnlineStream(self.ptr) };
        assert!(!ptr.is_null(), "failed to create online stream");
        Stream { ptr, rec: self.ptr }
    }
}

impl Drop for Recognizer {
    fn drop(&mut self) {
        unsafe { SherpaOnnxDestroyOnlineRecognizer(self.ptr) }
    }
}

pub struct Stream {
    ptr: *const OnlineStream,
    rec: *const OnlineRecognizer,
}

unsafe impl Send for Stream {}

impl Stream {
    pub fn accept_waveform(&self, sample_rate: i32, samples: &[f32]) {
        unsafe {
            SherpaOnnxOnlineStreamAcceptWaveform(
                self.ptr,
                sample_rate,
                samples.as_ptr(),
                samples.len() as c_int,
            );
        }
    }

    pub fn is_ready(&self) -> bool {
        unsafe { SherpaOnnxIsOnlineStreamReady(self.rec, self.ptr) != 0 }
    }

    pub fn decode(&self) {
        unsafe { SherpaOnnxDecodeOnlineStream(self.rec, self.ptr) }
    }

    /// Decode while the stream has pending frames.
    pub fn drain_decode(&self) {
        while self.is_ready() {
            self.decode();
        }
    }

    pub fn result_text(&self) -> String {
        unsafe {
            let r = SherpaOnnxGetOnlineStreamResult(self.rec, self.ptr);
            if r.is_null() {
                return String::new();
            }
            let text = if (*r).text.is_null() {
                String::new()
            } else {
                CStr::from_ptr((*r).text).to_string_lossy().into_owned()
            };
            SherpaOnnxDestroyOnlineRecognizerResult(r);
            text
        }
    }

    pub fn input_finished(&self) {
        unsafe { SherpaOnnxOnlineStreamInputFinished(self.ptr) }
    }

    pub fn reset(&self) {
        unsafe { SherpaOnnxOnlineStreamReset(self.rec, self.ptr) }
    }

    pub fn is_endpoint(&self) -> bool {
        unsafe { SherpaOnnxOnlineStreamIsEndpoint(self.rec, self.ptr) != 0 }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe { SherpaOnnxDestroyOnlineStream(self.ptr) }
    }
}

/// Silence helper to keep the `c_void` import used without warnings.
#[allow(dead_code)]
type CVoid = c_void;

// ---------------------------------------------------------------------------
// Online speech denoiser (VoxLock target-speaker voice isolation) — built
// into sherpa-onnx since v2.0.1. Layouts transcribed from c-api.h.
// ---------------------------------------------------------------------------

#[repr(C)]
pub struct DenoiserGtcrnConfig {
    pub model: *const c_char,
}

#[repr(C)]
pub struct DenoiserDpdfNetConfig {
    pub model: *const c_char,
    pub attenuation_limit_db: c_float,
}

#[repr(C)]
pub struct DenoiserVoxLockConfig {
    pub enroll_model: *const c_char,
    pub chunk_model: *const c_char,
    pub voice_sample: *const c_char,
}

#[repr(C)]
pub struct DenoiserModelConfig {
    pub gtcrn: DenoiserGtcrnConfig,
    pub num_threads: c_int,
    pub debug: c_int,
    pub provider: *const c_char,
    pub dpdfnet: DenoiserDpdfNetConfig,
    pub voxlock: DenoiserVoxLockConfig,
}

#[repr(C)]
pub struct OnlineSpeechDenoiserConfig {
    pub model: DenoiserModelConfig,
}

#[repr(C)]
pub struct DenoisedAudio {
    pub samples: *const c_float,
    pub n: c_int,
    pub sample_rate: c_int,
}

pub enum OnlineSpeechDenoiser {}

unsafe extern "C" {
    fn SherpaOnnxCreateOnlineSpeechDenoiser(
        config: *const OnlineSpeechDenoiserConfig,
    ) -> *const OnlineSpeechDenoiser;
    fn SherpaOnnxDestroyOnlineSpeechDenoiser(sd: *const OnlineSpeechDenoiser);
    fn SherpaOnnxOnlineSpeechDenoiserRun(
        sd: *const OnlineSpeechDenoiser,
        samples: *const c_float,
        n: c_int,
        sample_rate: c_int,
    ) -> *const DenoisedAudio;
    fn SherpaOnnxOnlineSpeechDenoiserFlush(
        sd: *const OnlineSpeechDenoiser,
    ) -> *const DenoisedAudio;
    fn SherpaOnnxOnlineSpeechDenoiserReset(sd: *const OnlineSpeechDenoiser);
    fn SherpaOnnxOnlineSpeechDenoiserSetVoiceSample(
        sd: *const OnlineSpeechDenoiser,
        samples: *const c_float,
        n: c_int,
        sample_rate: c_int,
    ) -> c_int;
    fn SherpaOnnxDestroyDenoisedAudio(audio: *const DenoisedAudio);
}

/// Streaming voice isolation. Keeps the enrolled speaker, removes other
/// voices/noise before the recognizer hears them. `run` returns the denoised
/// samples that are ready — output trails input by the model's lookahead.
pub struct OnlineDenoiser {
    ptr: *const OnlineSpeechDenoiser,
}

impl OnlineDenoiser {
    pub fn new_voxlock(model_dir: &Path, num_threads: i32) -> Result<Self, String> {
        let enroll = CString::new(model_dir.join("voxlock_enroll.onnx").to_string_lossy().as_bytes())
            .map_err(|_| "enroll path".to_string())?;
        let chunk = CString::new(model_dir.join("voxlock_chunk_int8.onnx").to_string_lossy().as_bytes())
            .map_err(|_| "chunk path".to_string())?;
        let provider = CString::new("cpu").unwrap();
        let empty = CString::new("").unwrap();

        let config = OnlineSpeechDenoiserConfig {
            model: DenoiserModelConfig {
                gtcrn: DenoiserGtcrnConfig { model: empty.as_ptr() },
                num_threads,
                debug: 0,
                provider: provider.as_ptr(),
                dpdfnet: DenoiserDpdfNetConfig {
                    model: empty.as_ptr(),
                    attenuation_limit_db: 0.0,
                },
                voxlock: DenoiserVoxLockConfig {
                    enroll_model: enroll.as_ptr(),
                    chunk_model: chunk.as_ptr(),
                    voice_sample: empty.as_ptr(),
                },
            },
        };

        let ptr = unsafe { SherpaOnnxCreateOnlineSpeechDenoiser(&config) };
        if ptr.is_null() {
            return Err("SherpaOnnxCreateOnlineSpeechDenoiser returned null — voxlock model files missing?".into());
        }
        Ok(Self { ptr })
    }

    /// Enroll the speaker to keep. `samples` is 16 kHz mono f32 — a few
    /// seconds of clean speech is enough.
    pub fn set_voice_sample(&self, samples: &[f32]) -> bool {
        unsafe {
            SherpaOnnxOnlineSpeechDenoiserSetVoiceSample(
                self.ptr,
                samples.as_ptr(),
                samples.len() as c_int,
                TARGET_RATE_I32,
            ) == 0
        }
    }

    /// Push input samples; returns the denoised output that is ready now
    /// (usually less than the input — the model holds back its lookahead).
    pub fn run(&self, samples: &[f32]) -> Vec<f32> {
        unsafe {
            let audio = SherpaOnnxOnlineSpeechDenoiserRun(
                self.ptr,
                samples.as_ptr(),
                samples.len() as c_int,
                TARGET_RATE_I32,
            );
            copy_and_free(audio)
        }
    }

    /// End of input: drain whatever the model still holds.
    pub fn flush(&self) -> Vec<f32> {
        unsafe { copy_and_free(SherpaOnnxOnlineSpeechDenoiserFlush(self.ptr)) }
    }

    /// Reset streaming state between sessions. Enrollment is re-applied by
    /// the caller afterwards since reset semantics are undocumented.
    pub fn reset(&self) {
        unsafe { SherpaOnnxOnlineSpeechDenoiserReset(self.ptr) }
    }
}

const TARGET_RATE_I32: c_int = TARGET_SAMPLE_RATE as c_int;

unsafe fn copy_and_free(audio: *const DenoisedAudio) -> Vec<f32> {
    if audio.is_null() {
        return Vec::new();
    }
    unsafe {
        let n = (*audio).n as usize;
        let out = if n > 0 && !(*audio).samples.is_null() {
            std::slice::from_raw_parts((*audio).samples, n).to_vec()
        } else {
            Vec::new()
        };
        SherpaOnnxDestroyDenoisedAudio(audio);
        out
    }
}

impl Drop for OnlineDenoiser {
    fn drop(&mut self) {
        unsafe { SherpaOnnxDestroyOnlineSpeechDenoiser(self.ptr) }
    }
}
