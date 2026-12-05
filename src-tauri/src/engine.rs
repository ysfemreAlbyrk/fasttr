//! Recognition engine — owns the sherpa recognizer, the audio resampler and
//! the streaming session lifecycle. Runs on its own thread; communicates
//! with the rest of the app over plain channels (UI-agnostic).

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use ringbuf::traits::{Consumer, Observer};

use crate::audio::{Resampler, TARGET_SAMPLE_RATE};
use crate::sherpa::Recognizer;

#[derive(Debug, Clone)]
pub enum EngineEvent {
    /// Live transcript while speaking (committed segments + in-progress).
    Partial(String),
    /// Final transcript, ready for injection.
    Final(String),
    /// Microphone level 0.0..=1.0, emitted ~30×/s while listening.
    Level(f32),
    /// Model finished loading (or failed).
    ModelReady(Result<(), String>),
    /// Calibration capture finished — true means the voice profile was written.
    CalibrationDone(bool),
}

#[derive(Debug, Clone)]
pub enum EngineCommand {
    StartSession { app: String },
    /// Finalize: consume everything captured so far, flush, emit Final.
    StopSession,
    /// Abort without emitting a final transcript.
    CancelSession,
    /// Hot-swap the recognition model — drops any active session.
    ReloadModel(PathBuf),
    /// Switch the isolation backend ("off" | "voxlock" | "isolator"), no restart.
    SetIsolationEngine(String),
    /// Live-update the personal dictionary.
    SetDictionary(Vec<DictEntry>),
    /// Live-update per-app profiles.
    SetAppProfiles(Vec<AppProfile>),
    /// Record ~6 s of raw mic audio and rebuild the voice profile.
    StartCalibration,
    /// Drop the in-memory enrollment (file deletion happens in main).
    ClearEnrollment,
    /// Switch model only if the path differs from the loaded one.
    EnsureModel(PathBuf),
    Shutdown,
}

use crate::config::{AppProfile, DictEntry};

pub struct EngineHandle {
    pub cmd_tx: Sender<EngineCommand>,
    pub thread: Option<thread::JoinHandle<()>>,
}

pub struct VoiceIsolationSetup {
    /// "off" | "voxlock" | "isolator"
    pub engine: String,
    pub voxlock_dir: Option<PathBuf>,
    pub isolator_dir: Option<PathBuf>,
    /// Raw f32le 16 kHz mono enrollment samples; written after enough of the
    /// user's speech has been captured.
    pub enrollment_file: PathBuf,
}

pub fn spawn(
    model_dir: PathBuf,
    audio_cons: ringbuf::HeapCons<f32>,
    input_sample_rate: u32,
    event_tx: Sender<EngineEvent>,
    vi: VoiceIsolationSetup,
    dict: Vec<DictEntry>,
    profiles: Vec<AppProfile>,
) -> EngineHandle {
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    let thread = thread::spawn(move || {
        run(model_dir, audio_cons, input_sample_rate, cmd_rx, event_tx, vi, dict, profiles);
    });
    EngineHandle {
        cmd_tx,
        thread: Some(thread),
    }
}

struct Session {
    committed: String,
    last_emitted: String,
    started: Instant,
    app: String,
}

fn load_enrollment(path: &std::path::Path) -> Option<Vec<f32>> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() < 4 * TARGET_SAMPLE_RATE as usize {
        return None; // want at least ~1 s of samples
    }
    Some(
        bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect(),
    )
}

/// Pick the loudest continuous 3.5 s window and persist it as raw f32le —
/// that becomes the voice VoxLock keeps in every future session.
fn finalize_enrollment(capture: &[f32], path: &std::path::Path) -> bool {
    let rate = TARGET_SAMPLE_RATE as usize;
    if capture.len() < rate * 4 {
        return false;
    }
    let win = (rate as f32 * 3.5) as usize;
    let hop = rate / 4;
    let mut best = 0usize;
    let mut best_e = 0f32;
    let mut i = 0usize;
    while i + win <= capture.len() {
        let e: f32 = capture[i..i + win].iter().map(|x| x * x).sum::<f32>() / win as f32;
        if e > best_e {
            best_e = e;
            best = i;
        }
        i += hop;
    }
    if best_e < 1e-5 {
        return false; // silence — nothing worth enrolling
    }
    let slice = &capture[best..best + win];
    let bytes: Vec<u8> = slice.iter().flat_map(|f| f.to_le_bytes()).collect();
    if std::fs::write(path, bytes).is_ok() {
        eprintln!("[engine] ses profili kaydedildi (enerji {:.4})", best_e);
        true
    } else {
        false
    }
}

