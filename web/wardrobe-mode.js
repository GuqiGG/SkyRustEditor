// Wardrobe mode: the Sky Kid drawn by the official renderer (Rust, avatar.rs), with frosted cards:
// actions (stances / emotes with original icons, tiers 1-4, long press), outfits, playback.
(() => {
  const $ = (s, r = document) => r.querySelector(s);
  const el = (tag, cls, text) => { const e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; };
  const SLOTS = [
    ['body', '身体'], ['hair', '发型'], ['mask', '面具'], ['wing', '斗篷'], ['hat', '帽子'],
    ['horn', '头饰'], ['face', '脸饰'], ['neck', '颈饰'], ['feet', '鞋'], ['prop', '道具'],
  ];
  const ICON = {
    play: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><path d="M8 5.5v13l10-6.5Z"/></svg>',
    pause: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M9 6v12M15 6v12"/></svg>',
    loop: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M17 3l3 3-3 3"/><path d="M4 11V9a3 3 0 0 1 3-3h13"/><path d="M7 21l-3-3 3-3"/><path d="M20 13v2a3 3 0 0 1-3 3H4"/></svg>',
    focus: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"><circle cx="12" cy="12" r="7"/><circle cx="12" cy="12" r="2"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3"/></svg>',
  };
  let active = false, ui = null, outfits = null, bar = null;
  let worn = {}, slot = 'body', actionTab = 'stance', playing = false, looping = false, current = '';

  // ---------- assets via /__assets ----------
  let assetPrefix = null;
  async function assetUrl(rel) {
    if (assetPrefix === null) {
      const dir = window.skyAvatar.dataDir();
      for (const prefix of ['', 'data/assets/']) {
        const r = await fetch('/__assets/' + prefix + dir + 'Resources/AnimDefs.lua').catch(() => null);
        if (r && r.ok) { assetPrefix = prefix; break; }
      }
      if (assetPrefix === null) assetPrefix = '';
    }
    return '/__assets/' + assetPrefix + rel;
  }

  // Original action icons live in BC7/BC3 UI atlases: decode on the GPU once per atlas.
  const atlasCache = new Map();
  function atlasCanvas(name) {
    if (atlasCache.has(name)) return atlasCache.get(name);
    const p = (async () => {
      const raw = new Uint8Array(await (await fetch(await assetUrl(window.skyAvatar.dataDir() + 'Images/Bin/BC/' + name + '.ktx'))).arrayBuffer());
      const dv = new DataView(raw.buffer);
      const fmt = dv.getUint32(28, true), w = dv.getUint32(36, true), h = dv.getUint32(40, true);
      let off = 64 + dv.getUint32(60, true);
      const size = dv.getUint32(off, true); off += 4;
      const canvas = el('canvas'); canvas.width = w; canvas.height = h;
      const gl = canvas.getContext('webgl2', { premultipliedAlpha: false, preserveDrawingBuffer: true });
      gl.getExtension('EXT_texture_compression_bptc'); gl.getExtension('WEBGL_compressed_texture_s3tc'); gl.getExtension('EXT_texture_compression_rgtc');
      const tex = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, tex);
      gl.compressedTexImage2D(gl.TEXTURE_2D, 0, fmt, w, h, 0, raw.subarray(off, off + size));
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      const prog = gl.createProgram();
      const sh = (t, src) => { const s = gl.createShader(t); gl.shaderSource(s, src); gl.compileShader(s); gl.attachShader(prog, s); };
      sh(gl.VERTEX_SHADER, '#version 300 es\nout vec2 uv; void main(){ vec2 p = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2); uv = vec2(p.x, 1.0 - p.y); gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0); }');
      sh(gl.FRAGMENT_SHADER, '#version 300 es\nprecision highp float; in vec2 uv; uniform sampler2D t; out vec4 c; uniform bool mask; void main(){ vec4 v = texture(t, uv); c = mask ? vec4(1.0, 1.0, 1.0, v.r) : v; }');
      gl.linkProgram(prog); gl.useProgram(prog);
      // UI atlases are single-channel BC4 (RGTC1) masks the game tints white.
      gl.uniform1i(gl.getUniformLocation(prog, 'mask'), fmt === 0x8DBB || fmt === 0x8DBC ? 1 : 0);
      gl.viewport(0, 0, w, h); gl.drawArrays(gl.TRIANGLES, 0, 3);
      return canvas;
    })();
    atlasCache.set(name, p);
    return p;
  }
  async function iconImage(icon, size = 64) {
    const atlas = await atlasCanvas(icon.image);
    const [u0, v0, u1, v1] = icon.uv;
    const c = el('canvas'); c.width = c.height = size;
    c.getContext('2d').drawImage(atlas, u0 * atlas.width, v0 * atlas.height, (u1 - u0) * atlas.width, (v1 - v0) * atlas.height, 0, 0, size, size);
    return c.toDataURL();
  }

  // ---------- UI ----------
  function build() {
    ui = el('div', 'wardrobe-ui');
    ui.innerHTML = `
      <aside class="wd-card wd-actions" aria-label="动作">
        <div class="wd-tabs" role="tablist">
          <button class="wd-tab is-active" data-tab="stance">站姿</button>
          <button class="wd-tab" data-tab="emote">动作</button>
        </div>
        <div class="wd-grid wd-action-grid" id="wdActionGrid"><p class="wd-empty">正在读取动作栏…</p></div>
        <p class="wd-hint">动作：单击播放最低等级，长按逐级升级，松开播放</p>
      </aside>
      <aside class="wd-card wd-outfits" aria-label="服装">
        <div class="wd-slots" id="wdSlots"></div>
        <div class="wd-grid wd-outfit-grid" id="wdOutfitGrid"><p class="wd-empty">正在读取服装…</p></div>
      </aside>
      <div class="wd-card wd-transport">
        <button class="wd-btn" id="wdPlay" title="播放 / 暂停"></button>
        <button class="wd-btn" id="wdLoop" title="循环播放"></button>
        <button class="wd-btn" id="wdFocus" title="对准光崽">${ICON.focus}</button>
        <span class="wd-now" id="wdNow">站姿</span>
      </div>`;
    document.getElementById('screen-editor').appendChild(ui);
    ui.querySelectorAll('.wd-tab').forEach((t) => t.addEventListener('click', () => {
      actionTab = t.dataset.tab;
      ui.querySelectorAll('.wd-tab').forEach((x) => x.classList.toggle('is-active', x === t));
      renderActions();
    }));
    const slots = $('#wdSlots', ui);
    for (const [key, label] of SLOTS) {
      const b = el('button', 'wd-slot', label); b.dataset.slot = key;
      b.addEventListener('click', () => { slot = key; renderOutfits(); });
      slots.appendChild(b);
    }
    $('#wdPlay', ui).addEventListener('click', () => { playing = !playing; window.skyAvatar.setPlaying(playing); renderTransport(); });
    $('#wdLoop', ui).addEventListener('click', () => { looping = !looping; window.skyAvatar.setLooping(looping); renderTransport(); });
    $('#wdFocus', ui).addEventListener('click', () => window.skyAvatar.focus());
    renderTransport();
  }
  function renderTransport() {
    $('#wdPlay', ui).innerHTML = playing ? ICON.pause : ICON.play;
    $('#wdPlay', ui).classList.toggle('is-active', playing);
    $('#wdLoop', ui).innerHTML = ICON.loop;
    $('#wdLoop', ui).classList.toggle('is-active', looping);
    $('#wdNow', ui).textContent = current || '站姿';
  }

  async function play(pack, seq, label) {
    current = label; playing = true; renderTransport();
    try { await window.skyAvatar.play(pack, seq.map((c) => ({ f1: c.f1, f2: c.f2, hold: !!c.hold }))); }
    catch (e) { current = '播放失败：' + e; playing = false; renderTransport(); }
  }

  function tile(name, imgPromise) {
    const b = el('button', 'wd-tile'); b.title = name;
    const img = el('img'); img.alt = ''; b.appendChild(img);
    Promise.resolve(imgPromise).then((src) => { if (src) img.src = src; }).catch(() => {});
    return b;
  }
  const pretty = (s) => s.replace(/^UiEmote(Stance)?(AP\d+)?/, '').replace(/\d+$/, '').replace(/([a-z])([A-Z])/g, '$1 $2');

  function renderActions() {
    const grid = $('#wdActionGrid', ui);
    grid.innerHTML = '';
    if (!bar) { grid.appendChild(el('p', 'wd-empty', '正在读取动作栏…')); return; }
    if (actionTab === 'stance') {
      for (const s of bar.stances) {
        const b = tile(pretty(s.icon.name), iconImage(s.icon));
        b.addEventListener('click', () => play(s.clip.pack, [s.clip], '站姿 · ' + pretty(s.icon.name)));
        grid.appendChild(b);
      }
      return;
    }
    for (const e of bar.emotes) {
      const have = [0, 1, 2, 3].filter((i) => e.tiers[i] && e.tiers[i].length);
      if (!have.length) continue;
      const label = pretty(e.icon.name);
      const b = tile(label, iconImage(e.icon));
      const pips = el('span', 'wd-pips');
      for (let i = 0; i < 4; i++) { const p = el('i'); if (!have.includes(i)) p.className = 'is-off'; pips.appendChild(p); }
      b.appendChild(pips);
      // Long press like the game: hold to climb tiers, release to play the reached tier.
      let timer = null, level = 0;
      const mark = () => pips.querySelectorAll('i').forEach((p, i) => p.classList.toggle('is-on', i <= have[level]));
      b.addEventListener('pointerdown', (ev) => {
        ev.preventDefault(); level = 0; mark(); b.classList.add('is-holding');
        timer = setInterval(() => { if (level < have.length - 1) { level++; mark(); } }, 600);
      });
      const end = (fire) => {
        if (!timer) return;
        clearInterval(timer); timer = null; b.classList.remove('is-holding');
        pips.querySelectorAll('i').forEach((p) => p.classList.remove('is-on'));
        const tier = have[level];
        if (fire) { const seq = e.tiers[tier]; play(seq[0].pack, seq, label + ' · ' + (tier + 1) + '级'); }
      };
      b.addEventListener('pointerup', () => end(true));
      b.addEventListener('pointerleave', () => end(false));
      b.addEventListener('pointercancel', () => end(false));
      grid.appendChild(b);
    }
  }

  function renderOutfits() {
    ui.querySelectorAll('.wd-slot').forEach((b) => b.classList.toggle('is-active', b.dataset.slot === slot));
    const grid = $('#wdOutfitGrid', ui);
    grid.innerHTML = '';
    if (!outfits) { grid.appendChild(el('p', 'wd-empty', '正在读取服装…')); return; }
    const items = (outfits.slots.find((s) => s.key === slot) || { items: [] }).items.filter((it) => !/^(NPC_|CharSkyNPC_)/.test(it.name));
    for (const it of items) {
      const b = tile(it.label || it.name, it.iconFile ? 'wardrobe/icons/' + it.iconFile : null);
      b.classList.toggle('is-active', worn[slot] === it.name);
      b.addEventListener('click', async () => {
        worn[slot] = worn[slot] === it.name && slot !== 'body' ? null : it.name;
        renderOutfits();
        try { await window.skyAvatar.outfit(Object.values(worn).filter(Boolean)); } catch (e) { console.warn('换装失败', e); }
      });
      grid.appendChild(b);
    }
  }

  async function loadData() {
    if (!outfits) {
      outfits = await (await fetch('wardrobe/data/outfitdefs.min.json')).json();
      // Default look, matching avatar.rs: classic shorts + each slot's default part.
      worn.body = 'CharSkyKid_Body_ClassicShortPants';
      for (const s of outfits.slots) {
        if (['hair', 'mask', 'wing'].includes(s.key)) { const d = s.items.find((it) => it.isDefault && !it.none); if (d) worn[s.key] = d.name; }
      }
      renderOutfits();
    }
    if (!bar) {
      try { bar = await window.skyAvatar.actionBar(); } catch (e) { $('#wdActionGrid', ui).textContent = '动作栏读取失败：' + e; return; }
      renderActions();
    }
  }

  async function setActive(on) {
    if (!window.skyAvatar) return;
    active = on;
    document.body.classList.toggle('wardrobe-mode', on);
    const toggle = document.getElementById('wardrobe-toggle');
    if (toggle) toggle.setAttribute('aria-pressed', String(on));
    window.skyAvatar.setBackdrop(on);
    if (!on) { teardownLight(); return; }
    if (!ui) build();
    renderOutfits(); renderActions();
    const state = window.skyAvatar.state();
    if (!state.active) {
      try { await window.skyAvatar.outfit(state.items && state.items.length ? state.items : []); }
      catch (e) { $('#wdNow', ui).textContent = String(e); }
    }
    window.skyAvatar.focus();
    setupLight();
    loadData();
  }

  // ---------- key light on a sphere around the kid ----------
  const LIGHT = { radius: 1.4, rgb: [1.0, 0.92, 0.8], intensity: 2.5, reach: 4.5 };
  let lightDir = [0.45, 0.55, 0.7], handle = null, ring = null, dragging = false, lightLoop = 0;
  const norm = (v) => { const l = Math.hypot(v[0], v[1], v[2]) || 1; return [v[0] / l, v[1] / l, v[2] / l]; };
  function lightPos() { const c = window.skyAvatar.center(); return [c[0] + lightDir[0] * LIGHT.radius, c[1] + lightDir[1] * LIGHT.radius, c[2] + lightDir[2] * LIGHT.radius]; }
  function pushLight() { window.skyAvatar.setLight(lightPos(), LIGHT.rgb, LIGHT.intensity, LIGHT.reach); }
  function canvasRect() { return document.getElementById('canvas').getBoundingClientRect(); }
  // Mouse ray against the light sphere; a miss takes the sphere point closest to the ray.
  function dragTo(ev) {
    const r = canvasRect();
    const [ox, oy, oz, dx, dy, dz] = window.skyAvatar.ray(ev.clientX - r.left, ev.clientY - r.top);
    const c = window.skyAvatar.center();
    const L = [ox - c[0], oy - c[1], oz - c[2]];
    const b = L[0] * dx + L[1] * dy + L[2] * dz, cc = L[0] * L[0] + L[1] * L[1] + L[2] * L[2] - LIGHT.radius * LIGHT.radius;
    const disc = b * b - cc;
    const t = disc >= 0 ? -b - Math.sqrt(disc) : Math.max(0, -b);
    let p = [L[0] + dx * t, L[1] + dy * t, L[2] + dz * t];
    p = norm(p);
    p[1] = Math.max(p[1], -0.15);                       // stay above the ground
    lightDir = norm(p);
    pushLight();
  }
  function placeHandle() {
    if (!active || !handle) return;
    const r = canvasRect();
    const s = window.skyAvatar.project(...lightPos());
    handle.hidden = s.length < 2;
    if (s.length >= 2) handle.style.transform = `translate(${r.left + s[0]}px, ${r.top + s[1]}px) translate(-50%, -50%)`;
    if (dragging) {
      const c = window.skyAvatar.center();
      const sc = window.skyAvatar.project(...c);
      const cam = window.skyCam ? window.skyCam.get() : null;
      if (sc.length >= 2 && cam) {
        // Screen radius of the sphere: project a point offset along the camera's right axis.
        const yaw = cam[3], right = [Math.cos(yaw), 0, -Math.sin(yaw)];
        const se = window.skyAvatar.project(c[0] + right[0] * LIGHT.radius, c[1], c[2] + right[2] * LIGHT.radius);
        const rad = se.length >= 2 ? Math.hypot(se[0] - sc[0], se[1] - sc[1]) : 120;
        ring.style.width = ring.style.height = 2 * rad + 'px';
        ring.style.transform = `translate(${r.left + sc[0]}px, ${r.top + sc[1]}px) translate(-50%, -50%)`;
      }
    }
    lightLoop = requestAnimationFrame(placeHandle);
  }
  function setupLight() {
    if (!handle) {
      ring = el('div', 'wd-light-ring'); ring.hidden = true;
      handle = el('div', 'wd-light'); handle.title = '拖动灯光（沿光崽周围的球面移动）';
      document.body.append(ring, handle);
      handle.addEventListener('pointerdown', (ev) => {
        ev.preventDefault(); ev.stopPropagation();
        dragging = true; ring.hidden = false; handle.classList.add('is-dragging');
        handle.setPointerCapture(ev.pointerId);
      });
      handle.addEventListener('pointermove', (ev) => { if (dragging) dragTo(ev); });
      const end = () => { dragging = false; ring.hidden = true; handle.classList.remove('is-dragging'); };
      handle.addEventListener('pointerup', end);
      handle.addEventListener('pointercancel', end);
    }
    handle.hidden = false;
    pushLight();
    cancelAnimationFrame(lightLoop);
    lightLoop = requestAnimationFrame(placeHandle);
  }
  function teardownLight() {
    cancelAnimationFrame(lightLoop);
    if (handle) { handle.hidden = true; ring.hidden = true; }
    window.skyAvatar.setLight([0, 0, 0], [0, 0, 0], 0, 1);
  }

  const toggle = document.getElementById('wardrobe-toggle');
  if (toggle) toggle.addEventListener('click', () => setActive(!active));
  document.addEventListener('keydown', (e) => { if (e.key === 'Escape' && active && !e.target.closest('input')) setActive(false); });
})();
