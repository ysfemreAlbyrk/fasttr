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
  let glowOn = true;          // config.capsule_glow — kills the bloom layer

  function applyAccent() {
    accent = computeAccent(hue, accentNeutral);
    if (!glowOn) accent.glowScale = 0;
    document.documentElement.style.setProperty('--hue', hue);
    document.documentElement.style.setProperty('--accent', accent.c0);
  }

  // ------------------------------------------------------ self-sizing

  // How much breathing room the window leaves around the capsule.
  const PAD_X = 10;
  const PAD_BOTTOM = 6;
  const PAD_TOP = 6;

  let lastSprite = { w: 0, h: 0, x: 0, y: 0, opacity: -1 };
  let lastRegion = { w: 0, h: 0, x: 0, y: 0 };
  let regionTimer = null;
  let lastRegionAt = 0;

  function measureAndReport(forceRegion) {
    // The window no longer resizes — composition sprite updates are cheap,
    // so stream every frame; the blur tracks the capsule's box and opacity
    // exactly, even mid-animation. The native window region (hit-test/paint
    // clip) is refreshed far less often: SetWindowRgn on every frame causes
    // visible flicker on Windows 10, and the 20px region padding already
    // covers the small scale/translate pop inside the layout box.
    const rect = capsule.getBoundingClientRect();
    if (rect.width < 2) return;
    const cs = getComputedStyle(capsule);
    const opacity = parseFloat(cs.opacity);
    const elOpacity = Number.isFinite(opacity) ? opacity : 1;
    const radiusCss = parseFloat(cs.borderTopLeftRadius) || rect.height / 2;
    // getBoundingClientRect includes CSS transform scale; border-radius does
    // not — scale the radius with the visual box so corners stay aligned.
    const sx = capsule.offsetWidth > 0 ? rect.width / capsule.offsetWidth : 1;
    const radius = radiusCss * Math.min(1, sx);

    const moved = Math.abs(rect.width - lastSprite.w) >= 0.35
      || Math.abs(rect.height - lastSprite.h) >= 0.35
      || Math.abs(rect.x - lastSprite.x) >= 0.35
      || Math.abs(rect.y - lastSprite.y) >= 0.35
      || Math.abs(elOpacity - lastSprite.opacity) >= 0.008;
    if (!moved && !forceRegion) return;

    let regionNow = !!forceRegion;
    const now = performance.now();
    if (!regionNow) {
      const dz = Math.max(
        Math.abs(rect.x - lastRegion.x),
        Math.abs(rect.y - lastRegion.y),
        Math.abs(rect.width - lastRegion.w),
        Math.abs(rect.height - lastRegion.h),
      );
      if (dz > 14 && now - lastRegionAt > 90) {
        regionNow = true;
      } else if (dz > 1.5) {
        // trailing edge update once the animation settles
        clearTimeout(regionTimer);
        regionTimer = setTimeout(() => {
          regionTimer = null;
          measureAndReport(true);
        }, 140);
      }
    }
    lastSprite = { w: rect.width, h: rect.height, x: rect.x, y: rect.y, opacity: elOpacity };
    if (regionNow) {
      lastRegion = { w: rect.width, h: rect.height, x: rect.x, y: rect.y };
      lastRegionAt = now;
    }
    core.invoke('cmd_overlay_resize', {
      width: 0, height: 0,
      x: rect.x, y: rect.y,
      capsuleWidth: rect.width, capsuleHeight: rect.height,
      radius, opacity: elOpacity,
      region: regionNow,
    }).catch(() => {});
  }

  // ResizeObserver misses nothing, but CSS transitions land between its
  // notifications — a light rAF pump while visible keeps tracking exact.
  (function pump() { measureAndReport(false); requestAnimationFrame(pump); })();

  if ('ResizeObserver' in window) {
    new ResizeObserver(() => measureAndReport(false)).observe(capsule);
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
      const spacing = 7;
      const n = m === 'mini' ? 10 : Math.max(18, Math.floor(w / spacing));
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
      // Fit all n bars inside w: shrink bar width first, then spread the
      // remaining space as gaps — a fixed bw overflows narrow capsules and
      // bars get clipped off the right edge.
      const gapMin = 2;
      let bw = m === 'mini' ? 3.5 : 3;
      if (n * bw + (n - 1) * gapMin > w) {
        bw = Math.max(1.6, (w - (n - 1) * gapMin) / n);
      }
      const gap = n > 1 ? Math.max(gapMin, (w - n * bw) / (n - 1)) : 0;
      const x0 = Math.max(0, (w - (n * bw + (n - 1) * gap)) / 2);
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
        const x = x0 + i * (bw + gap);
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
  // "tel" — a mirrored amplitude envelope, the classic "ses dalgası":
  // a(x) ≥ 0 drawn as a filled lens about the centerline. Ends stay pinned,
  // the middle blooms with the voice. The interior modulation mixes a few
  // incommensurate spatial sinusoids — organic wiggle, no traveling bounce.
  // A short phosphor-style trail keeps the motion readable.

  function createStringRenderer() {
    const TAU = Math.PI * 2;
    const MAXN = 192;                 // max horizontal samples
    const TRAIL_TAU = 0.075;          // afterimage decay, seconds
    const ERASE_BLACK = '#000';

    const xs = new Float32Array(MAXN);
    const ys = new Float32Array(MAXN);  // a(x) ≥ 0 — mirrored envelope half-height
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
      }
      maxAmp = Math.max(2, (h / 2 - 2) * 0.9);
      const dash = Math.max(14, w * 0.20);
      scanDash[0] = dash;
      scanDash[1] = Math.max(dash, w - dash);   // one bright pulse at a time
      grad = null;
    }

    // Mirrored-envelope path: walk the top edge forward, the bottom edge
    // back, close — the classic "ses dalgası" silhouette.
    function traceLens(cx) {
      cx.beginPath();
      cx.moveTo(xs[0], curMid - ys[0]);
      for (let i = 1; i < count; i++) {
        cx.lineTo(xs[i], curMid - ys[i]);
      }
      for (let i = count - 1; i >= 0; i--) {
        cx.lineTo(xs[i], curMid + ys[i]);
      }
      cx.closePath();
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

      // ---- drive shaping: gentle attack, low levels stay visible.
      const es = Math.pow(env, 0.75);
      const energy = env * 1.6 > 1 ? 1 : env * 1.6;

      // ---- "ses dalgası": symmetric amplitude envelope mirrored about the
      // centerline — a(x) ≥ 0, ends pinned, middle blooms. The interior
      // modulation is a mix of a few incommensurate spatial sinusoids whose
      // phases drift independently — organic wiggle, no traveling bounce.
      const amp = maxAmp * es;
      for (let i = 0; i < count; i++) {
        const u = i / (count - 1);
        const shape = Math.pow(Math.sin(Math.PI * u), 0.85);
        const wig = 0.55
          + 0.27 * Math.sin(TAU * (u * 2.0 - t * 1.7) + 1.3)
          + 0.13 * Math.sin(TAU * (u * 3.7 + t * 2.3) + 4.1)
          + 0.05 * Math.sin(TAU * (u * 6.3 - t * 3.1) + 2.2);
        ys[i] = amp * shape * Math.max(0, wig);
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
        traceLens(cx);
        cx.stroke();
        cx.globalAlpha = 0.26 * energy * gScale;
        cx.lineWidth = 2.6;
        traceLens(cx);
        cx.stroke();
      }

      // ---- the waveform body: filled mirrored lens + a hairline rim.
      if (gradAccent !== ac || gradW !== w || !grad) {
        grad = cx.createLinearGradient(0, 0, w, 0);
        grad.addColorStop(0, ac.c0);
        grad.addColorStop(1, ac.c1);
        gradW = w;
        gradAccent = ac;
      }
      cx.fillStyle = grad;
      cx.globalAlpha = ac.dim ? 0.35 + 0.55 * (env * 2.2 > 1 ? 1 : env * 2.2) : 0.9;
      traceLens(cx);
      cx.fill();
      cx.strokeStyle = grad;
      cx.globalAlpha = ac.dim ? 0.5 + 0.5 * (env * 2.2 > 1 ? 1 : env * 2.2) : 1;
      cx.lineWidth = 1.1;
      traceLens(cx);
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
        traceLens(cx);
        cx.stroke();
        cx.globalAlpha = 0.85;
        cx.lineWidth = 2.6;
        traceLens(cx);
        cx.stroke();
        cx.globalCompositeOperation = 'source-over';
        cx.setLineDash([]);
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
    measureAndReport(true);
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
    measureAndReport(true);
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

    if (p.capsule_bg != null) {
      document.body.classList.toggle('solid', p.capsule_bg === 'solid');
    }

    if (p.capsule_glow != null && !!p.capsule_glow !== glowOn) {
      glowOn = !!p.capsule_glow;
      applyAccent();
    }
  }

  async function boot() {
    try {
      const glassOk = await core.invoke('cmd_glass_available');
      if (glassOk === false) document.body.classList.add('no-glass');
    } catch (e) { /* assume glass */ }
    try {
      const cfg = await core.invoke('cmd_get_config');
      hue = cfg.accent_hue ?? 28;
      accentNeutral = cfg.accent_neutral || '';
      waveTheme = cfg.wave_theme === 'string' ? 'string' : 'bars';
      idleVisibility = cfg.overlay_idle_visibility || 'auto';
      document.body.classList.toggle('solid', cfg.capsule_bg === 'solid');
      glowOn = cfg.capsule_glow !== false;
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
    // The capsule's own CSS transitions resize the canvas element while its
    // backing buffer stays stale — stretched pixels read as blurry/clipped
    // bars. ResizeObserver refits the buffer at every step of the growth.
    new ResizeObserver(resizeCanvas).observe(canvas);

    // initial measurement once fonts/layout settle
    setTimeout(measureAndReport, 250);
    setTimeout(measureAndReport, 900);

    // The native window stays DWM-cloaked until the DOM has actually painted
    // its transparent capsule here — revealing it earlier flashes WebView2's
    // white pre-paint surface. Two rAFs guarantee at least one composited
    // frame, then a forced region report sizes the window before uncloaking.
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    measureAndReport(true);
    try { await core.invoke('cmd_overlay_ready'); } catch (e) { /* ignore */ }
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', boot);
  } else {
    boot();
  }
})();