/// Either isolation backend, behind one small interface.
enum Isolator {
    VoxLock(crate::sherpa::OnlineDenoiser),
    Vi(crate::visolator::VoiceIsolator),
}

impl Isolator {
    fn reset(&mut self) {
        match self {
            Isolator::VoxLock(d) => d.reset(),
            Isolator::Vi(v) => v.reset(),
        }
    }
    fn set_voice_sample(&mut self, clip: &[f32]) -> bool {
        match self {
            Isolator::VoxLock(d) => d.set_voice_sample(clip),
            Isolator::Vi(v) => v.set_enrollment(clip),
        }
    }
    fn run(&mut self, samples: &[f32]) -> Vec<f32> {
        match self {
            Isolator::VoxLock(d) => d.run(samples),
            Isolator::Vi(v) => v.push(samples),
        }
    }
    fn flush(&mut self) -> Vec<f32> {
        match self {
            Isolator::VoxLock(d) => d.flush(),
            Isolator::Vi(v) => v.flush(),
        }
    }
}

fn create_isolator(engine: &str, vi: &VoiceIsolationSetup) -> Option<Isolator> {
    match engine {
        "voxlock" => {
            let dir = vi.voxlock_dir.as_deref()?;
            match crate::sherpa::OnlineDenoiser::new_voxlock(dir, 1) {
                Ok(d) => {
                    eprintln!("[engine] voxlock ses izolasyonu hazır");
                    Some(Isolator::VoxLock(d))
                }
                Err(err) => {
                    eprintln!("[engine] voxlock yüklenemedi: {err}");
                    None
                }
            }
        }
        "isolator" => {
            let dir = vi.isolator_dir.as_deref()?;
            let dll_dir = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.to_path_buf()))
                .unwrap_or_default();
            match crate::visolator::VoiceIsolator::new(dir, &dll_dir) {
                Ok(v) => {
                    eprintln!("[engine] voice-isolator hazır");
                    Some(Isolator::Vi(v))
                }
                Err(err) => {
                    eprintln!("[engine] voice-isolator yüklenemedi: {err}");
                    None
                }
            }
        }
        _ => None,
    }
}

/// All hotword phrases, app scope ignored — biasing a word the user never
/// says is harmless, and baking them all in avoids per-session rebuilds.
fn hotwords_text(entries: &[DictEntry]) -> Option<String> {
    let mut seen = std::collections::HashSet::new();
    let mut lines = Vec::new();
    for e in entries.iter().filter(|e| e.kind == "hotword") {
        let p = e.phrase.trim();
        if !p.is_empty() && seen.insert(p.to_lowercase()) {
            lines.push(p.to_string());
        }
    }
    if lines.is_empty() { None } else { Some(lines.join("\n")) }
}

/// Case-insensitive replace-all of FROM with TO (replacement casing kept).
fn replace_ci(haystack: &str, from: &str, to: &str) -> String {
    if from.is_empty() { return haystack.to_string(); }
    let hay_low = haystack.to_lowercase();
    let needle = from.to_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut pos = 0usize;
    while let Some(idx) = hay_low[pos..].find(&needle) {
        let abs = pos + idx;
        out.push_str(&haystack[pos..abs]);
        out.push_str(to);
        pos = abs + needle.len();
    }
    out.push_str(&haystack[pos..]);
    out
}

/// Apply the user's replacement rules: app-scoped first, then global,
/// longest phrases first so specific rules win.
fn apply_replacements(text: &str, app: &str, entries: &[DictEntry]) -> String {
    let app_low = app.to_lowercase();
    let mut rules: Vec<&DictEntry> = entries
        .iter()
        .filter(|e| e.kind == "replace" && !e.phrase.trim().is_empty())
        .filter(|e| e.app.trim().is_empty() || (!app_low.is_empty() && app_low.contains(&e.app.trim().to_lowercase())))
        .collect();
    rules.sort_by_key(|e| std::cmp::Reverse(e.phrase.len()));
    let mut out = text.to_string();
    for r in rules {
        out = replace_ci(&out, r.phrase.trim(), &r.replacement);
    }
    out
}

/// First profile whose app needle matches the exe name (case-insensitive).
fn match_profile<'a>(exe: &str, profiles: &'a [AppProfile]) -> Option<&'a AppProfile> {
    let exe_low = exe.to_lowercase();
    if exe_low.is_empty() {
        return None;
    }
    profiles
        .iter()
        .find(|p| !p.app.trim().is_empty() && exe_low.contains(&p.app.trim().to_lowercase()))
}

