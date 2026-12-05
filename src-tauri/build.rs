use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let project_root = manifest_dir.parent().unwrap().to_path_buf();
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    generate_icons(&manifest_dir);
    match target_os.as_str() {
        "windows" => {
            link_sherpa(&project_root, "sherpa-onnx-c-api.lib");
            copy_runtime_libs_next_to_exe(&project_root, "dll");
        }
        "macos" => {
            link_sherpa(&project_root, "libsherpa-onnx-c-api.dylib");
            copy_runtime_libs_next_to_exe(&project_root, "dylib");
            // sherpa dylibs resolve their deps relative to the exe.
            println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path");
        }
        _ => {}
    }

    tauri_build::build();
}

/// Link against the prebuilt sherpa-onnx-c-api library for the target.
fn link_sherpa(project_root: &Path, lib_name: &str) {
    let lib_dir = sherpa_lib_dir(project_root, lib_name);
    // `#[link]` in sherpa.rs emits the link-lib directive; only the
    // search path differs per platform.
    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    println!("cargo:rerun-if-changed={}", lib_dir.display());
}

fn sherpa_lib_dir(project_root: &Path, lib_name: &str) -> PathBuf {
    // deps/sherpa-onnx-<ver>-<platform>-shared-Release-lib/lib
    let deps = project_root.join("deps");
    for entry in fs::read_dir(&deps).expect("deps dir missing") {
        let entry = entry.unwrap();
        let candidate = entry.path().join("lib");
        if candidate.join(lib_name).exists() {
            return candidate;
        }
    }
    panic!("{} not found under deps/", lib_name);
}

/// Copy runtime libraries next to the final executable so load-time
/// linking works. OUT_DIR looks like
/// target/<profile>/build/fasttr-<hash>/out — the exe lands in
/// target/<profile>, three levels up from `out`.
fn copy_runtime_libs_next_to_exe(project_root: &Path, ext: &str) {
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let target_profile_dir = match out_dir.ancestors().nth(3) {
        Some(p) => p.to_path_buf(),
        None => return,
    };
    if !target_profile_dir.join("build").exists() {
        return;
    }
    let lib_dir = sherpa_lib_dir(
        project_root,
        match ext {
            "dll" => "sherpa-onnx-c-api.lib",
            "dylib" => "libsherpa-onnx-c-api.dylib",
            _ => "libsherpa-onnx-c-api.so",
        },
    );
    for entry in fs::read_dir(&lib_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == ext) {
            let dest = target_profile_dir.join(path.file_name().unwrap());
            // Copy when missing or newer source — cheap enough either way.
            let _ = fs::copy(&path, &dest);
        }
    }
}

// ---------------------------------------------------------------------------
// Icon generation: a warm-amber EQ-bars mark on a dark squircle, rendered
// into an RGBA buffer at build time and written as PNG + ICO (PNG-in-ICO).
// ---------------------------------------------------------------------------

fn generate_icons(manifest_dir: &Path) {
    let icons_dir = manifest_dir.join("icons");
    fs::create_dir_all(&icons_dir).unwrap();
    let png_path = icons_dir.join("icon.png");
    let ico_path = icons_dir.join("icon.ico");

    // Regenerate every build is cheap (256x256 rasterization).
    let size = 256u32;
    let rgba = render_logo(size);

    let png_bytes = encode_png(size, size, &rgba);
    fs::write(&png_path, &png_bytes).unwrap();

    // ICO container embedding the PNG (valid on Windows Vista+).
    let mut ico = Vec::new();
    // ICONDIR
    ico.extend_from_slice(&0u16.to_le_bytes()); // reserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // type: icon
    ico.extend_from_slice(&1u16.to_le_bytes()); // count
    // ICONDIRENTRY
    ico.push(0); // width 0 = 256
    ico.push(0); // height 0 = 256
    ico.push(0); // colors
    ico.push(0); // reserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // planes
    ico.extend_from_slice(&32u16.to_le_bytes()); // bpp
    ico.extend_from_slice(&(png_bytes.len() as u32).to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes()); // offset of image data
    ico.extend_from_slice(&png_bytes);
    fs::write(&ico_path, &ico).unwrap();

    // A small tray-sized variant for crispness.
    let small = render_logo(64);
    let small_png = encode_png(64, 64, &small);
    fs::write(icons_dir.join("tray.png"), &small_png).unwrap();

    // ICNS for the macOS bundle: magic + big-endian length + PNG entries.
    // ic07 = 128px, ic08 = 256px.
    let mid = render_logo(128);
    let mid_png = encode_png(128, 128, &mid);
    let mut icns = Vec::new();
    let total = 8 + (8 + mid_png.len()) + (8 + png_bytes.len());
    icns.extend_from_slice(b"icns");
    icns.extend_from_slice(&(total as u32).to_be_bytes());
    for (tag, data) in [("ic07", &mid_png), ("ic08", &png_bytes)] {
        icns.extend_from_slice(tag.as_bytes());
        icns.extend_from_slice(&((8 + data.len()) as u32).to_be_bytes());
        icns.extend_from_slice(data);
    }
    fs::write(icons_dir.join("icon.icns"), &icns).unwrap();

    println!("cargo:rerun-if-changed=build.rs");
}

