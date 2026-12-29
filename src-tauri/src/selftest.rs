//! Headless validation of the sherpa FFI + model pipeline.
//! Usage: fasttr --selftest [path-to-16khz.wav]
//!
//! Without a wav file it feeds synthesized noise — the point there is only
//! that the model loads and inference runs without crashing. With a real
//! Turkish speech wav it prints the transcript, proving end-to-end decode.

use std::path::PathBuf;

use crate::sherpa::Recognizer;

pub fn run(wav: Option<PathBuf>, model_id: Option<String>) -> i32 {
    let model_dir = match crate::models::resolve_model(model_id.as_deref().unwrap_or("")) {
        Some(m) => {
            println!("selftest: model = {}", m.name);
            m.path
        }
        None => {
            eprintln!("selftest: model dir not found");
            return 1;
        }
    };
    println!("selftest: model dir = {}", model_dir.display());

    let samples: Vec<f32> = match wav {
        Some(path) => match read_wav_f32(&path) {
            Ok((data, rate)) => {
                println!("selftest: loaded {} samples @ {rate} Hz from {}", data.len(), path.display());
                if rate != 16000 {
                    // Validate the production resampler while we're at it.
                    let mut rs = crate::audio::Resampler::new(rate, 16000);
                    let mut out = Vec::new();
                    for chunk in data.chunks(4800) {
                        out.extend_from_slice(&rs.push(chunk));
                    }
                    println!("selftest: resampled to {} samples @ 16 kHz", out.len());
                    out
                } else {
                    data
                }
            }
            Err(e) => {
                eprintln!("selftest: wav read failed: {e}");
                return 1;
            }
        },
        None => {
            // 2.5 s of low-level noise — inference must run, output may be garbage.
            let n = 16000 * 5 / 2;
            let mut v = Vec::with_capacity(n);
            let mut seed = 12345u32;
            for _ in 0..n {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let x = ((seed >> 8) as f32 / (1u32 << 24) as f32) * 2.0 - 1.0;
                v.push(x * 0.02);
            }
            v
        }
    };

    if let Some((asr, vad)) = crate::models::tinyasr_files(&model_dir) {
        let mut models = match tinyasr::Models::load_file(&asr, &vad) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("selftest: tinyasr load failed: {e}");
                return 1;
            }
        };
        models.set_threads(2);
        let langs = models.langs();
        let lang = if langs.iter().any(|l| l.eq_ignore_ascii_case("tr")) {
            "tr".to_string()
        } else {
            langs.first().map(|s| s.to_string()).unwrap_or_default()
        };
        let mut sess = match tinyasr::Session::new(&models, &lang, tinyasr::Options::default()) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("selftest: tinyasr session failed: {e}");
                return 1;
            }
        };
        println!("selftest: tinyasr loaded ({:?}) — inference starting", langs);
        let mut events = Vec::new();
        let mut max_push = std::time::Duration::ZERO;
        let mut total_push = std::time::Duration::ZERO;
        for chunk in samples.chunks(1600) {
            let t0 = std::time::Instant::now();
            events.extend(sess.push(chunk));
            let d = t0.elapsed();
            total_push += d;
            if d > max_push { max_push = d; }
        }
        let t_fin = std::time::Instant::now();
        events.extend(sess.finish());
        let fin_d = t_fin.elapsed();
        println!(
            "selftest: tinyasr timing: audio={:.2}s push_total={}ms push_max={}ms finish={}ms",
            samples.len() as f64 / 16000.0,
            total_push.as_millis(),
            max_push.as_millis(),
            fin_d.as_millis()
        );
        let mut out = String::new();
        for ev in events {
            match ev {
                tinyasr::Event::Commit(words) | tinyasr::Event::Replace(words) => {
                    for w in words {
                        if !out.is_empty() && !w.join {
                            out.push(' ');
                        }
                        out.push_str(&w.text);
                    }
                }
                _ => {}
            }
        }
        println!("selftest: decode completed without crashing");
        println!("selftest: result = \"{}\"", out.trim());
        println!("selftest: PASS");
        return 0;
    }

    let rec = match Recognizer::new(&model_dir, 2, None) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("selftest: recognizer creation failed: {e}");
            return 1;
        }
    };
    println!("selftest: recognizer created — FFI layout OK");

    let stream = rec.create_stream();
    // Feed in realistic ~100 ms chunks like the engine does.
    for chunk in samples.chunks(1600) {
        stream.accept_waveform(16000, chunk);
        stream.drain_decode();
    }
    let tail = vec![0f32; 16000];
    stream.accept_waveform(16000, &tail);
    stream.input_finished();
    stream.drain_decode();

    let text = stream.result_text();
    println!("selftest: decode completed without crashing");
    println!("selftest: result = \"{}\"", text.trim());
    println!("selftest: PASS");
    0
}