fn run(
    model_dir: PathBuf,
    mut audio_cons: ringbuf::HeapCons<f32>,
    input_rate: u32,
    cmd_rx: Receiver<EngineCommand>,
    event_tx: Sender<EngineEvent>,
    vi: VoiceIsolationSetup,
    dict: Vec<DictEntry>,
    profiles: Vec<AppProfile>,
) {
    let mut dict_entries = dict;
    let mut app_profiles = profiles;
    let mut hw_text = hotwords_text(&dict_entries);
    // Load the model up-front — the encoder is ~70 MB and takes a moment.
    let mut recognizer = match Recognizer::new(&model_dir, 2, hw_text.as_deref()) {
        Ok(r) => {
            let _ = event_tx.send(EngineEvent::ModelReady(Ok(())));
            Some(r)
        }
        Err(e) => {
            let _ = event_tx.send(EngineEvent::ModelReady(Err(e)));
            None
        }
    };

    let mut cur_model_dir = model_dir.clone();
    let mut iso_engine = vi.engine.clone();
    let mut enrollment = load_enrollment(&vi.enrollment_file);
    let mut denoiser = create_isolator(&iso_engine, &vi);
    let mut denoiser_engine = iso_engine.clone();
    // Calibration: raw 16 kHz capture with a deadline, no hotkey needed.
    let mut calibration: Option<(Vec<f32>, Instant)> = None;
    if denoiser.is_some() && enrollment.is_none() {
        eprintln!("[engine] ses profili yok — ilk diktelerden otomatik oluşturulacak");
    }
    // Accumulates the user's raw speech until there is enough to enroll.
    let mut capture: Vec<f32> = Vec::new();
    let mut capturing = denoiser.is_some() && enrollment.is_none();

    let mut resampler = Resampler::new(input_rate, TARGET_SAMPLE_RATE);
    let mut session: Option<Session> = None;
    let mut stream: Option<crate::sherpa::Stream> = None;
    let mut pcm_buf = vec![0f32; 8192];
    let mut pending_16k: Vec<f32> = Vec::new();
    let mut level: f32 = 0.0;
    let mut last_level_emit = Instant::now();

    loop {
        // --- handle commands ---------------------------------------------
        let mut stop = false;
        let mut cancel = false;
        loop {
            match cmd_rx.try_recv() {
                Ok(EngineCommand::StartSession { app }) => {
                    // Per-app isolation override — resolved fresh each session.
                    let effective_iso = match_profile(&app, &app_profiles)
                        .filter(|p| !p.isolation_engine.trim().is_empty())
                        .map(|p| p.isolation_engine.trim().to_string())
                        .unwrap_or_else(|| iso_engine.clone());
                    if effective_iso != denoiser_engine {
                        denoiser = create_isolator(&effective_iso, &vi);
                        denoiser_engine = effective_iso.clone();
                        capturing = denoiser.is_some() && enrollment.is_none();
                        eprintln!("[engine] izolasyon (uygulama profili): {effective_iso}");
                    }
                    if let Some(rec) = &recognizer {
                        resampler.reset();
                        // Drop audio captured while idle.
                        let n = audio_cons.occupied_len();
                        if n > 0 {
                            let mut dump = vec![0f32; n];
                            let _ = audio_cons.pop_slice(&mut dump);
                        }
                        pending_16k.clear();
                        if let Some(dn) = &mut denoiser {
                            dn.reset();
                            if let Some(enr) = &enrollment {
                                if !dn.set_voice_sample(enr) {
                                    eprintln!("[engine] voice sample uygulanamadı");
                                }
                            }
                        }
                        stream = Some(rec.create_stream());
                        session = Some(Session {
                            committed: String::new(),
                            last_emitted: String::new(),
                            started: Instant::now(),
                            app: app.clone(),
                        });
                    }
                }
                Ok(EngineCommand::StopSession) => stop = true,
                Ok(EngineCommand::CancelSession) => cancel = true,
                Ok(EngineCommand::ReloadModel(path)) => {
                    // Drop any active session without emitting a final result —
                    // the decoder state belongs to the old model anyway.
                    stream = None;
                    session = None;
                    pending_16k.clear();
                    recognizer = None; // free the old encoder before allocating
                    match Recognizer::new(&path, 2, hw_text.as_deref()) {
                        Ok(r) => {
                            recognizer = Some(r);
                            cur_model_dir = path.clone();
                            let _ = event_tx.send(EngineEvent::ModelReady(Ok(())));
                            eprintln!("[engine] model değiştirildi: {}", path.display());
                        }
                        Err(e) => {
                            let _ = event_tx.send(EngineEvent::ModelReady(Err(e)));
                        }
                    }
                }
                Ok(EngineCommand::SetIsolationEngine(name)) => {
                    iso_engine = name;
                    denoiser = create_isolator(&iso_engine, &vi);
                    capturing = denoiser.is_some() && enrollment.is_none();
                }
                Ok(EngineCommand::SetDictionary(entries)) => {
                    let new_hw = hotwords_text(&entries);
                    dict_entries = entries;
                    if new_hw != hw_text {
                        hw_text = new_hw;
                        // Hotwords are baked into the recognizer — rebuild it.
                        stream = None;
                        session = None;
                        recognizer = None;
                        match Recognizer::new(&cur_model_dir, 2, hw_text.as_deref()) {
                            Ok(r) => {
                                recognizer = Some(r);
                                let _ = event_tx.send(EngineEvent::ModelReady(Ok(())));
                                eprintln!("[engine] sözlük uygulandı (hotwords güncel)");
                            }
                            Err(e) => {
                                let _ = event_tx.send(EngineEvent::ModelReady(Err(e)));
                            }
                        }
                    }
                }
                Ok(EngineCommand::SetAppProfiles(p)) => {
                    app_profiles = p;
                }
                Ok(EngineCommand::StartCalibration) => {
                    calibration = Some((Vec::new(), Instant::now()));
                    eprintln!("[engine] kalibrasyon başladı — 6 sn konuş");
                }
                Ok(EngineCommand::ClearEnrollment) => {
                    enrollment = None;
                    capturing = denoiser.is_some();
                    eprintln!("[engine] ses profili sıfırlandı");
                }
                Ok(EngineCommand::EnsureModel(path)) => {
                    if path != cur_model_dir {
                        stream = None;
                        session = None;
                        pending_16k.clear();
                        recognizer = None;
                        match Recognizer::new(&path, 2, hw_text.as_deref()) {
                            Ok(r) => {
                                recognizer = Some(r);
                                cur_model_dir = path.clone();
                                let _ = event_tx.send(EngineEvent::ModelReady(Ok(())));
                                eprintln!("[engine] model (uygulama profili): {}", path.display());
                            }
                            Err(e) => {
                                let _ = event_tx.send(EngineEvent::ModelReady(Err(e)));
                            }
                        }
                    }
                }
                Ok(EngineCommand::Shutdown) => return,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }

        // --- pump audio ----------------------------------------------------
        if (session.is_some() || calibration.is_some()) && !cancel {
            let mut got_any = false;
            loop {
                let n = audio_cons.pop_slice(&mut pcm_buf);
                if n == 0 {
                    break;
                }
                got_any = true;
                let out = resampler.push(&pcm_buf[..n]);
                pending_16k.extend_from_slice(&out);
                if n < pcm_buf.len() {
                    break;
                }
            }

            if !pending_16k.is_empty() {
                // RMS for the level meter.
                let sum: f32 = pending_16k.iter().map(|s| s * s).sum();
                let rms = (sum / pending_16k.len() as f32).sqrt();
                // Perceptual scaling — speech RMS typically peaks around .1–.3.
                level = (rms * 5.0).min(1.0);

                if capturing && capture.len() < TARGET_SAMPLE_RATE as usize * 15 {
                    capture.extend_from_slice(&pending_16k);
                }
                if let Some((buf, _)) = &mut calibration {
                    if buf.len() < TARGET_SAMPLE_RATE as usize * 8 {
                        buf.extend_from_slice(&pending_16k);
                    }
                }
                if let Some(st) = &stream {
                    if let Some(dn) = &mut denoiser {
                        let out = dn.run(&pending_16k);
                        if !out.is_empty() {
                            st.accept_waveform(TARGET_SAMPLE_RATE as i32, &out);
                        }
                    } else {
                        st.accept_waveform(TARGET_SAMPLE_RATE as i32, &pending_16k);
                    }
                    st.drain_decode();
                }
                pending_16k.clear();
            } else if !got_any {
                level *= 0.85; // decay toward silence
            }

            // Endpoint accumulation: sherpa segments on long pauses; keep the
            // finished segments so nothing is lost mid-dictation.
            if let (Some(st), Some(sess)) = (&stream, &mut session) {
                if st.is_endpoint() {
                    let seg = st.result_text();
                    if !seg.trim().is_empty() {
                        if !sess.committed.is_empty() && !sess.committed.ends_with(' ') {
                            sess.committed.push(' ');
                        }
                        sess.committed.push_str(seg.trim());
                    }
                    st.reset();
                }

                let live = st.result_text();
                let full = join_segments(&sess.committed, &live);
                if full != sess.last_emitted {
                    sess.last_emitted = full.clone();
                    let _ = event_tx.send(EngineEvent::Partial(full));
                }
            }

            if last_level_emit.elapsed() >= Duration::from_millis(33) {
                last_level_emit = Instant::now();
                let _ = event_tx.send(EngineEvent::Level(level));
            }
        }

        // --- finalize ------------------------------------------------------
        if stop {
            if let (Some(st), Some(sess)) = (stream.take(), session.take()) {
                // Give cpal's in-flight buffers a beat, then drain the tail.
                thread::sleep(Duration::from_millis(40));
                loop {
                    let n = audio_cons.pop_slice(&mut pcm_buf);
                    if n == 0 {
                        break;
                    }
                    let out = resampler.push(&pcm_buf[..n]);
                    pending_16k.extend_from_slice(&out);
                }
                if capturing && capture.len() < TARGET_SAMPLE_RATE as usize * 15 {
                    capture.extend_from_slice(&pending_16k);
                }
                if let Some((buf, _)) = &mut calibration {
                    if buf.len() < TARGET_SAMPLE_RATE as usize * 8 {
                        buf.extend_from_slice(&pending_16k);
                    }
                }
                if let Some(dn) = &mut denoiser {
                    // Push the tail through, then drain what the model still
                    // holds back — otherwise the last ~100 ms never arrive.
                    if !pending_16k.is_empty() {
                        let out = dn.run(&pending_16k);
                        if !out.is_empty() {
                            st.accept_waveform(TARGET_SAMPLE_RATE as i32, &out);
                        }
                        pending_16k.clear();
                    }
                    let flushed = dn.flush();
                    if !flushed.is_empty() {
                        st.accept_waveform(TARGET_SAMPLE_RATE as i32, &flushed);
                    }
                } else if !pending_16k.is_empty() {
                    st.accept_waveform(TARGET_SAMPLE_RATE as i32, &pending_16k);
                    pending_16k.clear();
                }
                // Trailing silence + input_finished, per the model's README.
                let tail = vec![0f32; TARGET_SAMPLE_RATE as usize / 2];
                st.accept_waveform(TARGET_SAMPLE_RATE as i32, &tail);
                st.input_finished();
                st.drain_decode();

                let live = st.result_text();
                let full = join_segments(&sess.committed, &live);
                let fixed = apply_replacements(full.trim(), &sess.app, &dict_entries);
                let _ = event_tx.send(EngineEvent::Final(fixed));
            } else {
                // No live session — e.g. the recognizer was mid-rebuild when
                // StartSession arrived. Still emit Final: without it the UI
                // state machine wedges in Finalizing and every later
                // dictation silently dies until restart.
                let _ = event_tx.send(EngineEvent::Final(String::new()));
            }
            // Enrollment harvest: enough speech accumulated → write the voice
            // profile once, use it for every future session.
            if capturing {
                if finalize_enrollment(&capture, &vi.enrollment_file) {
                    enrollment = load_enrollment(&vi.enrollment_file);
                    capturing = false;
                    capture.clear();
                }
            }
            level = 0.0;
        }

        // Calibration deadline: 6 s of speech → harvest the voice profile.
        let calib_due = matches!(&calibration, Some((_, started)) if started.elapsed() >= Duration::from_secs(6));
        if calib_due {
            if let Some((buf, _)) = calibration.take() {
                let ok = finalize_enrollment(&buf, &vi.enrollment_file);
                if ok {
                    enrollment = load_enrollment(&vi.enrollment_file);
                    if let (Some(dn), Some(enr)) = (&mut denoiser, &enrollment) {
                        dn.set_voice_sample(enr);
                    }
                    capturing = false;
                    capture.clear();
                }
                let _ = event_tx.send(EngineEvent::CalibrationDone(ok));
                eprintln!("[engine] kalibrasyon {}", if ok { "tamam" } else { "başarısız (sessiz?)" });
            }
        }

        if cancel {
            stream = None;
            session = None;
            pending_16k.clear();
            level = 0.0;
        }

        thread::sleep(Duration::from_millis(12));
    }
}

fn join_segments(committed: &str, live: &str) -> String {
    let live = live.trim();
    if committed.is_empty() {
        live.to_string()
    } else if live.is_empty() {
        committed.to_string()
    } else {
        format!("{} {}", committed.trim_end(), live)
    }
}
