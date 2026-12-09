# fasttr feature contract (backend ↔ frontend)

## Config JSON shape (serde defaults, all optional in file)

Existing fields unchanged: hotkey_primary, hotkey_modifiers, microphone, model,
sounds, restore_clipboard, launch_at_startup, accent_hue, overlay_mode ("full"|"mini"),
isolation_engine ("off"|"voxlock"|"isolator").

NEW fields:

```json
{
  "accent_neutral": "",              // "" | "white" | "black" — neutral accent, overrides hue when set
  "wave_theme": "bars",              // "bars" | "string"
  "overlay_position": "bottom-center", // "top-left"|"top-center"|"top-right"|"center-left"|"center-center"|"center-right"|"bottom-left"|"bottom-center"|"bottom-right"
  "overlay_idle_visibility": "auto",   // "auto" | "always" | "hidden" — idle overlay visibility
  "voice_commands": true,            // hold-mode full-utterance commands ("geri al" etc.)
  "dictionary": [
    { "kind": "hotword",  "phrase": "VoxLock", "replacement": "", "app": "" },
    { "kind": "replace",  "phrase": "merchleyelim", "replacement": "merge'leyelim", "app": "" }
  ]
}
```

- `kind`: "hotword" (decoder biasing) or "replace" (post-processing find/replace).
- `app`: substring match against the foreground app's exe name (case-insensitive,
  e.g. "code" matches Code.exe). Empty string = global, applies everywhere.

## Tauri commands

Existing: cmd_get_config, cmd_set_config, cmd_list_microphones, cmd_list_models,
cmd_vk_label_list, cmd_overlay_resize, cmd_enrollment_status.

NEW:

- `cmd_history(limit?) -> Array<{ ts: number, app: string, text: string }>` — newest first.
- `cmd_copy_text(text: string)` — copies text to the system clipboard (for history re-copy).
- `cmd_clear_history()` — wipes the history file.

## Events

Existing: fasttr://state, fasttr://partial, fasttr://final, fasttr://level, fasttr://level-mini.

NEW:

- `fasttr://config` — payload = the FULL config JSON, emitted on every cmd_set_config.
  overlay.js listens and re-applies wave_theme/accent live; settings may ignore it.

## Notes

- The settings window will become wider/resizable for the sidebar layout (~760×620).
- Voice commands: engine-side; no UI needed beyond a simple toggle in settings.
- Overlay position is applied by the backend (window placement); the overlay
  frontend itself does not need to handle it.

---

## Round 2 additions (calibration + app profiles + test box)

### Config

```json
{
  "app_profiles": [
    { "app": "code", "model": "turkish-stt-devs", "isolation_engine": "" }
  ]
}
```

- `app`: substring match on foreground exe (case-insensitive). Empty row = invalid.
- `model`: model directory name (same values as cmd_list_models) or "" = no override.
- `isolation_engine`: "off"|"voxlock"|"isolator" or "" = no override.
- Model overrides pre-load when the foreground app CHANGES (idle only) — not at
  dictation start. Isolation overrides resolve at session start. Both live-update
  via cmd_set_config.

### New commands

- `cmd_start_calibration()` — starts a 6-second raw mic capture in the engine.
  No hotkey needed; the mic is already streaming. The user just speaks.
- `cmd_clear_enrollment()` — deletes voice-enrollment.bin + drops it in-engine.

### New events

- `fasttr://calibration` — payload `true`/`false` when the 6 s capture finishes.
  true = profile written + live in the isolator. false = too quiet / failed.
- `fasttr://level` (existing) keeps firing during calibration — the settings UI
  can show a live mic meter while calibrating (note: events go to ALL windows,
  overlay included; just listen in settings too).

### UI asks (settings)

1. **Test textbox on every page** — persistent footer strip in the content area
   (not inside the scrollable category pane, or fixed at bottom of it): a text
   input the user can focus and dictate into with the normal hotkey. Hint text
   like "deneme alanı — sağ Ctrl ile dikte et". Keep it slim and beautiful.
2. **Ses page: calibration section** — enrollment status exists already
   (vi-status pill). Add: "yeniden kalibre et" button → starts countdown UI
   (6 s), ideally with a live level bar fed by fasttr://level; result feedback
   from fasttr://calibration (success/failure toast or inline state). Plus a
   quiet "profili sil" action with confirm-less but undoable-feeling design
   (it just re-enrolls automatically over time, so no disaster).
3. **New sidebar category "Uygulamalar"** (icon: window/grid) — rows like the
   dictionary ones: app input (placeholder "örn. code, chrome"), model select
   (options from cmd_list_models + a leading "varsayılan" empty option),
   isolation select (varsayılan/kapalı/voxlock/isolator), delete button,
   "yeni uygulama ekle" dashed button, designed empty state. Explainer line:
   odaktaki uygulamaya göre model/izolasyon otomatik değişir; sözlük kuralları
   zaten uygulama bazlı. Rows save into config.app_profiles debounced, filtering
   rows with empty app.

## Model indirme (HF) kontratı
- `cmd_model_catalog() -> [{id, kind:"stt"|"iso", label, desc, repo, approx_mb, installed}]`
- `cmd_download_model({id}) -> Result<(),String>` — tek seferde bir indirme
- `cmd_cancel_download()`
- `cmd_delete_model({id}) -> Result<(),String>`
- Event `fasttr://model-dl` payload:
  - ilerleme: `{id, file, file_index, file_count, downloaded, total, done:false}`
  - bitiş: `{id, done:true, ok:true}` veya `{id, done:true, ok:false, error}`
- İndirilenler `%APPDATA%/fasttr/models/<id>/` altına iner; resolver'lar orayı tarar.
- Aktif seçimler: STT için `config.model = id`; izolasyon için `config.isolation_engine` ∈ {"off","voxlock","isolator"} — voxlock ↔ "voxlock-model", isolator ↔ "voice-isolator-model" eşlemesi.
