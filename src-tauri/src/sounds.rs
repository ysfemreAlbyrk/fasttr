//! Subtle audio cues for recording start/stop — synthesized in memory and
//! played with platform-native sound output (no assets, no extra dependencies).
fn synth_wav(freqs: &[(f32, f32)], duration_ms: u32) -> Vec<u8> {
    // gliding sine blips: (start_hz, end_hz) segments concatenated
    let rate = 22050u32;
    let total = (rate as u64 * duration_ms as u64 / 1000) as usize;
    let mut samples = Vec::with_capacity(total);
    let mut phase = 0.0f32;
    let seg_len = total / freqs.len().max(1);
    for (si, (f0, f1)) in freqs.iter().enumerate() {
        let n = if si == freqs.len() - 1 {
            total - seg_len * (freqs.len() - 1)
        } else {
            seg_len
        };
        for i in 0..n {
            let t = i as f32 / n as f32;
            let f = f0 + (f1 - f0) * t;
            phase += 2.0 * std::f32::consts::PI * f / rate as f32;
            // envelope: fast attack, smooth exponential-ish release
            let env = attack_decay(t);
            samples.push((phase.sin() * env * 0.32 * i16::MAX as f32) as i16);
        }
    }
    // build canonical WAV container
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}
fn attack_decay(t: f32) -> f32 {
    let attack = 0.12f32;
    if t < attack {
        t / attack
    } else {
        let x = (t - attack) / (1.0 - attack);
        (1.0 - x).powf(1.6)
    }
}
#[cfg(windows)]
fn play(bytes: &[u8]) {
    use windows::core::PCWSTR;
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    unsafe {
        let _ = PlaySoundW(
            PCWSTR(bytes.as_ptr() as *const u16),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

/// afplay is a built-in macOS tool — write the synth wav once, reuse.
/// Subprocess latency is fine for UI feedback (not on the dictation path).
#[cfg(target_os = "macos")]
fn play(bytes: &[u8]) {
    let path = crate::platform::config_dir().join(format!("snd-{}.wav", bytes.len()));
    if !path.exists() {
        let _ = std::fs::create_dir_all(crate::platform::config_dir());
        if std::fs::write(&path, bytes).is_err() {
            return;
        }
    }
    let _ = std::process::Command::new("afplay").arg(&path).spawn();
}

#[cfg(not(any(windows, target_os = "macos")))]
fn play(_bytes: &[u8]) {}
/// Warm two-note rise — "listening started".
pub fn play_start() {
    play(&synth_wav(&[(520.0, 780.0)], 110));
}
/// Gentle fall — "listening stopped".
pub fn play_stop() {
    play(&synth_wav(&[(700.0, 500.0)], 130));
}
/// Tiny high tick — text inserted.
pub fn play_done() {
    play(&synth_wav(&[(990.0, 1180.0)], 70));
}

#[cfg(test)]
mod tests {
    use super::synth_wav;

    #[test]
    fn synth_wav_writes_valid_pcm_container() {
        let wav = synth_wav(&[(440.0, 440.0)], 100);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert!(wav.len() > 44);
    }
}
