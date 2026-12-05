//! Discovery of sherpa-onnx transducer model directories.
//!
//! A valid model dir contains the quartet every streaming zipformer
//! transducer needs: tokens.txt + encoder/decoder/joiner int8 onnx files.
//! We scan the executable's ancestor directories (covers the project layout
//! target/debug/fastt.exe → project root) plus the app-data model folder.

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

pub fn is_model_dir(p: &Path) -> bool {
    p.join("tokens.txt").exists()
        && p.join("encoder.int8.onnx").exists()
        && p.join("decoder.int8.onnx").exists()
        && p.join("joiner.int8.onnx").exists()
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
        .unwrap_or_else(|| id.clone());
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