fn render_logo(size: u32) -> Vec<u8> {
    let s = size as f32;
    let mut img = vec![0u8; (size * size * 4) as usize];

    // Colors
    let bg_top = (26u8, 24, 30);
    let bg_bot = (14u8, 13, 17);
    let warm_top = (255u8, 196, 96); // amber
    let warm_bot = (255u8, 110, 61); // coral

    let radius = s * 0.24;

    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;

            // Squircle-ish rounded rect coverage via signed distance.
            let qx = (fx - s / 2.0).abs() - (s / 2.0 - radius);
            let qy = (fy - s / 2.0).abs() - (s / 2.0 - radius);
            let dx = qx.max(0.0);
            let dy = qy.max(0.0);
            let dist = (dx * dx + dy * dy).sqrt() + qx.max(qy).min(0.0) - radius;
            let aa = (0.5 - dist).clamp(0.0, 1.0);
            if aa <= 0.0 {
                continue;
            }

            // Vertical gradient background.
            let t = fy / s;
            let mut r = lerp(bg_top.0 as f32, bg_bot.0 as f32, t);
            let mut g = lerp(bg_top.1 as f32, bg_bot.1 as f32, t);
            let mut b = lerp(bg_top.2 as f32, bg_bot.2 as f32, t);

            // EQ bars: 4 vertical rounded bars centered.
            let bar_w = s * 0.105;
            let gap = s * 0.075;
            let total_w = bar_w * 4.0 + gap * 3.0;
            let x0 = (s - total_w) / 2.0;
            let heights = [0.30f32, 0.58, 0.44, 0.24];
            for (i, hfrac) in heights.iter().enumerate() {
                let bx = x0 + i as f32 * (bar_w + gap);
                let bh = s * hfrac;
                let by0 = s * 0.56 - bh / 2.0; // optical center slightly low
                let by1 = s * 0.56 + bh / 2.0;
                if fx >= bx && fx <= bx + bar_w && fy >= by0 && fy <= by1 {
                    // rounded caps
                    let cr = bar_w / 2.0;
                    let cx = bx + bar_w / 2.0;
                    let top_c = by0 + cr;
                    let bot_c = by1 - cr;
                    let in_cap = if fy < top_c {
                        let d = ((fx - cx).powi(2) + (fy - top_c).powi(2)).sqrt();
                        d <= cr
                    } else if fy > bot_c {
                        let d = ((fx - cx).powi(2) + (fy - bot_c).powi(2)).sqrt();
                        d <= cr
                    } else {
                        true
                    };
                    if in_cap {
                        let bt = ((fy - by0) / (by1 - by0)).clamp(0.0, 1.0);
                        r = lerp(warm_top.0 as f32, warm_bot.0 as f32, bt);
                        g = lerp(warm_top.1 as f32, warm_bot.1 as f32, bt);
                        b = lerp(warm_top.2 as f32, warm_bot.2 as f32, bt);
                    }
                }
            }

            let idx = ((y * size + x) * 4) as usize;
            img[idx] = r as u8;
            img[idx + 1] = g as u8;
            img[idx + 2] = b as u8;
            img[idx + 3] = (aa * 255.0) as u8;
        }
    }
    img
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(rgba).unwrap();
    }
    buf
}