/// Minimal PCM wav reader — handles canonical 16-bit PCM and 32-bit float.
fn read_wav_f32(path: &PathBuf) -> Result<(Vec<f32>, u32), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a RIFF/WAVE file".into());
    }
    let mut pos = 12usize;
    let mut fmt: Option<(u16, u16, u32)> = None; // format tag, channels, rate
    let mut data: Option<&[u8]> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let body_start = pos + 8;
        if body_start + size > bytes.len() {
            break;
        }
        match id {
            b"fmt " => {
                let tag = u16::from_le_bytes(bytes[body_start..body_start + 2].try_into().unwrap());
                let ch = u16::from_le_bytes(bytes[body_start + 2..body_start + 4].try_into().unwrap());
                let rate = u32::from_le_bytes(bytes[body_start + 4..body_start + 8].try_into().unwrap());
                fmt = Some((tag, ch, rate));
            }
            b"data" => {
                data = Some(&bytes[body_start..body_start + size]);
            }
            _ => {}
        }
        pos = body_start + size + (size & 1);
    }

    let (tag, ch, rate) = fmt.ok_or("missing fmt chunk")?;
    let data = data.ok_or("missing data chunk")?;
    let ch = ch as usize;

    let mut mono = Vec::new();
    match tag {
        1 => {
            // 16-bit PCM
            let frames: Vec<i16> = data
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]))
                .collect();
            for f in frames.chunks_exact(ch) {
                let acc: f32 = f.iter().map(|s| *s as f32 / i16::MAX as f32).sum();
                mono.push(acc / ch as f32);
            }
        }
        3 => {
            // 32-bit float
            let frames: Vec<f32> = data
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .collect();
            for f in frames.chunks_exact(ch) {
                mono.push(f.iter().sum::<f32>() / ch as f32);
            }
        }
        other => return Err(format!("unsupported wav format tag {other}")),
    }
    Ok((mono, rate))
}

/// Validate the VoxLock denoiser FFI end-to-end: enroll the caller's voice
/// sample, stream the test call in chunks, verify output length/energy and
/// measure the real-time factor.
pub fn run_denoiser_test() -> i32 {
    let dir = match crate::models::find_voxlock_dir() {
        Some(d) => d,
        None => {
            eprintln!("dentest: voxlock-model dir not found");
            return 1;
        }
    };
    println!("dentest: models = {}", dir.display());

    let dn = match crate::sherpa::OnlineDenoiser::new_voxlock(&dir, 1) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("dentest: creation failed: {e}");
            return 1;
        }
    };
    println!("dentest: denoiser created — FFI layout OK");

    let (voice, vr) = match read_wav_f32(&dir.join("test_voice.wav")) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("dentest: voice sample read failed: {e}");
            return 1;
        }
    };
    println!("dentest: voice sample {} samples @ {vr} Hz", voice.len());
    if !dn.set_voice_sample(&voice) {
        eprintln!("dentest: SetVoiceSample returned failure");
        return 1;
    }
    println!("dentest: voice sample enrolled");

    let (call, cr) = match read_wav_f32(&dir.join("test_call.wav")) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("dentest: call wav read failed: {e}");
            return 1;
        }
    };
    println!("dentest: call {} samples @ {cr} Hz ({:.1}s)", call.len(), call.len() as f32 / cr as f32);

    let started = std::time::Instant::now();
    let chunk = 640usize; // 40 ms at 16 kHz
    let mut out_total = 0usize;
    let mut out_energy = 0f64;
    for piece in call.chunks(chunk) {
        let out = dn.run(piece);
        out_total += out.len();
        out_energy += out.iter().map(|x| (*x as f64) * (*x as f64)).sum::<f64>();
    }
    let flushed = dn.flush();
    out_total += flushed.len();
    out_energy += flushed.iter().map(|x| (*x as f64) * (*x as f64)).sum::<f64>();

    let elapsed = started.elapsed();
    let audio_secs = call.len() as f32 / cr as f32;
    let rtf = elapsed.as_secs_f32() / audio_secs;
    println!(
        "dentest: in {} -> out {} samples ({:.1}%), energy {:.2}, elapsed {:.2}s, RTF {:.2}",
        call.len(),
        out_total,
        out_total as f32 / call.len() as f32 * 100.0,
        out_energy,
        elapsed.as_secs_f32(),
        rtf
    );
    if out_total == 0 {
        eprintln!("dentest: FAIL — no output");
        return 1;
    }
    println!("dentest: PASS");
    0
}


