/* fasttr settings — sidebar layout. load, edit, persist via tauri commands. */

(function () {
  const core = window.__TAURI__ && window.__TAURI__.core;
  const evt = window.__TAURI__ && window.__TAURI__.event;

  const DEFAULTS = {
    hotkey_primary: 0,
    hotkey_modifiers: [],
    microphone: '',
    model: '',
    sounds: true,
    restore_clipboard: false,
    launch_at_startup: false,
    accent_hue: 28,
    overlay_mode: 'full',
    isolation_engine: 'off',
    accent_neutral: '',
    wave_theme: 'bars',
    overlay_position: 'bottom-center',
    voice_commands: true,
    dictionary: [],
    app_profiles: [],
  };

  let config = Object.assign({}, DEFAULTS);
  let vkList = [];
  let modelList = [];
  let saveTimer = null;

  function el(id) { return document.getElementById(id); }

  async function inv(cmd, args) {
    if (!core) return undefined;
    try {
      return await core.invoke(cmd, args);
    } catch (e) {
      console.error(cmd, e);
      return undefined;
    }
  }

  function applyHue(hue) {
    document.documentElement.style.setProperty('--hue', hue);
  }

  // -------------------------------------------------------------- persist

  function configPayload() {
    const c = Object.assign({}, config);
    c.dictionary = (config.dictionary || []).filter(
      (d) => d && typeof d.phrase === 'string' && d.phrase.trim().length > 0
    );
    c.app_profiles = (config.app_profiles || [])
      .filter((p) => p && typeof p.app === 'string' && p.app.trim().length > 0)
      .map((p) => ({
        app: p.app.trim(),
        model: typeof p.model === 'string' ? p.model : '',
        isolation_engine: typeof p.isolation_engine === 'string' ? p.isolation_engine : '',
      }));
    return c;
  }

  function save() {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(() => { inv('cmd_set_config', { config: configPayload() }); }, 250);
  }

  // ------------------------------------------------------------- rendering

  function renderHotkey() {
    const sel = el('primary-key');
    if (!sel) return;
    sel.innerHTML = '';
    for (const [vk, label] of vkList) {
      const opt = document.createElement('option');
      opt.value = vk;
      opt.textContent = label;
      if (vk === config.hotkey_primary) opt.selected = true;
      sel.appendChild(opt);
    }
    document.querySelectorAll('#mod-chips .chip').forEach((chip) => {
      const mod = Number(chip.dataset.mod);
      chip.classList.toggle('on', config.hotkey_modifiers.includes(mod));
    });
  }

  function renderToggles() {
    const set = (id, val) => { const t = el(id); if (t) t.classList.toggle('on', !!val); };
    set('tgl-sounds', config.sounds);
    set('tgl-restore', config.restore_clipboard);
    set('tgl-startup', config.launch_at_startup);
    set('tgl-voicecmd', config.voice_commands);
  }

  async function renderMics() {
    const sel = el('mic-select');
    if (!sel) return;
    const mics = await inv('cmd_list_microphones');
    sel.innerHTML = '';
    const def = document.createElement('option');
    def.value = '';
    def.textContent = 'Varsayılan mikrofon';
    sel.appendChild(def);
    for (const name of mics || []) {
      const opt = document.createElement('option');
      opt.value = name;
      opt.textContent = name;
      if (name === config.microphone) opt.selected = true;
      sel.appendChild(opt);
    }
  }

  async function renderModels() {
    const sel = el('model-select');
    const models = await inv('cmd_list_models');
    modelList = Array.isArray(models) ? models : [];
    if (!sel) return;
    sel.innerHTML = '';
    for (const [id, name] of models || []) {
      const opt = document.createElement('option');
      opt.value = id;
      const hint = id.includes('devs') ? ' · geliştirici' : '';
      opt.textContent = name + hint;
      if (id === config.model) opt.selected = true;
      sel.appendChild(opt);
    }
    if (!config.model && models && models.length > 0) {
      const pre = models.find(([id]) => id.includes('devs')) || models[0];
      sel.value = pre[0];
    }
  }

  const ISO_DESCS = {
    off: 'İzolasyon kapalı — mikrofon sesi doğrudan tanımaya gidiyor.',
    voxlock: 'VoxLock hedef-ses izolasyonu. Daha ağır — bir çekirdeğe yakın ek yük.',
    isolator: "Voice Isolator hedef-ses izolasyonu. VoxLock'tan ~6 kat hafif ve daha isabetli (önerilen).",
  };

  function renderIso() {
    const eng = config.isolation_engine || 'off';
    document.querySelectorAll('#iso-seg .seg-btn').forEach((btn) => {
      btn.classList.toggle('on', btn.dataset.iso === eng);
    });
    const d = el('iso-desc');
    if (d) {
      const base = ISO_DESCS[eng] || ISO_DESCS.off;
      d.innerHTML = eng === 'off'
        ? base
        : base + ' Yalnızca <em>senin</em> sesin geçer — ilk diktelerinde ses profilin oluşur.';
    }
  }

  function renderMode() {
    document.querySelectorAll('#mode-seg .seg-btn').forEach((btn) => {
      btn.classList.toggle('on', btn.dataset.mode === (config.overlay_mode || 'full'));
    });
  }

  async function renderViStatus() {
    const box = el('vi-status');
    const txt = el('vi-status-text');
    if (!box || !txt) return;
    const ready = await inv('cmd_enrollment_status');
    if (ready === undefined) {
      txt.textContent = 'profil durumu okunamadı';
      return;
    }
    box.classList.toggle('ready', !!ready);
    txt.textContent = ready
      ? 'ses profilin hazır — izolasyon kişiselleştirilmiş'
      : 'ses profili henüz yok — ilk diktelerinde oluşacak';
  }

  // ------------------------------------------------------ accent + swatches

  function renderAccent() {
    const neutral = config.accent_neutral || '';
    const hue = config.accent_hue ?? 28;

    document.querySelectorAll('#swatches .sw').forEach((sw) => {
      let on = false;
      if (sw.dataset.neutral) on = neutral === sw.dataset.neutral;
      else if (sw.dataset.hue) on = !neutral && Number(sw.dataset.hue) === hue;
      sw.classList.toggle('on', on);
    });

    const row = el('hue-row');
    if (row) row.classList.toggle('dim', !!neutral);

    const prev = el('hue-preview');
    if (prev) {
      if (neutral === 'white') {
        prev.style.color = 'hsl(0 0% 93%)';
        prev.style.background = '';
      } else if (neutral === 'black') {
        prev.style.color = 'hsl(0 0% 6%)';
        prev.style.background = 'hsl(0 0% 88%)';
      } else {
        prev.style.color = '';
        prev.style.background = '';
      }
    }
  }

  // -------------------------------------------------------- position picker

  const POS_COORDS = {
    'top-left': [14, 16], 'top-center': [50, 16], 'top-right': [86, 16],
    'center-left': [14, 50], 'center-center': [50, 50], 'center-right': [86, 50],
    'bottom-left': [14, 84], 'bottom-center': [50, 84], 'bottom-right': [86, 84],
  };

  const POS_NAMES = {
    'top-left': 'üst · sol', 'top-center': 'üst · orta', 'top-right': 'üst · sağ',
    'center-left': 'orta · sol', 'center-center': 'tam orta', 'center-right': 'orta · sağ',
    'bottom-left': 'alt · sol', 'bottom-center': 'alt · orta', 'bottom-right': 'alt · sağ',
  };

  function renderPos() {
    const pos = config.overlay_position || 'bottom-center';
    const coords = POS_COORDS[pos] || POS_COORDS['bottom-center'];
    const pill = el('pos-pill');
    if (pill) {
      pill.style.left = coords[0] + '%';
      pill.style.top = coords[1] + '%';
    }
    const name = el('pos-name');
    if (name) name.textContent = POS_NAMES[pos] || POS_NAMES['bottom-center'];
    document.querySelectorAll('.pos-dot').forEach((dot) => {
      dot.classList.toggle('on', dot.dataset.pos === pos);
    });
  }

  // ------------------------------------------------------------- wave theme

  function renderWave() {
    document.querySelectorAll('.wave-card').forEach((card) => {
      card.classList.toggle('on', card.dataset.theme === (config.wave_theme || 'bars'));
    });
  }

  const waves = [];

  function initWave(canvasId, drawFn) {
    const canvas = el(canvasId);
    if (!canvas || !canvas.getContext) return;
    const ctx = canvas.getContext('2d');
    const state = { canvas, ctx, drawFn, w: 0, h: 0 };

    const resize = () => {
      const dpr = window.devicePixelRatio || 1;
      const cw = canvas.clientWidth;
      const ch = canvas.clientHeight;
      if (cw === 0 || ch === 0) return;
      canvas.width = Math.round(cw * dpr);
      canvas.height = Math.round(ch * dpr);
      state.w = cw;
      state.h = ch;
      state.dpr = dpr;
    };
    resize();
    if (window.ResizeObserver) {
      new ResizeObserver(resize).observe(canvas);
    } else {
      window.addEventListener('resize', resize);
    }
    waves.push(state);
  }

  function drawBars(state, t, hue) {
    const { ctx, w, h, dpr } = state;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);
    const n = 26;
    const gap = w / n;
    const bw = Math.max(2, gap * 0.42);
    for (let i = 0; i < n; i++) {
      const env = Math.pow(Math.sin((i / (n - 1)) * Math.PI), 0.65);
      const v = 0.5 + 0.5 * (
        Math.sin(t * 2.3 + i * 0.63) * 0.52 +
        Math.sin(t * 3.7 + i * 1.29) * 0.3 +
        Math.sin(t * 1.1 + i * 0.21) * 0.18
      );
      const bh = 2.5 + v * (h - 14) * env + env * 2;
      const x = i * gap + (gap - bw) / 2;
      const y = (h - bh) / 2;
      const alpha = 0.35 + v * 0.6;
      ctx.fillStyle = 'hsla(' + hue + ', 88%, ' + (64 - v * 7) + '%, ' + alpha + ')';
      const r = Math.min(bw / 2, 2);
      if (ctx.roundRect) {
        ctx.beginPath();
        ctx.roundRect(x, y, bw, bh, r);
        ctx.fill();
      } else {
        ctx.fillRect(x, y, bw, bh);
      }
    }
  }

  function drawString(state, t, hue) {
    const { ctx, w, h, dpr } = state;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);
    const mid = h / 2;
    const breathe = 0.62 + 0.38 * Math.sin(t * 0.85);
    const amp = (h * 0.3) * breathe;

    const grad = ctx.createLinearGradient(0, 0, w, 0);
    grad.addColorStop(0, 'hsla(' + hue + ', 90%, 66%, 0.25)');
    grad.addColorStop(0.5, 'hsla(' + hue + ', 92%, 66%, 1)');
    grad.addColorStop(1, 'hsla(' + ((hue + 24) % 360) + ', 88%, 60%, 0.25)');

    for (let pass = 0; pass < 2; pass++) {
      ctx.beginPath();
      for (let x = 0; x <= w; x += 2) {
        const env = Math.sin((x / w) * Math.PI);
        const y = mid + env * (
          Math.sin(x * 0.052 - t * 3.2) * amp * 0.72 +
          Math.sin(x * 0.021 + t * 1.9) * amp * 0.42 +
          Math.sin(x * 0.11 - t * 5.1) * amp * 0.1
        );
        if (x === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      if (pass === 0) {
        ctx.strokeStyle = 'hsla(' + hue + ', 90%, 60%, 0.22)';
        ctx.lineWidth = 5;
        ctx.lineCap = 'round';
      } else {
        ctx.strokeStyle = grad;
        ctx.lineWidth = 1.7;
        ctx.lineCap = 'round';
      }
      ctx.stroke();
    }
  }

  function startWaveLoop() {
    initWave('wc-bars', drawBars);
    initWave('wc-string', drawString);
    if (!waves.length) return;
    const loop = (now) => {
      const t = now / 1000;
      const hue = config.accent_hue ?? 28;
      for (const state of waves) {
        if (state.w > 0 && state.canvas.clientWidth > 0) {
          state.drawFn(state, t, hue);
        }
      }
      requestAnimationFrame(loop);
    };
    requestAnimationFrame(loop);
  }

  // -------------------------------------------------------------- dictionary

  function syncRowKind(row, entry) {
    const isReplace = entry.kind === 'replace';
    row.querySelectorAll('.rep-only').forEach((node) => {
      node.classList.toggle('hidden', !isReplace);
    });
    const phrase = row.querySelector('.dphrase');
    if (phrase) {
      phrase.placeholder = entry.kind === 'replace'
        ? 'modelin yazdığı'
        : 'duymasını istediğin kelime';
    }
    row.querySelectorAll('.dkind .seg-btn').forEach((b) => {
      b.classList.toggle('on', b.dataset.kind === entry.kind);
    });
  }

  function buildDictRow(entry, idx) {
    const row = document.createElement('div');
    row.className = 'drow';

    // top: kind seg + delete
    const top = document.createElement('div');
    top.className = 'drow-top';

    const seg = document.createElement('div');
    seg.className = 'seg slim dkind';
    const kinds = [['hotword', 'Kelime'], ['replace', 'Değiştirme']];
    for (const [kind, label] of kinds) {
      const b = document.createElement('button');
      b.className = 'seg-btn';
      b.dataset.kind = kind;
      b.textContent = label;
      b.addEventListener('click', () => {
        if (entry.kind === kind) return;
        entry.kind = kind;
        syncRowKind(row, entry);
        save();
      });
      seg.appendChild(b);
    }
    top.appendChild(seg);

    const del = document.createElement('button');
    del.className = 'ddel';
    del.title = 'satırı sil';
    del.innerHTML = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M6 6l12 12M18 6L6 18"/></svg>';
    del.addEventListener('click', () => {
      config.dictionary.splice(idx, 1);
      renderDict();
      save();
    });
    top.appendChild(del);
    row.appendChild(top);

    // inputs line
    const inputs = document.createElement('div');
    inputs.className = 'drow-inputs';

    const phrase = document.createElement('input');
    phrase.type = 'text';
    phrase.className = 'dphrase';
    phrase.value = entry.phrase || '';
    phrase.addEventListener('input', () => { entry.phrase = phrase.value; save(); });
    inputs.appendChild(phrase);

    const arrow = document.createElement('span');
    arrow.className = 'darrow rep-only';
    arrow.textContent = '→';
    inputs.appendChild(arrow);

    const rep = document.createElement('input');
    rep.type = 'text';
    rep.className = 'drep rep-only';
    rep.placeholder = 'olması gereken';
    rep.value = entry.replacement || '';
    rep.addEventListener('input', () => { entry.replacement = rep.value; save(); });
    inputs.appendChild(rep);

    const app = document.createElement('input');
    app.type = 'text';
    app.className = 'dapp';
    app.placeholder = 'örn. code — boş = her yerde';
    app.value = entry.app || '';
    app.addEventListener('input', () => { entry.app = app.value; save(); });
    inputs.appendChild(app);

    row.appendChild(inputs);
    syncRowKind(row, entry);
    return row;
  }

  function renderDict(focusLast) {
    const rows = el('dict-rows');
    const empty = el('dict-empty');
    if (!rows) return;
    rows.innerHTML = '';
    const list = config.dictionary || [];
    if (empty) empty.hidden = list.length > 0;
    list.forEach((entry, idx) => rows.appendChild(buildDictRow(entry, idx)));
    if (focusLast && list.length > 0) {
      const lastRow = rows.lastElementChild;
      const input = lastRow && lastRow.querySelector('.dphrase');
      if (input) input.focus();
    }
  }

  // ------------------------------------------------------------ app profiles

  const ISO_OPTS = [
    ['', 'varsayılan'],
    ['off', 'kapalı'],
    ['voxlock', 'voxlock'],
    ['isolator', 'isolator'],
  ];

  function buildSelect(options, current, onChange) {
    const sel = document.createElement('select');
    for (const [val, label] of options) {
      const opt = document.createElement('option');
      opt.value = val;
      opt.textContent = label;
      if (val === current) opt.selected = true;
      sel.appendChild(opt);
    }
    sel.addEventListener('change', () => onChange(sel.value));
    return sel;
  }

  function buildAppRow(entry, idx) {
    const row = document.createElement('div');
    row.className = 'drow arow';

    // top: app exe input + delete
    const top = document.createElement('div');
    top.className = 'arow-top';

    const app = document.createElement('input');
    app.type = 'text';
    app.className = 'aapp';
    app.placeholder = 'örn. code, chrome';
    app.value = entry.app || '';
    app.spellcheck = false;
    app.autocomplete = 'off';
    app.addEventListener('input', () => { entry.app = app.value; save(); });
    top.appendChild(app);

    const del = document.createElement('button');
    del.className = 'ddel';
    del.title = 'profili sil';
    del.innerHTML = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M6 6l12 12M18 6L6 18"/></svg>';
    del.addEventListener('click', () => {
      config.app_profiles.splice(idx, 1);
      renderAppRows();
      save();
    });
    top.appendChild(del);
    row.appendChild(top);

    // bottom: labeled model + isolation selects
    const selects = document.createElement('div');
    selects.className = 'arow-selects';

    const modelField = document.createElement('div');
    modelField.className = 'afield';
    const modelLabel = document.createElement('span');
    modelLabel.className = 'alabel';
    modelLabel.textContent = 'model';
    modelField.appendChild(modelLabel);
    const modelOpts = [['', 'varsayılan']].concat(
      modelList.map(([id, name]) => [id, name])
    );
    modelField.appendChild(buildSelect(modelOpts, entry.model || '', (v) => {
      entry.model = v;
      save();
    }));
    selects.appendChild(modelField);

    const isoField = document.createElement('div');
    isoField.className = 'afield';
    const isoLabel = document.createElement('span');
    isoLabel.className = 'alabel';
    isoLabel.textContent = 'izolasyon';
    isoField.appendChild(isoLabel);
    isoField.appendChild(buildSelect(ISO_OPTS, entry.isolation_engine || '', (v) => {
      entry.isolation_engine = v;
      save();
    }));
    selects.appendChild(isoField);

    row.appendChild(selects);
    return row;
  }

  function renderAppRows(focusLast) {
    const rows = el('app-rows');
    const empty = el('app-empty');
    if (!rows) return;
    rows.innerHTML = '';
    const list = config.app_profiles || [];
    if (empty) empty.hidden = list.length > 0;
    list.forEach((entry, idx) => rows.appendChild(buildAppRow(entry, idx)));
    if (focusLast && list.length > 0) {
      const lastRow = rows.lastElementChild;
      const input = lastRow && lastRow.querySelector('.aapp');
      if (input) input.focus();
    }
  }

  // ---------------------------------------------------------------- history

  const MONTHS = ['Oca', 'Şub', 'Mar', 'Nis', 'May', 'Haz', 'Tem', 'Ağu', 'Eyl', 'Eki', 'Kas', 'Ara'];
  let histEntries = [];
  let histLoaded = false;

  function pad2(n) { return String(n).padStart(2, '0'); }

  function fmtTime(ts) {
    const d = new Date(ts * 1000);
    if (isNaN(d.getTime())) return '';
    const now = new Date();
    const hm = pad2(d.getHours()) + ':' + pad2(d.getMinutes());
    if (d.toDateString() === now.toDateString()) return hm;
    const yest = new Date(now);
    yest.setDate(now.getDate() - 1);
    if (d.toDateString() === yest.toDateString()) return 'dün ' + hm;
    let s = d.getDate() + ' ' + MONTHS[d.getMonth()];
    if (d.getFullYear() !== now.getFullYear()) s += ' ' + d.getFullYear();
    return s;
  }

  function toast(msg) {
    const t = el('toast');
    if (!t) return;
    t.textContent = msg;
    t.classList.add('show');
    clearTimeout(toast._timer);
    // longer messages get more reading time, capped
    const dur = Math.min(4200, 1500 + Math.max(0, msg.length - 22) * 55);
    toast._timer = setTimeout(() => t.classList.remove('show'), dur);
  }

  function buildHistRow(entry) {
    const row = document.createElement('div');
    row.className = 'hrow';

    const text = document.createElement('p');
    text.className = 'htext';
    text.textContent = entry.text || '';
    row.appendChild(text);

    const meta = document.createElement('div');
    meta.className = 'hmeta';

    const time = document.createElement('span');
    time.className = 'htime';
    time.textContent = fmtTime(entry.ts);
    meta.appendChild(time);

    if (entry.app) {
      const app = document.createElement('span');
      app.className = 'happ';
      app.textContent = entry.app;
      meta.appendChild(app);
    }
    row.appendChild(meta);

    const copy = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    copy.setAttribute('class', 'hcopy');
    copy.setAttribute('viewBox', '0 0 24 24');
    copy.setAttribute('fill', 'none');
    copy.setAttribute('stroke', 'currentColor');
    copy.setAttribute('stroke-width', '1.7');
    copy.setAttribute('stroke-linecap', 'round');
    copy.setAttribute('stroke-linejoin', 'round');
    copy.innerHTML = '<rect x="9" y="9" width="11" height="11" rx="2.5"/><path d="M5 15V6.5A2.5 2.5 0 0 1 7.5 4H15"/>';
    row.appendChild(copy);

    row.addEventListener('click', async () => {
      await inv('cmd_copy_text', { text: entry.text || '' });
      if (core) toast('panoya kopyalandı');
    });
    return row;
  }

  function renderHistory() {
    const list = el('hist-list');
    const empty = el('hist-empty');
    if (!list) return;
    const q = ((el('hist-search') || {}).value || '').trim().toLocaleLowerCase('tr');
    const filtered = q
      ? histEntries.filter((e) => (e.text || '').toLocaleLowerCase('tr').includes(q))
      : histEntries;

    list.innerHTML = '';
    filtered.forEach((entry) => list.appendChild(buildHistRow(entry)));

    if (empty) {
      empty.hidden = filtered.length > 0;
      if (!filtered.length) {
        const title = el('hist-empty-title');
        const sub = el('hist-empty-sub');
        if (histEntries.length > 0 && q) {
          if (title) title.textContent = 'eşleşme yok';
          if (sub) sub.innerHTML = 'bu aramayla uyuşan dikte bulunamadı';
        } else {
          if (title) title.textContent = 'henüz dikte yok';
          if (sub) sub.innerHTML = 'kısayol tuşuna basılı tutup konuş —<br/>yazılanlar burada birikir';
        }
      }
    }
  }

  async function loadHistory() {
    const r = await inv('cmd_history');
    histEntries = Array.isArray(r) ? r : [];
    histLoaded = true;
    renderHistory();
  }

  // ------------------------------------------------------------- calibration

  const CALIB_SECS = 6;
  const CALIB_SEGS = 28;
  const calib = {
    active: false,
    raf: 0,       // interval handle for the tick loop
    startT: 0,
    lastT: 0,
    raw: 0,       // latest fasttr://level payload
    lvl: 0,       // smoothed display level
    segs: [],
    fallback: 0,
  };

  function buildCalibMeter() {
    const meter = el('calib-meter');
    if (!meter) return;
    for (let i = 0; i < CALIB_SEGS; i++) {
      const s = document.createElement('span');
      s.className = 'cseg';
      s.style.setProperty('--p', (i / (CALIB_SEGS - 1)).toFixed(3));
      meter.appendChild(s);
      calib.segs.push(s);
    }
  }

  function paintMeter() {
    const litThresh = calib.lvl;
    for (let i = 0; i < calib.segs.length; i++) {
      calib.segs[i].classList.toggle('lit', litThresh >= (i + 0.6) / CALIB_SEGS);
    }
  }

  function calibTick() {
    if (!calib.active) return;
    const now = performance.now();
    const t = Math.max(0, (now - calib.startT) / 1000);
    const remaining = Math.max(0, CALIB_SECS - t);

    // countdown numeral — whole seconds, calm
    const count = el('calib-count');
    if (count) {
      count.textContent = remaining > 0.05 ? String(Math.min(CALIB_SECS, Math.ceil(remaining))) : '···';
    }

    // thin progress hairline
    const fill = el('calib-prog-fill');
    if (fill) fill.style.width = Math.min(100, (t / CALIB_SECS) * 100).toFixed(1) + '%';

    // once time is up the backend is writing the profile — say so
    const state = el('calib-state');
    if (state && t >= CALIB_SECS) state.textContent = 'kaydediliyor…';

    // level envelope — fast attack, slow release, like the overlay
    const dt = Math.min(0.25, Math.max(0.005, (now - calib.lastT) / 1000));
    calib.lastT = now;
    const target = Math.min(1, calib.raw * 2.8);
    const tau = target > calib.lvl ? 0.055 : 0.3;
    calib.lvl += (target - calib.lvl) * (1 - Math.exp(-dt / tau));
    paintMeter();
  }

  function calibReset() {
    calib.active = false;
    clearInterval(calib.raf);
    clearTimeout(calib.fallback);
    calib.raw = 0;
    calib.lvl = 0;
    const idle = el('calib-idle');
    const live = el('calib-live');
    const meter = el('calib-meter');
    if (idle) idle.hidden = false;
    if (live) live.hidden = true;
    if (meter) meter.classList.remove('ok', 'bad');
    paintMeter();
    const fill = el('calib-prog-fill');
    if (fill) fill.style.width = '0%';
    const state = el('calib-state');
    if (state) state.textContent = 'doğal konuş — ne söylediğin önemli değil';
  }

  function onCalibResult(ok, errMsg) {
    if (!calib.active) return;
    clearInterval(calib.raf);
    clearTimeout(calib.fallback);
    const meter = el('calib-meter');
    const state = el('calib-state');
    const count = el('calib-count');
    const fill = el('calib-prog-fill');
    if (count) count.textContent = '';
    if (ok) {
      if (meter) meter.classList.add('ok');
      if (fill) fill.style.width = '100%';
      if (state) state.textContent = 'ses imzan güncellendi';
      toast('ses profili güncellendi');
      renderViStatus();
      setTimeout(calibReset, 1200);
    } else {
      if (meter) meter.classList.add('bad');
      if (state) state.textContent = 'yeterli ses yakalanamadı';
      setTimeout(() => {
        calibReset();
        const err = el('calib-err');
        if (err) {
          err.textContent = errMsg || 'çok sessizdi — tekrar dene';
          err.hidden = false;
        }
      }, 650);
    }
    calib.active = false;
  }

  async function startCalibration() {
    if (calib.active) return;
    const err = el('calib-err');
    if (err) err.hidden = true;
    const idle = el('calib-idle');
    const live = el('calib-live');
    if (idle) idle.hidden = true;
    if (live) live.hidden = false;
    calib.active = true;
    calib.raw = 0;
    calib.lvl = 0;
    calib.startT = performance.now();
    calib.lastT = calib.startT;
    calib.raf = setInterval(calibTick, 50);
    // if the result event never arrives, fail soft instead of hanging
    calib.fallback = setTimeout(
      () => onCalibResult(false, 'sonuç alınamadı — tekrar dene'),
      (CALIB_SECS + 4.5) * 1000
    );
    await inv('cmd_start_calibration');
  }

  function listenCalibEvents() {
    if (!evt || !evt.listen) return;
    evt.listen('fasttr://calibration', (ev) => onCalibResult(!!ev.payload));
    evt.listen('fasttr://level', (ev) => {
      const v = Number(ev.payload);
      if (!isNaN(v)) calib.raw = v;
    });
  }

  // -------------------------------------------------------------- test strip

  function renderTestHint() {
    const key = el('ts-key');
    if (!key) return;
    const modNames = { 17: 'ctrl', 16: 'shift', 18: 'alt' };
    const parts = (config.hotkey_modifiers || []).map((m) => modNames[m] || '').filter(Boolean);
    const pair = vkList.find(([vk]) => vk === config.hotkey_primary);
    if (pair && pair[1]) parts.push(String(pair[1]).toLocaleLowerCase('tr'));
    if (parts.length) key.textContent = parts.join(' + ');
  }

  // ------------------------------------------------ test dictation (in-app)

  // The global keyboard hook cannot see keystrokes aimed at our own window,
  // so the test strip tracks the configured combo with plain DOM key events
  // and feeds them into the backend dispatcher via cmd_test_session.

  const VK_CODE = {
    0xA0: 'ShiftLeft', 0xA1: 'ShiftRight',
    0xA2: 'ControlLeft', 0xA3: 'ControlRight',
    0xA4: 'AltLeft', 0xA5: 'AltRight',
    0x5B: 'MetaLeft', 0x5C: 'MetaRight',
    0x20: 'Space', 0x0D: 'Enter', 0x09: 'Tab', 0x1B: 'Escape',
    0x08: 'Backspace', 0x2E: 'Delete', 0x2D: 'Insert',
    0x24: 'Home', 0x23: 'End', 0x21: 'PageUp', 0x22: 'PageDown',
    0x25: 'ArrowLeft', 0x26: 'ArrowUp', 0x27: 'ArrowRight', 0x28: 'ArrowDown',
    0x14: 'CapsLock', 0x2C: 'PrintScreen', 0x91: 'ScrollLock', 0x13: 'Pause',
    0x90: 'NumLock', 0x5D: 'ContextMenu',
  };

  function vkToCode(vk) {
    if (VK_CODE[vk]) return VK_CODE[vk];
    if (vk >= 0x30 && vk <= 0x39) return 'Digit' + String.fromCharCode(vk);
    if (vk >= 0x41 && vk <= 0x5A) return 'Key' + String.fromCharCode(vk);
    if (vk >= 0x70 && vk <= 0x87) return 'F' + (vk - 0x6F);
    if (vk >= 0x60 && vk <= 0x69) return 'Numpad' + (vk - 0x60);
    return null;
  }

  function vkModName(vk) {
    if (vk === 0x10 || vk === 0xA0 || vk === 0xA1) return 'Shift';
    if (vk === 0x11 || vk === 0xA2 || vk === 0xA3) return 'Control';
    if (vk === 0x12 || vk === 0xA4 || vk === 0xA5) return 'Alt';
    if (vk === 0x5B || vk === 0x5C) return 'Meta';
    return null;
  }

  function testKeyMatches(e, vk) {
    // Generic modifier VKs (0x10-0x12) match either side via e.key;
    // everything else matches the physical key via e.code.
    if (vk >= 0x10 && vk <= 0x12) return e.key === vkModName(vk);
    return e.code === vkToCode(vk);
  }

  let testHeld = false;

  function wireTestHotkey() {
    document.addEventListener('keydown', (e) => {
      if (e.repeat || testHeld || !config.hotkey_primary) return;
      if (!testKeyMatches(e, config.hotkey_primary)) return;
      const modsOk = (config.hotkey_modifiers || []).every((m) => {
        const name = vkModName(m);
        return name ? e.getModifierState(name) : false;
      });
      if (!modsOk) return;
      testHeld = true;
      e.preventDefault();
      inv('cmd_test_session', { start: true });
    });
    document.addEventListener('keyup', (e) => {
      if (!testHeld || !testKeyMatches(e, config.hotkey_primary)) return;
      testHeld = false;
      inv('cmd_test_session', { start: false });
    });
    // If the window loses focus mid-hold, release so the session cannot wedge.
    window.addEventListener('blur', () => {
      if (!testHeld) return;
      testHeld = false;
      inv('cmd_test_session', { start: false });
    });
  }

  function listenTestFinal() {
    if (!evt || !evt.listen) return;
    // Overlay state doubles as the strip's recording glow.
    evt.listen('fasttr://state', (ev) => {
      const strip = el('teststrip');
      if (strip) strip.classList.toggle('rec', ev.payload === 'listening');
    });
    evt.listen('fasttr://test-final', (ev) => {
      const inp = el('test-input');
      const text = String((ev && ev.payload) || '');
      if (!inp || !text) return;
      const start = inp.selectionStart == null ? inp.value.length : inp.selectionStart;
      const end = inp.selectionEnd == null ? start : inp.selectionEnd;
      const gap = start > 0 && !/s$/.test(inp.value.slice(0, start)) ? ' ' : '';
      inp.value = inp.value.slice(0, start) + gap + text + inp.value.slice(end);
      inp.selectionStart = inp.selectionEnd = start + gap.length + text.length;
      inp.focus();
    });
  }

  // -------------------------------------------------------------- navigation

  function showCat(name) {
    document.querySelectorAll('.nav-item').forEach((item) => {
      item.classList.toggle('on', item.dataset.cat === name);
    });
    document.querySelectorAll('.cat').forEach((cat) => {
      cat.classList.toggle('on', cat.id === 'cat-' + name);
    });
    const main = el('content');
    if (main) main.scrollTop = 0;
    if (name === 'gecmis') loadHistory();
  }

  // --------------------------------------------------------------- wiring

  function wire() {
    document.querySelectorAll('.nav-item').forEach((item) => {
      item.addEventListener('click', () => showCat(item.dataset.cat));
    });

    document.querySelectorAll('#mode-seg .seg-btn').forEach((btn) => {
      btn.addEventListener('click', () => {
        config.overlay_mode = btn.dataset.mode;
        renderMode();
        save();
      });
    });

    document.querySelectorAll('#iso-seg .seg-btn').forEach((btn) => {
      btn.addEventListener('click', () => {
        config.isolation_engine = btn.dataset.iso;
        renderIso();
        save();
      });
    });

    const pk = el('primary-key');
    if (pk) pk.addEventListener('change', (e) => {
      config.hotkey_primary = Number(e.target.value);
      renderTestHint();
      save();
    });

    document.querySelectorAll('#mod-chips .chip').forEach((chip) => {
      chip.addEventListener('click', () => {
        const mod = Number(chip.dataset.mod);
        const i = config.hotkey_modifiers.indexOf(mod);
        if (i >= 0) config.hotkey_modifiers.splice(i, 1);
        else config.hotkey_modifiers.push(mod);
        chip.classList.toggle('on');
        renderTestHint();
        save();
      });
    });

    const micSel = el('mic-select');
    if (micSel) micSel.addEventListener('change', (e) => {
      config.microphone = e.target.value;
      const note = el('mic-note');
      if (note) note.style.opacity = 1;
      save();
    });

    const modelSel = el('model-select');
    if (modelSel) modelSel.addEventListener('change', (e) => {
      config.model = e.target.value;
      save();
    });

    const toggle = (id, key) => {
      const t = el(id);
      if (!t || !t.parentElement) return;
      t.parentElement.addEventListener('click', () => {
        config[key] = !config[key];
        t.classList.toggle('on', config[key]);
        save();
      });
    };
    toggle('tgl-sounds', 'sounds');
    toggle('tgl-restore', 'restore_clipboard');
    toggle('tgl-startup', 'launch_at_startup');
    toggle('tgl-voicecmd', 'voice_commands');

    const hue = el('hue');
    if (hue) hue.addEventListener('input', (e) => {
      config.accent_hue = Number(e.target.value);
      if (config.accent_neutral) config.accent_neutral = '';
      applyHue(config.accent_hue);
      renderAccent();
      save();
    });

    document.querySelectorAll('#swatches .sw').forEach((sw) => {
      sw.addEventListener('click', () => {
        if (sw.dataset.neutral) {
          config.accent_neutral = sw.dataset.neutral;
        } else {
          config.accent_hue = Number(sw.dataset.hue);
          config.accent_neutral = '';
          applyHue(config.accent_hue);
          if (hue) hue.value = config.accent_hue;
        }
        renderAccent();
        save();
      });
    });

    document.querySelectorAll('.pos-dot').forEach((dot) => {
      dot.addEventListener('click', () => {
        config.overlay_position = dot.dataset.pos;
        renderPos();
        save();
      });
    });

    document.querySelectorAll('.wave-card').forEach((card) => {
      card.addEventListener('click', () => {
        config.wave_theme = card.dataset.theme;
        renderWave();
        save();
      });
    });

    const addBtn = el('dict-add');
    if (addBtn) addBtn.addEventListener('click', () => {
      if (!Array.isArray(config.dictionary)) config.dictionary = [];
      config.dictionary.push({ kind: 'hotword', phrase: '', replacement: '', app: '' });
      renderDict(true);
    });

    const search = el('hist-search');
    if (search) search.addEventListener('input', renderHistory);

    const clearBtn = el('hist-clear');
    if (clearBtn) clearBtn.addEventListener('click', async () => {
      await inv('cmd_clear_history');
      await loadHistory();
      toast('geçmiş temizlendi');
    });

    // calibration
    const calibBtn = el('calib-btn');
    if (calibBtn) calibBtn.addEventListener('click', startCalibration);

    const enrollClear = el('enroll-clear');
    if (enrollClear) enrollClear.addEventListener('click', async () => {
      if (calib.active) return;
      await inv('cmd_clear_enrollment');
      renderViStatus();
      toast('profil silindi — sonraki diktelerde yeniden oluşur');
    });

    // app profiles
    const appAdd = el('app-add');
    if (appAdd) appAdd.addEventListener('click', () => {
      if (!Array.isArray(config.app_profiles)) config.app_profiles = [];
      config.app_profiles.push({ app: '', model: '', isolation_engine: '' });
      renderAppRows(true);
    });

    // test strip — click anywhere on the bar to focus the input
    const strip = el('teststrip');
    const testInput = el('test-input');
    if (strip && testInput) {
      strip.addEventListener('click', (e) => {
        if (e.target !== testInput) testInput.focus();
      });
    }
  }

  async function boot() {
    const [cfg, vk] = await Promise.all([
      inv('cmd_get_config'),
      inv('cmd_vk_label_list'),
    ]);
    config = Object.assign({}, DEFAULTS, cfg || {});
    if (!Array.isArray(config.hotkey_modifiers)) config.hotkey_modifiers = [];
    if (!Array.isArray(config.dictionary)) config.dictionary = [];
    if (!Array.isArray(config.app_profiles)) config.app_profiles = [];
    vkList = Array.isArray(vk) ? vk : [];

    applyHue(config.accent_hue ?? 28);
    const hueInput = el('hue');
    if (hueInput) hueInput.value = config.accent_hue ?? 28;

    renderHotkey();
    renderToggles();
    renderMode();
    renderIso();
    renderAccent();
    renderPos();
    renderWave();
    renderDict();
    await renderMics();
    await renderModels();
    renderAppRows();
    renderViStatus();
    renderTestHint();
    buildCalibMeter();
    listenCalibEvents();
    wireTestHotkey();
    listenTestFinal();
    wire();
    startWaveLoop();
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', boot);
  } else {
    boot();
  }
})();
