/* fasttr overlay — wave physics, state machine, transcript rendering,
 * mode-aware layout (full/mini) + self-sizing window.
 *
 * The capsule measures itself and asks the native side to hug it: the
 * acrylic blur is applied to the whole window, so the window must match
 * the capsule's silhouette for the glass to look right.
 *
 * Wave rendering is themeable ("bars" | "string") — both themes draw into
 * the same canvas behind a common renderer interface:
 *   resize(w, h, mode)                        — layout changed
 *   frame(ctx, t, dt, w, h, level, state, mode, accent) — draw one frame
 */

(function () {
  const { event, core } = window.__TAURI__;

  const stage = document.getElementById('stage');
  const capsule = document.getElementById('capsule');
  const statusLabel = document.getElementById('status-label');
  const statusEl = document.getElementById('status');
  const transcriptWrap = document.getElementById('transcript-wrap');
  const transcriptEl = document.getElementById('transcript');
  const hintEl = document.getElementById('hint');
  const canvas = document.getElementById('wave');
  const ctx = canvas.getContext('2d');

  // ------------------------------------------------------------ state

  let state = 'hidden';
  let mode = 'full';        // 'full' | 'mini'
  let idleVisibility = 'auto'; // 'auto' | 'always' | 'hidden'
  let idleVisible = false;
  let micLevel = 0;
  let level = 0;
  let hue = 28;
  let accentNeutral = '';   // '' | 'white' | 'black'
  let waveTheme = 'bars';   // 'bars' | 'string'
  let running = false;
  let lastT = 0;

  // ------------------------------------------------------------ accent
  // One place that decides what the wave actually looks like. The neutral
  // accents override the hue-driven amber; everything downstream (both
  // themes) reads colors from this object.

  function computeAccent(h, neutral) {
    if (neutral === 'white') {
      return {
        c0: 'hsl(0 0% 95%)', c1: 'hsl(0 0% 79%)',
        glow: 'hsl(0 0% 88%)', glowH: 0, glowS: 0, glowL: 88,
        scan: 'hsl(0 0% 99%)',
        dim: true, glowScale: 0.7,
      };
    }
    if (neutral === 'black') {
      return {
        c0: 'hsl(0 0% 12%)', c1: 'hsl(0 0% 26%)',
        glow: 'hsl(0 0% 78%)', glowH: 0, glowS: 0, glowL: 78,
        scan: 'hsl(0 0% 48%)',
        // already near-black on dark glass — never dim it further
        dim: false, glowScale: 0.5,
      };
    }
    return {
      c0: `hsl(${h} 96% 64%)`, c1: `hsl(${h + 22} 92% 58%)`,
      glow: `hsl(${h} 90% 60%)`, glowH: h, glowS: 90, glowL: 60,
      scan: `hsl(${h + 10} 100% 80%)`,
      dim: true, glowScale: 1,
    };
  }

  let accent = computeAccent(hue, accentNeutral);

  function applyAccent() {
    accent = computeAccent(hue, accentNeutral);
    document.documentElement.style.setProperty('--hue', hue);
    document.documentElement.style.setProperty('--accent', accent.c0);
  }

  // ------------------------------------------------------ self-sizing

  // How much breathing room the window leaves around the capsule.
  const PAD_X = 10;
  const PAD_BOTTOM = 6;
  const PAD_TOP = 6;

  let lastReported = { w: 0, h: 0 };
  let resizeTimer = null;

  function measureAndReport() {
    // The window no longer resizes — composition sprite updates are cheap,
    // so stream every frame; the blur tracks the capsule exactly, even
    // mid-animation.
    const rect = capsule.getBoundingClientRect();
    if (rect.width < 2) return;
    if (Math.abs(rect.width - lastReported.w) < 0.5 && Math.abs(rect.height - lastReported.h) < 0.5
        && Math.abs(rect.x - (lastReported.x || 0)) < 0.5 && Math.abs(rect.y - (lastReported.y || 0)) < 0.5) return;
    lastReported = { w: rect.width, h: rect.height, x: rect.x, y: rect.y };
    const radius = parseFloat(getComputedStyle(capsule).borderTopLeftRadius) || rect.height / 2;
    core.invoke('cmd_overlay_resize', {
      width: 0, height: 0,
      x: rect.x, y: rect.y,
      capsuleWidth: rect.width, capsuleHeight: rect.height,
      radius,
    }).catch(() => {});
  }

  // ResizeObserver misses nothing, but CSS transitions land between its
  // notifications — a light rAF pump while visible keeps tracking exact.
  (function pump() { measureAndReport(); requestAnimationFrame(pump); })();

  if ('ResizeObserver' in window) {
    new ResizeObserver(measureAndReport).observe(capsule);
  }

  // ------------------------------------------------------------ bars theme
  // The original visualization, extracted verbatim behind the renderer
  // interface. Physics, feel and scan behavior are unchanged.

  function createBarsRenderer() {
    let bars = [];
    let scanPhase = 0;
    let grad = null;
    let gradW = 0;
    let gradAccent = null;

    function resize(w, h, m) {
      // mini mode: few, well-spaced bars — "az var"
      const spacing = m === 'mini' ? 10 : 7;
      const n = Math.max(m === 'mini' ? 7 : 18, Math.floor(w / spacing));
      if (bars.length !== n) {
        bars = Array.from({ length: n }, (_, i) => ({
          v: 0.02,
          vel: 0,
          f1: 1.1 + (i % 5) * 0.23,
          f2: 2.3 + (i % 7) * 0.31,
          ph: i * 1.7,
        }));
      }
      grad = null; // width-dependent — rebuild lazily
    }

    function noise(t, bar, i) {
      const n = bars.length;
      const x = (i / (n - 1)) * 2 - 1;
      const shape = 1 - x * x * 0.75;
      const a = Math.sin(t * bar.f1 + bar.ph) * 0.5 + 0.5;
      const b = Math.sin(t * bar.f2 + bar.ph * 2.3) * 0.5 + 0.5;
      return shape * (0.35 + 0.65 * (a * 0.6 + b * 0.4));
    }

    function frame(cx, t, dt, w, h, lvl, st, m, ac) {
      cx.clearRect(0, 0, w, h);

      const n = bars.length;
      if (n === 0) return;
      const bw = 3;
      const gap = Math.max(2, (w - n * bw) / (n - 1));
      const mid = h / 2;

      scanPhase += st === 'finalizing' ? 0.14 : 0;

      if (gradAccent !== ac || gradW !== w || !grad) {
        grad = cx.createLinearGradient(0, 0, w, 0);
        grad.addColorStop(0, ac.c0);
        grad.addColorStop(1, ac.c1);
        gradW = w;
        gradAccent = ac;
      }
      cx.fillStyle = grad;
      cx.shadowColor = `hsl(${ac.glowH} ${ac.glowS}% ${ac.glowL}% / ${(0.35 + lvl * 0.4) * ac.glowScale})`;
      cx.shadowBlur = 6 + lvl * 10;

      const idle = m === 'mini'
        ? 0.10 + Math.sin(t * 1.4) * 0.03   // mini breathes a little even at rest
        : 0.06 + Math.sin(t * 1.8) * 0.02;

      for (let i = 0; i < n; i++) {
        const bar = bars[i];
        let tv;
        if (st === 'finalizing') {
          const x = (i / (n - 1)) * Math.PI * 2;
          tv = 0.10 + 0.42 * Math.pow(Math.max(0, Math.sin(x * 2 - scanPhase)), 3);
        } else if (st === 'inserting') {
          tv = 0.03;
        } else if (st === 'hidden' || st === 'idle') {
          // mini-mode resting state: gentle static presence
          tv = idle * noise(t * 0.6, bar, i);
        } else {
          const amp = idle + lvl * 1.1;
          tv = Math.min(1.12, amp * noise(t, bar, i) * (0.55 + lvl * 0.9));
        }

        bar.vel += (tv - bar.v) * 0.16;
        bar.vel *= 0.74;
        bar.v += bar.vel;

        const bh = Math.max(2.2, bar.v * (h - 4));
        const x = i * (bw + gap);
        const y = mid - bh / 2;
        cx.beginPath();
        cx.roundRect(x, y, bw, bh, bw / 2);
        cx.fill();
      }
      cx.shadowBlur = 0;
    }

    return { resize, frame };
  }

  // ------------------------------------------------------------ string theme
  // "tel" — a tensioned string pinned at both ends. Displacement is a
  // superposition of the first four fixed-end modes sin(nπx/L), driven by
  // the voice envelope. Slight inharmonicity detunes the overtones so the
  // shape never exactly repeats — like a real stiff string. A short
  // phosphor-style trail renders the vibration envelope the way the eye
  // perceives a real fast-moving string.

  function createStringRenderer() {
    const TAU = Math.PI * 2;
    const MODES = 4;
    const MAXN = 192;                 // max horizontal samples
    const MODE_W = [0.62, 0.22, 0.11, 0.05];   // harmonic weights (sum 1)
    const HARM_BOOST = [0, 0.4, 0.75, 1.0];    // extra partials when driven hard
    const INHARM = 0.004;                      // inharmonicity coefficient
    const PH = [0, 2.1, 4.4, 1.2];             // mode phases at t=0
    const F1 = 1.9;                            // fundamental, Hz
    const TRAIL_TAU = 0.075;                   // afterimage decay, seconds
    const ERASE_BLACK = '#000';
    const EMPTY_DASH = [];

    const shapes = new Float32Array(MAXN * MODES); // shapes[k*MAXN + i]
    const xs = new Float32Array(MAXN);
    const ys = new Float32Array(MAXN);
    const coeff = new Float32Array(MODES);
    const phases = new Float32Array(PH);
    const scanDash = [0, 0];

    let count = 0;
    let maxAmp = 8;
    let env = 0;          // amplitude envelope — the string's own slower follower
    let curMid = 0;       // pass-shared trace params, mutated per frame
    let grad = null;
    let gradW = 0;
    let gradAccent = null;

    function resize(w, h) {
      count = Math.max(48, Math.min(MAXN, Math.round(w / 3.2)));
      const span = Math.max(8, w - 4);          // 2px inset each side
      for (let i = 0; i < count; i++) {
        const u = i / (count - 1);
        xs[i] = 2 + u * span;
        for (let k = 0; k < MODES; k++) {
          shapes[k * MAXN + i] = Math.sin(Math.PI * (k + 1) * u);
        }
      }
      maxAmp = Math.max(2, (h / 2 - 2) * 0.9);
      const dash = Math.max(14, w * 0.20);
      scanDash[0] = dash;
      scanDash[1] = Math.max(dash, w - dash);   // one bright pulse at a time
      grad = null;
    }

    function tracePath(cx) {
      cx.beginPath();
      cx.moveTo(xs[0], curMid + ys[0]);
      for (let i = 1; i < count; i++) {
        cx.lineTo(xs[i], curMid + ys[i]);
      }
    }

    function frame(cx, t, dt, w, h, lvl, st, m, ac) {
      // ---- amplitude envelope: gentle attack, exponential ring-out.
      // Chained after the shared level smoother, so the response is
      // second-order — the string swells and keeps ringing briefly after
      // the voice stops, like a plucked instrument.
      let target;
      if (st === 'listening') target = lvl;
      else if (st === 'finalizing') target = 0.30;
      else target = 0;
      const tau = target > env ? 0.085 : 0.30;
      env += (target - env) * (1 - Math.exp(-dt / tau));
      if (target === 0 && env < 0.004) env = 0; // snap to true silence: dead flat

      // ---- phosphor afterimage: erase a fraction of the previous frame
      // instead of clearing. A real string moves too fast to see; this is
      // what persistence of vision looks like, and it keeps the endpoints
      // visibly pinned while the middle blooms.
      cx.globalCompositeOperation = 'destination-out';
      cx.fillStyle = ERASE_BLACK;
      cx.globalAlpha = 1 - Math.exp(-dt / TRAIL_TAU);
      cx.fillRect(0, 0, w, h);
      cx.globalCompositeOperation = 'source-over';
      cx.globalAlpha = 1;

      if (count === 0) return;

      // ---- mode coefficients. Phase is integrated per frame (not f·t),
      // so the amplitude-dependent tension shift never causes phase jumps.
      const es = Math.pow(env, 0.75);            // low levels stay visible
      const energy = env * 1.6 > 1 ? 1 : env * 1.6;
      const amp = maxAmp * es;
      const f1 = F1 * (1 + 0.06 * env);         // harder drive, tighter string
      for (let k = 0; k < MODES; k++) {
        const n = k + 1;
        phases[k] += TAU * f1 * n * (1 + INHARM * n * n) * dt;
        if (phases[k] > TAU) phases[k] -= TAU;
        coeff[k] = amp * MODE_W[k] * (1 + HARM_BOOST[k] * energy) * Math.sin(phases[k]);
      }

      // ---- displacement field: y(x) = Σ cₖ sin(nₖπx/L) — exactly zero at
      // both endpoints by construction, maximal freedom in the middle.
      const s1 = MAXN, s2 = MAXN * 2, s3 = MAXN * 3;
      const c0v = coeff[0], c1v = coeff[1], c2v = coeff[2], c3v = coeff[3];
      for (let i = 0; i < count; i++) {
        ys[i] = c0v * shapes[i] + c1v * shapes[s1 + i]
              + c2v * shapes[s2 + i] + c3v * shapes[s3 + i];
      }

      curMid = h / 2;
      cx.lineCap = 'round';
      cx.lineJoin = 'round';

      const gScale = ac.glowScale;

      // ---- soft halo, only when energized — two wide faint passes under
      // the hairline core. Alpha rides on globalAlpha: no string building,
      // no allocations in the hot loop.
      if (energy > 0.015) {
        cx.strokeStyle = ac.glow;
        cx.globalAlpha = 0.14 * energy * gScale;
        cx.lineWidth = 5.5;
        tracePath(cx);
        cx.stroke();
        cx.globalAlpha = 0.26 * energy * gScale;
        cx.lineWidth = 2.6;
        tracePath(cx);
        cx.stroke();
      }

      // ---- the string itself: hairline at rest, swelling slightly with
      // drive. Neutral-black stays at full ink — dimming would erase it.
      if (gradAccent !== ac || gradW !== w || !grad) {
        grad = cx.createLinearGradient(0, 0, w, 0);
        grad.addColorStop(0, ac.c0);
        grad.addColorStop(1, ac.c1);
        gradW = w;
        gradAccent = ac;
      }
      cx.strokeStyle = grad;
      cx.globalAlpha = ac.dim ? 0.42 + 0.58 * (env * 2.2 > 1 ? 1 : env * 2.2) : 1;
      cx.lineWidth = 1.25 + 0.55 * es;
      tracePath(cx);
      cx.stroke();

      // ---- finalizing: a bright pulse travels along the string — the
      // scan shimmer the bars get, translated into this medium.
      if (st === 'finalizing') {
        const period = scanDash[0] + scanDash[1];
        cx.setLineDash(scanDash);
        cx.lineDashOffset = -((t * w * 1.1) % period);
        cx.strokeStyle = ac.scan;
        cx.globalCompositeOperation = 'lighter';
        cx.globalAlpha = 0.22;
        cx.lineWidth = 5.0;
        tracePath(cx);
        cx.stroke();
        cx.globalAlpha = 0.85;
        cx.lineWidth = 2.6;
        tracePath(cx);
        cx.stroke();
        cx.globalCompositeOperation = 'source-over';
        cx.setLineDash(EMPTY_DASH);
        cx.lineDashOffset = 0;
      }

      cx.globalAlpha = 1;
    }

    return { resize, frame };
  }

  const renderers = {
    bars: createBarsRenderer(),
    string: createStringRenderer(),
  };
  let activeRenderer = renderers.bars;

  function resizeCanvas() {
    const dpr = devicePixelRatio || 1;
    const rect = canvas.getBoundingClientRect();
    if (rect.width === 0) return;
    canvas.width = rect.width * dpr;
    canvas.height = rect.height * dpr;
    const w = canvas.width / dpr;
    const h = canvas.height / dpr;
    renderers.bars.resize(w, h, mode);
    renderers.string.resize(w, h, mode);
  }

  function applyTheme(next) {
    waveTheme = next === 'string' ? 'string' : 'bars';
    activeRenderer = renderers[waveTheme];
    document.body.dataset.waveTheme = waveTheme;
    // hard-clear once so no afterimage leaks across themes
    const dpr = devicePixelRatio || 1;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    resizeCanvas();
  }

  // ------------------------------------------------------------ waveform

  function tick(now) {
    if (!running) return;
    const t = now / 1000;
    const dt = lastT ? Math.min(0.1, Math.max(0.001, t - lastT)) : 0.016;
    lastT = t;

    // shared level follower — fast attack, slow release; the string theme
    // chains its own envelope after this for a second-order feel.
    const target = state === 'listening' ? Math.min(1, micLevel * 2.4) : 0;
    if (target > level) level += (target - level) * 0.45;
    else level += (target - level) * 0.07;

    document.documentElement.style.setProperty('--level', level.toFixed(3));

    const dpr = devicePixelRatio || 1;
    const w = canvas.width / dpr;
    const h = canvas.height / dpr;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    activeRenderer.frame(ctx, t, dt, w, h, level, state, mode, accent);

    requestAnimationFrame(tick);
  }

  function startLoop() {
    if (!running) {
      running = true;
      resizeCanvas();
      requestAnimationFrame(tick);
    }
  }

  // ------------------------------------------------------------ transcript

  function renderTranscript(text) {
    if (mode === 'mini') return; // mini never shows text
    const trimmed = (text || '').trim();
    if (!trimmed) {
      transcriptWrap.classList.remove('open');
      transcriptEl.innerHTML = '';
      return;
    }
    transcriptWrap.classList.add('open');
    const words = trimmed.split(/\s+/);
    const pendingCount = Math.min(3, words.length);
    const stable = words.slice(0, words.length - pendingCount).join(' ');
    const pending = words.slice(words.length - pendingCount).join(' ');
    transcriptEl.innerHTML =
      escapeHtml(stable) +
      (stable ? ' ' : '') +
      '<span class="pending">' + escapeHtml(pending) + '</span>';
    transcriptEl.scrollTop = transcriptEl.scrollHeight;
  }

  function escapeHtml(s) {
    return s.replace(/[&<>"']/g, (c) => ({
      '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;',
    }[c]));
  }

  // ------------------------------------------------------------ states

  const LABELS = {
    listening: 'dinleniyor',
    finalizing: 'yazılıyor',
    inserting: 'hazır',
  };

  function refreshIdleVisible() {
    idleVisible = idleVisibility === 'always'
      || (idleVisibility === 'auto' && mode === 'mini');
    document.body.dataset.idleVisible = idleVisible ? 'true' : 'false';
  }

  function setState(next) {
    state = next;
    capsule.dataset.state = next;

    if (next === 'hidden' && !idleVisible) {
      capsule.classList.remove('visible');
      capsule.classList.add('leaving');
      stage.classList.remove('visible');
      setTimeout(() => capsule.classList.remove('leaving'), 260);
    } else {
      capsule.classList.remove('leaving');
      capsule.classList.add('visible');
      stage.classList.add('visible');
      statusLabel.textContent = next === 'hidden' ? 'beklemede' : (LABELS[next] || next);
      startLoop();
    }
    if (mode === 'mini') statusEl.style.display = 'none';
    measureAndReport();
  }

  let hintTimer = null;
  function showHint(text) {
    if (mode === 'mini') return;
    hintEl.textContent = text;
    hintEl.classList.add('open');
    clearTimeout(hintTimer);
    hintTimer = setTimeout(() => hintEl.classList.remove('open'), 2600);
  }

  // ------------------------------------------------------------ modes

  function applyMode(nextMode) {
    mode = nextMode;
    document.body.dataset.mode = mode;
    refreshIdleVisible();
    transcriptWrap.classList.remove('open');
    transcriptEl.innerHTML = '';
    resizeCanvas();
    statusEl.style.display = mode === 'mini' ? 'none' : '';
    if (state !== 'hidden' || idleVisible) {
      capsule.classList.add('visible');
      stage.classList.add('visible');
      startLoop();
    } else {
      capsule.classList.remove('visible');
      stage.classList.remove('visible');
    }
    measureAndReport();
  }

  // ------------------------------------------------------------ events

  function applyConfigLive(p) {
    if (!p) return;
    let accentDirty = false;
    if (p.accent_hue != null && p.accent_hue !== hue) {
      hue = p.accent_hue;
      accentDirty = true;
    }
    if (p.accent_neutral != null && p.accent_neutral !== accentNeutral) {
      accentNeutral = p.accent_neutral;
      accentDirty = true;
    }
    if (accentDirty) applyAccent();

    if (p.wave_theme != null) {
      const next = p.wave_theme === 'string' ? 'string' : 'bars';
      if (next !== waveTheme) applyTheme(next);
    }

    // the backend historically sends {mode}, the full config object uses
    // overlay_mode — accept both; reapply only on actual change so an
    // unrelated settings save doesn't wipe a live transcript.
    if (p.overlay_idle_visibility != null && p.overlay_idle_visibility !== idleVisibility) {
      idleVisibility = p.overlay_idle_visibility;
      refreshIdleVisible();
      setState(state);
    }
    const nextMode = p.overlay_mode || p.mode;
    if (nextMode && nextMode !== mode) applyMode(nextMode);
  }

  async function boot() {
    try {
      const cfg = await core.invoke('cmd_get_config');
      hue = cfg.accent_hue ?? 28;
      accentNeutral = cfg.accent_neutral || '';
      waveTheme = cfg.wave_theme === 'string' ? 'string' : 'bars';
      idleVisibility = cfg.overlay_idle_visibility || 'auto';
      applyAccent();
      applyTheme(waveTheme);
      refreshIdleVisible();
      applyMode(cfg.overlay_mode === 'mini' ? 'mini' : 'full');
    } catch (e) { /* defaults */ }

    await event.listen('fasttr://state', (ev) => setState(ev.payload));
    await event.listen('fasttr://partial', (ev) => renderTranscript(ev.payload));
    await event.listen('fasttr://final', (ev) => renderTranscript(ev.payload));
    await event.listen('fasttr://level', (ev) => { micLevel = ev.payload; });
    await event.listen('fasttr://level-mini', (ev) => { micLevel = ev.payload; });
    await event.listen('fasttr://hint', (ev) => showHint(ev.payload));
    await event.listen('fasttr://config', (ev) => applyConfigLive(ev.payload));
    window.addEventListener('resize', resizeCanvas);

    // initial measurement once fonts/layout settle
    setTimeout(measureAndReport, 250);
    setTimeout(measureAndReport, 900);
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', boot);
  } else {
    boot();
  }
})();