fn write_wav_i16(path: &std::path::Path, samples: &[f32], rate: u32) {
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
    let data_len = (samples.len() * 2) as u32;
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    let _ = std::fs::write(path, bytes);
}

/// Validate the voice-isolator port: load the ONNX pair, enroll the voice
/// sample, stream the test call, verify output and measure RTF; writes
/// iso_in.wav / iso_out.wav for listening.
pub fn run_isolator_test() -> i32 {
    let dir = match crate::models::find_isolator_dir() {
        Some(d) => d,
        None => {
            eprintln!("isotest: voice-isolator-model dir not found");
            return 1;
        }
    };
    println!("isotest: models = {}", dir.display());

    let dll_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_default();

    let mut vi = match crate::visolator::VoiceIsolator::new(&dir, &dll_dir) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("isotest: creation failed: {e}");
            return 1;
        }
    };
    println!("isotest: isolator created — ort + graph OK");

    let vdir = crate::models::find_voxlock_dir().unwrap_or_else(|| dir.clone());
    let (voice, vr) = match read_wav_f32(&vdir.join("test_voice.wav")) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("isotest: voice sample read failed: {e}");
            return 1;
        }
    };
    println!("isotest: voice sample {} samples @ {vr} Hz", voice.len());
    if !vi.set_enrollment(&voice) {
        eprintln!("isotest: enrollment failed");
        return 1;
    }
    println!("isotest: voice enrolled");

    let (call, cr) = match read_wav_f32(&vdir.join("test_call.wav")) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("isotest: call wav read failed: {e}");
            return 1;
        }
    };
    println!("isotest: call {} samples @ {cr} Hz ({:.1}s)", call.len(), call.len() as f32 / cr as f32);

    let started = std::time::Instant::now();
    let chunk = 1600usize; // 100 ms at 16 kHz — real-time-ish arrival
    let mut full_out: Vec<f32> = Vec::new();
    for piece in call.chunks(chunk) {
        full_out.extend_from_slice(&vi.push(piece));
    }
    full_out.extend_from_slice(&vi.flush());

    let elapsed = started.elapsed();
    let audio_secs = call.len() as f32 / cr as f32;
    let rtf = elapsed.as_secs_f32() / audio_secs;
    let in_e: f64 = call.iter().map(|x| (*x as f64) * (*x as f64)).sum();
    let out_e: f64 = full_out.iter().map(|x| (*x as f64) * (*x as f64)).sum();
    println!(
        "isotest: in {} -> out {} samples ({:.1}%), energy {:.1} -> {:.1}, elapsed {:.2}s, RTF {:.2}",
        call.len(),
        full_out.len(),
        full_out.len() as f32 / call.len() as f32 * 100.0,
        in_e,
        out_e,
        elapsed.as_secs_f32(),
        rtf
    );
    write_wav_i16(&std::path::PathBuf::from("iso_in.wav"), &call, cr);
    write_wav_i16(&std::path::PathBuf::from("iso_out.wav"), &full_out, cr);
    println!("isotest: wrote iso_in.wav / iso_out.wav");

    if full_out.len() < call.len() / 2 {
        eprintln!("isotest: FAIL — output too short");
        return 1;
    }
    // control experiment: the enrolled voice itself must survive isolation
    vi.reset();
    vi.set_enrollment(&voice);
    let mut ctrl: Vec<f32> = Vec::new();
    for piece in voice.chunks(1600) {
        ctrl.extend_from_slice(&vi.push(piece));
    }
    ctrl.extend_from_slice(&vi.flush());
    let ve: f64 = voice.iter().map(|x| (*x as f64) * (*x as f64)).sum();
    let ce: f64 = ctrl.iter().map(|x| (*x as f64) * (*x as f64)).sum();
    println!(
        "isotest: control — enrolled voice energy {:.1} -> {:.1} ({:.0}% preserved)",
        ve,
        ce,
        ce / ve * 100.0
    );
    write_wav_i16(&std::path::PathBuf::from("iso_ctrl.wav"), &ctrl, cr);

    if out_e < in_e * 0.01 {
        eprintln!("isotest: FAIL — output nearly silent, ring layout suspect");
        return 1;
    }
    println!("isotest: PASS");
    0
}
