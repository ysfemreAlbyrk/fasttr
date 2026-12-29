//! Discovery of sherpa-onnx transducer model directories.
//!
//! A valid model dir contains the quartet every streaming zipformer
//! transducer needs: tokens.txt + encoder/decoder/joiner int8 onnx files.
//! We scan the executable's ancestor directories (covers the project layout
//! target/debug/fasttr.exe → project root) plus the app-data model folder.
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use crate::config::AppConfig;
#[derive(Debug, Clone)]
pub struct ModelInfo {
    pub path: PathBuf,
    /// Directory name — the stable identifier stored in config.
    pub id: String,
    /// Display name — from the model's own config.json when present.
    pub name: String,
}
/// Locate TinyASR runtime files inside a model directory: the uncompressed
/// recognizer (`*.tzf`) and the Silero VAD ONNX. TinyASR models ship as
/// `.tzf.gz` on HF; the downloader gunzips them in place.
pub fn tinyasr_files(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let vad = dir.join("silero_vad.onnx");
    if !vad.exists() {
        return None;
    }
    let preferred = dir.join("model.tzf");
    if preferred.exists() {
        return Some((preferred, vad));
    }
    let rd = fs::read_dir(dir).ok()?;
    for e in rd.flatten() {
        let p = e.path();
        if p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("tzf")) {
            return Some((p, vad));
        }
    }
    None
}
/// Optional `tinypar` paragraph model (`*.tpar`) in a TinyASR directory.
pub fn tinyasr_para_file(dir: &Path) -> Option<PathBuf> {
    let rd = fs::read_dir(dir).ok()?;
    for e in rd.flatten() {
        let p = e.path();
        if p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("tpar")) {
            return Some(p);
        }
    }
    None
}
pub fn is_model_dir(p: &Path) -> bool {
    let sherpa = p.join("tokens.txt").exists()
        && p.join("encoder.int8.onnx").exists()
        && p.join("decoder.int8.onnx").exists()
        && p.join("joiner.int8.onnx").exists();
    sherpa || tinyasr_files(p).is_some()
}
fn load_info(dir: &Path) -> ModelInfo {
    let id = dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "model".to_string());
    // Prefer the model's own self-description.
    let name = fs::read_to_string(dir.join("config.json"))
        .ok()
        .and_then(|text| {
            serde_json::from_str::<serde_json::Value>(&text)
                .ok()?
                .get("model_name")?
                .as_str()
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| {
            if tinyasr_files(dir).is_some() && id == "tinyasr-tr" {
                "TinyASR Türkçe".to_string()
            } else {
                id.clone()
            }
        });
    ModelInfo {
        path: dir.to_path_buf(),
        id,
        name,
    }
}
pub fn discover_models() -> Vec<ModelInfo> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        let mut p = exe.parent();
        for _ in 0..5 {
            if let Some(dir) = p {
                roots.push(dir.to_path_buf());
                p = dir.parent();
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }
    roots.push(AppConfig::config_dir().join("models"));
    roots.push(AppConfig::config_dir().join("models"));
    let mut found = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for root in roots {
        let mut candidates = vec![root.clone()];
        if let Ok(rd) = fs::read_dir(&root) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    candidates.push(p);
                }
            }
        }
        for c in candidates {
            if is_model_dir(&c) {
                let key = c.to_string_lossy().to_lowercase();
                if seen.insert(key) {
                    found.push(load_info(&c));
                }
            }
        }
    }
    found
}
/// Resolve which model to use: the configured id if it still exists,
/// otherwise auto-pick — preferring a dev-tuned model when present.
pub fn resolve_model(configured: &str) -> Option<ModelInfo> {
    let models = discover_models();
    if models.is_empty() {
        return None;
    }
    if !configured.is_empty() {
        if let Some(m) = models.iter().find(|m| m.id == configured) {
            return Some(m.clone());
        }
        // Tolerate full paths stored by older versions.
        if let Some(m) = models
            .iter()
            .find(|m| m.path.to_string_lossy() == configured)
        {
            return Some(m.clone());
        }
    }
    if let Some(m) = models.iter().find(|m| m.id.contains("devs")) {
        return Some(m.clone());
    }
    models.into_iter().next()
}
/// Locate the VoxLock voice-isolation model directory (enroll + chunk onnx)
/// using the same exe-relative search as STT models.
pub fn find_isolator_dir() -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        let mut p = exe.parent();
        for _ in 0..5 {
            if let Some(dir) = p {
                roots.push(dir.to_path_buf());
                p = dir.parent();
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }
    roots.push(AppConfig::config_dir().join("models"));
    for root in roots {
        let direct = root.join("voice-isolator-model");
        if direct.join("step.onnx").exists() && direct.join("enroll.onnx").exists() {
            return Some(direct);
        }
        if let Ok(rd) = fs::read_dir(&root) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir()
                    && p.file_name().map(|n| n.to_string_lossy().contains("voice-isolator")).unwrap_or(false)
                    && p.join("step.onnx").exists()
                {
                    return Some(p);
                }
            }
        }
    }
    None
}
pub fn find_voxlock_dir() -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        let mut p = exe.parent();
        for _ in 0..5 {
            if let Some(dir) = p {
                roots.push(dir.to_path_buf());
                p = dir.parent();
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }
    roots.push(AppConfig::config_dir().join("models"));
    for root in roots {
        let mut candidates = vec![root.join("voxlock-model")];
        if let Ok(rd) = fs::read_dir(&root) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() && p.file_name().map(|n| n.to_string_lossy().contains("voxlock")).unwrap_or(false) {
                    candidates.push(p);
                }
            }
        }
        for c in candidates {
            if c.join("voxlock_enroll.onnx").exists() && c.join("voxlock_chunk_int8.onnx").exists() {
                return Some(c);
            }
        }
    }
    None
}
// ---------------------------------------------------------------------------
// Hugging Face model catalog + downloads
// ---------------------------------------------------------------------------
/// One downloadable model bundle. `files` maps remote repo path → local name.
pub struct CatalogEntry {
    pub id: &'static str,
    pub kind: &'static str, // "stt" | "iso"
    pub label: &'static str,
    pub desc: &'static str,
    pub repo: &'static str,
    pub files: &'static [(&'static str, &'static str)],
    pub approx_mb: u32,
}
pub fn catalog() -> &'static [CatalogEntry] {
    static ENTRIES: &[CatalogEntry] = &[
        CatalogEntry {
            id: "turkish-stt-66m-v2",
            kind: "stt",
            label: "Turkish STT 66M v2",
            desc: "mihuai zipformer2 transducer — dengeli varsayılan",
            repo: "mihuai/turkish-stt-66m-v2",
            files: &[
                ("encoder.int8.onnx", "encoder.int8.onnx"),
                ("decoder.int8.onnx", "decoder.int8.onnx"),
                ("joiner.int8.onnx", "joiner.int8.onnx"),
                ("tokens.txt", "tokens.txt"),
                ("bpe.model", "bpe.model"),
                ("config.json", "config.json"),
                ("LICENSE", "LICENSE"),
                ("README.md", "README.md"),
            ],
            approx_mb: 72,
        },
        CatalogEntry {
            id: "turkish-stt-devs",
            kind: "stt",
            label: "Turkish STT Devs",
            desc: "geliştirici dili + teknik terimlere ayarlı varyant",
            repo: "mihuai/turkish-stt-devs",
            files: &[
                ("encoder.int8.onnx", "encoder.int8.onnx"),
                ("decoder.int8.onnx", "decoder.int8.onnx"),
                ("joiner.int8.onnx", "joiner.int8.onnx"),
                ("tokens.txt", "tokens.txt"),
                ("bpe.vocab", "bpe.vocab"),
                ("config.json", "config.json"),
                ("LICENSE", "LICENSE"),
                ("README.md", "README.md"),
            ],
            approx_mb: 72,
        },
        CatalogEntry {
            id: "tinyasr-tr",
            kind: "stt",
            label: "TinyASR Türkçe",
            desc: "Telegram Messenger tinyasr — INT4, tr + az, düşük RAM",
            repo: "TelegramMessenger/TinyASR",
            files: &[
                ("models/tr-az.tzf.gz", "tr-az.tzf"),
                ("models/silero_vad.onnx.gz", "silero_vad.onnx"),
                ("models/tinypar.tpar.gz", "tinypar.tpar"),
            ],
            approx_mb: 32,
        },
        CatalogEntry {
            id: "voxlock-model",
            kind: "iso",
            label: "VoxLock",
            desc: "hedef konuşmacı izolasyonu — referans implementasyon",
            repo: "arbazsiddiqui/voxlock",
            files: &[
                ("onnx/chunk_int8.onnx", "voxlock_chunk_int8.onnx"),
                ("onnx/enroll.onnx", "voxlock_enroll.onnx"),
                ("LICENSE", "LICENSE"),
            ],
            approx_mb: 79,
        },
        CatalogEntry {
            id: "voice-isolator-model",
            kind: "iso",
            label: "Voice Isolator",
            desc: "scicom-intl cpu varyantı — daha hafif ve hızlı (önerilen)",
            repo: "Scicom-intl/voice-isolator-cpu",
            files: &[
                ("int8/step.onnx", "step.onnx"),
                ("int8/enroll.onnx", "enroll.onnx"),
                ("int8/config.json", "config.json"),
            ],
            approx_mb: 28,
        },
    ];
    ENTRIES
}
/// Download destination: %APPDATA%/fasttr/models/<id>.
pub fn download_dir(id: &str) -> PathBuf {
    AppConfig::config_dir().join("models").join(id)
}
/// Whether a catalog entry is already usable — checks every resolver path,
/// not just the download dir, so exe-adjacent installs count too.
pub fn entry_installed(entry: &CatalogEntry) -> bool {
    match entry.id {
        "voxlock-model" => find_voxlock_dir().is_some(),
        "voice-isolator-model" => find_isolator_dir().is_some(),
        _ => discover_models().iter().any(|m| m.id == entry.id),
    }
}
static DL_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static DL_CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn hf_url(repo: &str, file: &str) -> String {
    format!("https://huggingface.co/{repo}/resolve/main/{file}")
}
/// Content-Length of a resolve URL after redirects; 0 when unknown.
fn head_size(url: &str) -> u64 {
    let out = crate::platform::quiet(
        std::process::Command::new(crate::platform::curl_cmd()).args(["-sIL", url]),
    )
    .output();
    let Ok(out) = out else { return 0 };
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .filter(|l| l.to_ascii_lowercase().starts_with("content-length:"))
        .last()
        .and_then(|l| l.split(':').nth(1)?.trim().parse().ok())
        .unwrap_or(0)
}
fn emit_progress(app: &tauri::AppHandle, v: serde_json::Value) {
    use tauri::Emitter;
    let _ = app.emit("fasttr://model-dl", v);
}
/// Kick off a catalog download on a background thread.
/// Progress lands on the `fasttr://model-dl` event.
pub fn download_model(app: tauri::AppHandle, id: &str) -> Result<(), String> {
    let entry = catalog()
        .iter()
        .find(|e| e.id == id)
        .ok_or_else(|| "bilinmeyen model".to_string())?;
    if entry_installed(entry) {
        return Err("zaten yüklü".to_string());
    }
    if DL_ACTIVE.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return Err("başka bir indirme sürüyor".to_string());
    }
    DL_CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
    let app2 = app.clone();
    std::thread::spawn(move || {
        run_download(&app2, entry);
        DL_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst);
    });
    Ok(())
}
pub fn cancel_download() {
    DL_CANCEL.store(true, std::sync::atomic::Ordering::SeqCst);
}
fn cancelled() -> bool {
    DL_CANCEL.load(std::sync::atomic::Ordering::SeqCst)
}
fn run_download(app: &tauri::AppHandle, entry: &'static CatalogEntry) {
    let fail = |msg: String| {
        eprintln!("[dl] {}: {}", entry.id, msg);
        emit_progress(
            app,
            serde_json::json!({"id": entry.id, "done": true, "ok": false, "error": msg}),
        );
    };
    let dir = download_dir(entry.id);
    if let Err(e) = fs::create_dir_all(&dir) {
        return fail(format!("klasör açılamadı: {e}"));
    }
    // Resolve total sizes up-front so the bar is accurate end-to-end.
    let mut sizes = Vec::with_capacity(entry.files.len());
    let mut total: u64 = 0;
    for (remote, _) in entry.files {
        if cancelled() {
            return fail("iptal edildi".to_string());
        }
        let s = head_size(&hf_url(entry.repo, remote));
        sizes.push(s);
        total += s;
    }
    let mut done_bytes: u64 = 0;
    for (i, (remote, local)) in entry.files.iter().enumerate() {
        if cancelled() {
            return fail("iptal edildi".to_string());
        }
        let dest = dir.join(local);
        let part = dir.join(format!("{local}.part"));
        let url = hf_url(entry.repo, remote);
        let child = crate::platform::quiet(
            std::process::Command::new(crate::platform::curl_cmd())
                .args(["-sL", "--fail", "-o"])
                .arg(&part)
                .arg(&url),
        )
        .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => return fail(format!("curl başlatılamadı: {e}")),
        };
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        let _ = fs::remove_file(&part);
                        return fail(format!("indirme hatası ({remote})"));
                    }
                    break;
                }
                Ok(None) => {
                    if cancelled() {
                        let _ = child.kill();
                        let _ = fs::remove_file(&part);
                        return fail("iptal edildi".to_string());
                    }
                    let got = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
                    emit_progress(
                        app,
                        serde_json::json!({
                            "id": entry.id, "file": remote,
                            "file_index": i, "file_count": entry.files.len(),
                            "downloaded": done_bytes + got, "total": total,
                            "done": false,
                        }),
                    );
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                Err(e) => return fail(format!("indirme izlenemedi: {e}")),
            }
        }
        done_bytes += sizes[i].max(fs::metadata(&part).map(|m| m.len()).unwrap_or(0));
        if remote.ends_with(".gz") {
            // HF ships TinyASR runtime files gzipped; the library wants
            // uncompressed .tzf / .onnx / .tpar.
            if let Err(e) = gunzip_to(&part, &dest) {
                let _ = fs::remove_file(&part);
                return fail(format!("açma hatası ({remote}): {e}"));
            }
            let _ = fs::remove_file(&part);
        } else if let Err(e) = fs::rename(&part, &dest) {
            return fail(format!("dosya yazılamadı: {e}"));
        }
    }
    eprintln!("[dl] {} tamamlandı", entry.id);
    emit_progress(
        app,
        serde_json::json!({"id": entry.id, "done": true, "ok": true}),
    );
}
fn gunzip_to(src: &Path, dest: &Path) -> Result<(), String> {
    use std::io::Write;
    let f = fs::File::open(src).map_err(|e| e.to_string())?;
    let mut dec = flate2::read::GzDecoder::new(std::io::BufReader::new(f));
    let out = fs::File::create(dest).map_err(|e| e.to_string())?;
    let mut w = std::io::BufWriter::new(out);
    std::io::copy(&mut dec, &mut w).map_err(|e| e.to_string())?;
    w.flush().map_err(|e| e.to_string())?;
    Ok(())
}
/// Remove a downloaded/installed model bundle by catalog id.
pub fn delete_model(id: &str) -> Result<(), String> {
    let dir = match id {
        "voxlock-model" => find_voxlock_dir(),
        "voice-isolator-model" => find_isolator_dir(),
        _ => discover_models()
            .iter()
            .find(|m| m.id == id)
            .map(|m| m.path.clone()),
    };
    match dir {
        Some(d) => fs::remove_dir_all(&d).map_err(|e| e.to_string()),
        None => Err("model bulunamadı".to_string()),
    }
}
