// Camera keyframe timeline (运镜): add keyframes (I / ＋), smooth playback,
// scrubbing, and video export. The camera itself lives in Rust; this module
// only reads / places it through window.skyCam (see boot.js).
//
// Smoothness: every channel (x, y, z, yaw, pitch) is a cubic Hermite spline
// in time. Tangents are time-scaled central differences, so velocity is
// continuous across keyframes (no jerk at a key); the first and last keys
// have zero tangent (ease in / out). Angles are unwrapped before fitting so
// the camera always turns the short way.
(() => {
  "use strict";
  const $ = (s, r = document) => r.querySelector(s);
  const h = (tag, cls, html) => { const e = document.createElement(tag); if (cls) e.className = cls; if (html != null) e.innerHTML = html; return e; };
  const en = () => window.skyLang === "en";
  const T = (zh, e) => (en() ? e : zh);
  const fmt = (t) => { const m = Math.floor(t / 60), s = t - m * 60; return `${String(m).padStart(2, "0")}:${s.toFixed(1).padStart(4, "0")}`; };

  const ICON_CAM = `<svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2.5" y="6.5" width="13" height="11" rx="2.5"/><path d="M15.5 10.2l4.6-2.6a.8.8 0 0 1 1.2.7v7.4a.8.8 0 0 1-1.2.7l-4.6-2.6z"/><circle cx="9" cy="12" r="2.4"/></svg>`;
  const ICON_PLAY = `<svg viewBox="0 0 24 24" width="16" height="16" fill="currentColor"><path d="M8 5.5v13a1 1 0 0 0 1.5.86l10.4-6.5a1 1 0 0 0 0-1.72L9.5 4.64A1 1 0 0 0 8 5.5z"/></svg>`;
  const ICON_PAUSE = `<svg viewBox="0 0 24 24" width="16" height="16" fill="currentColor"><rect x="6.5" y="5" width="4" height="14" rx="1.2"/><rect x="13.5" y="5" width="4" height="14" rx="1.2"/></svg>`;
  const ICON_KEY = `<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"><path d="M12 3.5l8.5 8.5-8.5 8.5L3.5 12z"/><path d="M12 8.5v7M8.5 12h7" stroke-linecap="round"/></svg>`;
  const ICON_DEL = `<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M5 7h14M10 7V5h4v2M7 7l1 12h8l1-12"/></svg>`;
  const ICON_EXPORT = `<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 4v11M7.5 8.5L12 4l4.5 4.5M5 15v3.5A1.5 1.5 0 0 0 6.5 20h11a1.5 1.5 0 0 0 1.5-1.5V15"/></svg>`;
  const ICON_LOOP = `<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M17 3l3 3-3 3"/><path d="M4 12V9a3 3 0 0 1 3-3h13M7 21l-3-3 3-3"/><path d="M20 12v3a3 3 0 0 1-3 3H4"/></svg>`;

  // ---------------------------------------------------------------- state
  const st = { keys: [], dur: 10, t: 0, playing: false, loop: false, sel: -1, open: false, exporting: null, last: 0 };
  const storeKey = () => `sky.camtrack.${window.skyCam ? window.skyCam.level() : ""}`;
  const save = () => { try { localStorage.setItem(storeKey(), JSON.stringify({ keys: st.keys, dur: st.dur })); } catch (_) {} };
  const load = () => {
    try {
      const v = JSON.parse(localStorage.getItem(storeKey()) || "null");
      st.keys = v && Array.isArray(v.keys) ? v.keys : [];
      st.dur = v && v.dur > 0 ? v.dur : 10;
    } catch (_) { st.keys = []; st.dur = 10; }
    st.t = 0; st.sel = -1;
  };

  // ---------------------------------------------------------------- spline
  const wrap = (a) => { const P = Math.PI * 2; return a - P * Math.round(a / P); };
  function channels() {
    // Unwrapped copies of the keys, sorted by time.
    const ks = st.keys.slice().sort((a, b) => a.t - b.t).map((k) => ({ t: k.t, v: [0, 1, 2, 3, 4, 5, 6].map((c) => (c < k.v.length ? k.v[c] : c === 6 ? 60 : 0)) })); // old keys: no roll / fov
    for (let i = 1; i < ks.length; i++) {
      for (const c of [3, 4, 5]) ks[i].v[c] = ks[i - 1].v[c] + wrap(ks[i].v[c] - ks[i - 1].v[c]);
    }
    return ks;
  }
  function sample(t) {
    const ks = channels();
    if (!ks.length) return null;
    if (ks.length === 1 || t <= ks[0].t) return ks[0].v;
    if (t >= ks[ks.length - 1].t) return ks[ks.length - 1].v;
    let i = 0;
    while (i < ks.length - 2 && t > ks[i + 1].t) i++;
    const a = ks[i], b = ks[i + 1];
    const tan = (j) => {
      if (j <= 0 || j >= ks.length - 1) return null; // ends: zero tangent (ease)
      const p = ks[j - 1], n = ks[j + 1];
      return ks[j].v.map((_, c) => (n.v[c] - p.v[c]) / Math.max(1e-4, n.t - p.t));
    };
    const ta = tan(i), tb = tan(i + 1);
    const dt = Math.max(1e-4, b.t - a.t);
    const u = (t - a.t) / dt, u2 = u * u, u3 = u2 * u;
    const h00 = 2 * u3 - 3 * u2 + 1, h10 = u3 - 2 * u2 + u, h01 = -2 * u3 + 3 * u2, h11 = u3 - u2;
    return a.v.map((_, c) => h00 * a.v[c] + h10 * dt * (ta ? ta[c] : 0) + h01 * b.v[c] + h11 * dt * (tb ? tb[c] : 0));
  }
  const apply = (t) => { const v = sample(t); if (v && window.skyCam) { window.skyCam.set(v[0], v[1], v[2], v[3], v[4], v[5]); if (window.skyCam.setFov && v[6]) { window.skyCam.setFov(v[6]); window.dispatchEvent(new Event("skyfov")); } } };

  // ---------------------------------------------------------------- UI
  const root = h("div", "ct");
  root.id = "camtrack";
  const toggle = h("button", "ct-toggle", ICON_CAM);
  toggle.setAttribute("aria-label", "运镜");
  toggle.title = "运镜 / 关键帧（I 添加关键帧）";
  const panel = h("div", "ct-panel");
  const bar = h("div", "ct-bar");
  const bPlay = h("button", "ct-btn", ICON_PLAY);
  const bKey = h("button", "ct-btn ct-accent", ICON_KEY);
  const bDel = h("button", "ct-btn", ICON_DEL);
  const bLoop = h("button", "ct-btn", ICON_LOOP);
  const time = h("span", "ct-time", "00:00.0");
  const durWrap = h("label", "ct-dur");
  const durIn = h("input");
  durIn.type = "number"; durIn.min = "1"; durIn.max = "600"; durIn.step = "1";
  durWrap.append(h("span", "", "时长"), durIn, h("span", "", "s"));
  const bExport = h("button", "ct-export", `${ICON_EXPORT}<span>导出</span>`);
  bar.append(bPlay, bKey, bDel, bLoop, time, h("span", "ct-sp"), durWrap, bExport);
  const track = h("div", "ct-track");
  const ruler = h("div", "ct-ruler");
  const lane = h("div", "ct-lane");
  const curve = h("div", "ct-fill");
  const head = h("div", "ct-head");
  lane.append(curve);
  track.append(ruler, lane, head);
  panel.append(bar, track);
  root.append(panel, toggle);

  const titles = () => {
    bPlay.title = T("播放 / 暂停（空格以外：P）", "Play / pause (P)");
    bKey.title = T("在播放头处添加关键帧（I）", "Add keyframe at playhead (I)");
    bDel.title = T("删除选中的关键帧（Delete）", "Delete selected keyframe (Delete)");
    bLoop.title = T("循环播放", "Loop");
    durWrap.firstChild.textContent = T("时长", "Length");
    bExport.lastChild.textContent = T("导出", "Export");
    toggle.title = T("运镜 / 关键帧（I 添加关键帧）", "Camera keyframes (I to add)");
  };

  function layoutRuler() {
    ruler.innerHTML = "";
    const step = st.dur <= 12 ? 1 : st.dur <= 30 ? 2 : st.dur <= 90 ? 5 : 10;
    for (let s = 0; s <= st.dur + 1e-6; s += step) {
      const tick = h("span", "ct-tick", `<i></i><b>${s}s</b>`);
      tick.style.left = `${(s / st.dur) * 100}%`;
      ruler.append(tick);
    }
  }
  function render() {
    lane.querySelectorAll(".ct-key").forEach((e) => e.remove());
    st.keys.forEach((k, i) => {
      const d = h("button", "ct-key" + (i === st.sel ? " sel" : ""));
      d.style.left = `${(k.t / st.dur) * 100}%`;
      d.title = `${fmt(k.t)}`;
      d.addEventListener("pointerdown", (e) => startKeyDrag(e, i));
      lane.append(d);
    });
    const ts = st.keys.map((k) => k.t);
    if (ts.length > 1) {
      const lo = Math.min(...ts), hi = Math.max(...ts);
      curve.style.left = `${(lo / st.dur) * 100}%`;
      curve.style.width = `${((hi - lo) / st.dur) * 100}%`;
      curve.style.opacity = "1";
    } else curve.style.opacity = "0";
    head.style.left = `${(st.t / st.dur) * 100}%`;
    time.textContent = `${fmt(st.t)} / ${fmt(st.dur)}`;
    bPlay.innerHTML = st.playing ? ICON_PAUSE : ICON_PLAY;
    bLoop.classList.toggle("on", st.loop);
    bDel.disabled = st.sel < 0;
    bExport.disabled = st.keys.length < 2;
    durIn.value = String(st.dur);
  }

  // ---------------------------------------------------------------- actions
  function addKey() {
    if (!window.skyCam) return;
    const v = window.skyCam.get().slice(0, 6);
    while (v.length < 6) v.push(0);
    v.push(window.skyCam.fov ? window.skyCam.fov() : 60);
    const near = st.keys.findIndex((k) => Math.abs(k.t - st.t) < 0.05);
    if (near >= 0) { st.keys[near].v = v; st.sel = near; }
    else { st.keys.push({ t: st.t, v }); st.sel = st.keys.length - 1; }
    // Next key one second later by default (or after the last key).
    st.t = Math.min(st.dur, st.t + 1);
    save(); render();
    pulse(bKey);
  }
  function delKey() {
    if (st.sel < 0) return;
    st.keys.splice(st.sel, 1);
    st.sel = -1; save(); render();
  }
  function pulse(el) { el.classList.remove("pulse"); void el.offsetWidth; el.classList.add("pulse"); }
  function play(on) {
    if (on && st.keys.length < 1) return;
    st.playing = on;
    // Past the last keyframe (or at the end): start the shot from the top.
    const lastKey = st.keys.reduce((m, k) => Math.max(m, k.t), 0);
    if (on && (st.t >= st.dur - 1e-3 || st.t >= lastKey - 1e-3)) st.t = 0;
    st.last = performance.now();
    render();
  }
  function seek(t) { st.t = Math.max(0, Math.min(st.dur, t)); apply(st.t); render(); }

  function laneTime(e) { const r = lane.getBoundingClientRect(); return ((e.clientX - r.left) / r.width) * st.dur; }
  function startKeyDrag(e, i) {
    e.stopPropagation(); e.preventDefault();
    st.sel = i; play(false);
    const move = (ev) => { st.keys[i].t = Math.max(0, Math.min(st.dur, laneTime(ev))); st.t = st.keys[i].t; render(); };
    const up = () => { window.removeEventListener("pointermove", move); window.removeEventListener("pointerup", up); save(); apply(st.t); };
    window.addEventListener("pointermove", move); window.addEventListener("pointerup", up);
    render();
  }
  track.addEventListener("pointerdown", (e) => {
    if (e.target.closest(".ct-key")) return;
    play(false); st.sel = -1; seek(laneTime(e));
    const move = (ev) => seek(laneTime(ev));
    const up = () => { window.removeEventListener("pointermove", move); window.removeEventListener("pointerup", up); };
    window.addEventListener("pointermove", move); window.addEventListener("pointerup", up);
  });

  toggle.addEventListener("click", () => {
    st.open = !st.open;
    root.classList.toggle("open", st.open);
    const ed = document.querySelector(".editor");
    if (ed) ed.classList.toggle("ct-open", st.open);
    toggle.setAttribute("aria-pressed", st.open ? "true" : "false");
    if (st.open) { load(); layoutRuler(); render(); }
    else play(false);
  });
  bPlay.addEventListener("click", () => play(!st.playing));
  bKey.addEventListener("click", addKey);
  bDel.addEventListener("click", delKey);
  bLoop.addEventListener("click", () => { st.loop = !st.loop; render(); });
  durIn.addEventListener("change", () => {
    const d = Math.max(1, Math.min(600, parseFloat(durIn.value) || st.dur));
    const k = d / st.dur;
    st.keys.forEach((key) => (key.t *= k)); // keep the shot, stretch timing
    st.t *= k; st.dur = d; save(); layoutRuler(); render();
  });
  bExport.addEventListener("click", openExport);

  window.addEventListener("keydown", (e) => {
    if (!st.open || st.exporting) return;
    const tag = (e.target && e.target.tagName) || "";
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.code === "KeyI") { e.preventDefault(); addKey(); }
    else if (e.code === "KeyP") { e.preventDefault(); play(!st.playing); }
    else if ((e.code === "Delete" || e.code === "Backspace") && st.sel >= 0) { e.preventDefault(); delKey(); }
  });

  function tick(now) {
    const dt = Math.min(0.1, (now - st.last) / 1000);
    st.last = now;
    if (st.playing && !st.exporting) {
      st.t += dt;
      if (st.t >= st.dur) { if (st.loop) st.t %= st.dur; else { st.t = st.dur; st.playing = false; } }
      apply(st.t);
      head.style.left = `${(st.t / st.dur) * 100}%`;
      time.textContent = `${fmt(st.t)} / ${fmt(st.dur)}`;
      if (!st.playing) render();
    }
    requestAnimationFrame(tick);
  }

  // ---------------------------------------------------------------- export
  // Frame-exact export: the timeline and the scene clock (water, clouds,
  // animations) are stepped by exactly 1/fps per frame, each frame is
  // rendered, grabbed and handed to a WebCodecs H.264 encoder with an exact
  // timestamp, then muxed into MP4 here (mp4Mux). Rendering speed no longer
  // matters: a slow 4K frame just takes longer, it is never dropped.
  // Without WebCodecs it falls back to real-time MediaRecorder capture.
  const AVC = ["avc1.640034", "avc1.640033", "avc1.640032", "avc1.64002A", "avc1.4D0034", "avc1.4D0033", "avc1.42E034", "avc1.42E033"];
  async function pickCodec(w, hgt, fps, bitrate) {
    if (!window.VideoEncoder) return null;
    for (const codec of AVC) {
      const cfg = { codec, width: w, height: hgt, bitrate, framerate: fps, avc: { format: "avc" }, latencyMode: "quality" };
      try { if ((await VideoEncoder.isConfigSupported(cfg)).supported) return cfg; } catch (_) {}
    }
    return null;
  }
  const pickMime = () => {
    const c = ["video/mp4;codecs=avc1.640033", "video/mp4", "video/webm;codecs=vp9", "video/webm;codecs=vp8", "video/webm"];
    return c.find((m) => window.MediaRecorder && MediaRecorder.isTypeSupported(m)) || "";
  };
  function openExport() {
    if (st.keys.length < 2) return;
    play(false);
    const exact = !!(window.VideoEncoder && window.VideoFrame);
    const mime = exact ? "video/mp4" : pickMime();
    const ext = mime.startsWith("video/mp4") ? "MP4" : "WebM";
    const ov = h("div", "ct-modal-bg");
    const m = h("div", "ct-modal");
    const seg = (name, opts, cur) => {
      const g = h("div", "ct-seg"); g.dataset.name = name;
      opts.forEach(([v, label]) => {
        const b = h("button", v === cur ? "on" : "", label); b.dataset.v = v;
        b.addEventListener("click", () => { g.querySelectorAll("button").forEach((x) => x.classList.remove("on")); b.classList.add("on"); });
        g.append(b);
      });
      return g;
    };
    const canvas = $("#canvas");
    const w = canvas ? canvas.clientWidth : 1920, hgt = canvas ? canvas.clientHeight : 1080;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const res = (s) => `${Math.round(w * dpr * s)}×${Math.round(hgt * dpr * s)}`;
    const mode = exact ? T("逐帧渲染 · 不掉帧", "frame-exact") : T("实时录制", "real-time");
    m.innerHTML = `
      <div class="ct-m-head">${ICON_CAM}<div><div class="ct-m-title">${T("导出运镜视频", "Export camera move")}</div>
      <div class="ct-m-sub">${(window.skyCam && window.skyCam.level()) || ""} · ${fmt(st.dur)} · ${st.keys.length} ${T("个关键帧", "keyframes")} · ${ext} · ${mode}</div></div></div>`;
    const rows = h("div", "ct-m-rows");
    const row = (label, ctl) => { const r = h("div", "ct-m-row"); r.append(h("span", "ct-m-label", label), ctl); rows.append(r); };
    const sScale = seg("scale", [["1", `1× · ${res(1)}`], ["1.5", `1.5× · ${res(1.5)}`], ["2", `2× · ${res(2)}`]], "1.5");
    const sFps = seg("fps", [["30", "30 fps"], ["60", "60 fps"]], "60");
    const sQ = seg("q", [["16", T("标准", "Standard")], ["40", T("高", "High")], ["80", T("极高", "Ultra")]], "40");
    row(T("分辨率", "Resolution"), sScale);
    row(T("帧率", "Frame rate"), sFps);
    row(T("画质", "Quality"), sQ);
    const prog = h("div", "ct-m-prog", `<div class="ct-m-bar"><i></i></div><span>0%</span>`);
    const foot = h("div", "ct-m-foot");
    const bCancel = h("button", "ct-m-btn", T("取消", "Cancel"));
    const bGo = h("button", "ct-m-btn primary", `${ICON_EXPORT}<span>${T("开始导出", "Export")}</span>`);
    if (!mime) { bGo.disabled = true; bGo.lastChild.textContent = T("此浏览器不支持录制", "Recording unsupported"); }
    foot.append(bCancel, bGo);
    m.append(rows, prog, foot);
    ov.append(m);
    document.body.append(ov);
    requestAnimationFrame(() => ov.classList.add("in"));
    const close = () => { ov.classList.remove("in"); setTimeout(() => ov.remove(), 220); };
    bCancel.addEventListener("click", () => { if (st.exporting) st.exporting.cancel = true; else close(); });
    ov.addEventListener("pointerdown", (e) => { if (e.target === ov && !st.exporting) close(); });
    bGo.addEventListener("click", async () => {
      if (st.exporting) return;
      const val = (g) => g.querySelector(".on").dataset.v;
      const o = { scale: parseFloat(val(sScale)), fps: parseInt(val(sFps), 10), mbps: parseInt(val(sQ), 10), mime, ext };
      const stamp = new Date().toISOString().replace(/[:T]/g, "-").slice(0, 19);
      o.name = `Sky_${(window.skyCam && window.skyCam.level()) || "camera"}_${stamp}.${ext.toLowerCase()}`;
      // Ask where to save first (needs the click's user activation).
      o.handle = null;
      if (window.showSaveFilePicker) {
        try {
          o.handle = await window.showSaveFilePicker({ suggestedName: o.name, types: [{ description: ext, accept: { [mime.split(";")[0]]: ["." + ext.toLowerCase()] } }] });
          o.name = o.handle.name || o.name;
        } catch (e) { if (e && e.name === "AbortError") return; o.handle = null; }
      }
      (exact ? recordExact : record)(o, m, prog, bGo, bCancel, close);
    });
  }

  function setRenderScale(s) {
    const sel = $("#render-scale");
    if (!sel) return null;
    const prev = sel.value;
    sel.value = String(Math.round(s * 100));
    sel.dispatchEvent(new Event("change"));
    return prev;
  }

  async function saveBlob(o, blob) {
    if (o.handle) {
      try { const wtr = await o.handle.createWritable(); await wtr.write(blob); await wtr.close(); return; } catch (e) { console.warn("save picker failed, downloading", e); o.handle = null; }
    }
    const url = URL.createObjectURL(blob);
    const a = h("a"); a.href = url; a.download = o.name; document.body.append(a); a.click(); a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 60000);
  }
  function finish(o, blob, prog, bCancel, close, modal) {
    prog.querySelector("i").style.transform = "scaleX(1)";
    prog.querySelector("span").textContent = `${T("已保存", "Saved")} · ${o.name} · ${(blob.size / 1048576).toFixed(1)} MB${o.handle ? "" : " · " + T("在「下载」文件夹", "in Downloads")}`;
    modal.classList.add("done");
    bCancel.textContent = T("完成", "Done");
    bCancel.onclick = close;
  }
  const frames = (n) => new Promise((r) => { const f = () => (--n <= 0 ? r() : requestAnimationFrame(f)); requestAnimationFrame(f); });

  async function recordExact(o, modal, prog, bGo, bCancel, close) {
    const canvas = $("#canvas");
    const editor = document.querySelector(".editor");
    const prevScale = setRenderScale(o.scale);
    const job = { cancel: false };
    st.exporting = job;
    modal.classList.add("busy");
    bGo.disabled = true;
    bCancel.textContent = T("停止", "Stop");
    editor && editor.classList.add("ui-hidden", "recording");
    root.classList.add("recording");
    const bar = prog.querySelector("i"), pct = prog.querySelector("span");
    const cam = window.skyCam;
    const clock0 = cam.clockNow ? cam.clockNow() : 0;
    const restore = () => {
      if (cam.clockFix) cam.clockFix(-1);
      editor && editor.classList.remove("ui-hidden", "recording");
      root.classList.remove("recording");
      if (prevScale != null) setRenderScale(parseFloat(prevScale) / 100);
      st.exporting = null;
      modal.classList.remove("busy");
      render();
    };
    let enc = null;
    try {
      st.t = 0; apply(0);
      if (cam.clockFix) cam.clockFix(clock0);
      await new Promise((r) => setTimeout(r, 400));
      await frames(3);
      // H.264 needs even dimensions; the frame is cropped by at most one pixel.
      const W = canvas.width & ~1, H = canvas.height & ~1;
      const cfg = await pickCodec(W, H, o.fps, o.mbps * 1e6);
      if (!cfg) throw new Error(T(`编码器不支持 ${W}×${H}，请降低分辨率`, `No H.264 encoder for ${W}×${H}; lower the resolution`));
      const samples = [];
      let avcC = null, err = null;
      enc = new VideoEncoder({
        output: (chunk, meta) => {
          const d = meta && meta.decoderConfig && meta.decoderConfig.description;
          if (d && !avcC) avcC = (d instanceof ArrayBuffer ? new Uint8Array(d) : new Uint8Array(d.buffer, d.byteOffset, d.byteLength)).slice();
          const data = new Uint8Array(chunk.byteLength); chunk.copyTo(data);
          samples.push({ data, key: chunk.type === "key", pts: Math.round((chunk.timestamp * o.fps) / 1e6) });
        },
        error: (e) => { err = e; },
      });
      enc.configure(cfg);
      const n = Math.max(1, Math.round(st.dur * o.fps)) + 1;
      const t0 = performance.now();
      for (let i = 0; i < n && !job.cancel && !err; i++) {
        const t = Math.min(st.dur, i / o.fps);
        st.t = t; apply(t);
        if (cam.clockFix) cam.clockFix(clock0 + i / o.fps);
        await frames(2); // the editor's own rAF loop has drawn this pose
        const vf = new VideoFrame(canvas, { timestamp: Math.round((i * 1e6) / o.fps), duration: Math.round(1e6 / o.fps), visibleRect: { x: 0, y: 0, width: W, height: H } });
        enc.encode(vf, { keyFrame: i % (o.fps * 2) === 0 });
        vf.close();
        while (enc.encodeQueueSize > 3) await new Promise((r) => setTimeout(r, 4));
        const p = (i + 1) / n, el = (performance.now() - t0) / 1000;
        bar.style.transform = `scaleX(${p})`;
        pct.textContent = `${T("渲染", "Rendering")} ${i + 1} / ${n} ${T("帧", "frames")} · ${Math.round(p * 100)}% · ${T("剩余", "ETA")} ${fmt((el / (i + 1)) * (n - i - 1))}`;
      }
      if (!job.cancel && !err) await enc.flush();
      if (err) throw err;
      enc.close(); enc = null;
      restore();
      if (job.cancel) { close(); return; }
      if (!avcC || !samples.length) throw new Error("encoder produced no output");
      const blob = mp4Mux(samples, avcC, W, H, o.fps);
      await saveBlob(o, blob);
      finish(o, blob, prog, bCancel, close, modal);
    } catch (e) {
      console.error(e);
      try { enc && enc.close(); } catch (_) {}
      if (st.exporting) restore();
      pct.textContent = `${T("导出失败", "Export failed")}: ${(e && e.message) || e}`;
      modal.classList.add("done");
      bCancel.textContent = T("关闭", "Close");
      bCancel.onclick = close;
    }
  }

  // Minimal MP4 (ISO BMFF) muxer for one H.264 track: ftyp, mdat, moov.
  function mp4Mux(samples, avcC, W, H, fps) {
    const enc8 = (s) => new TextEncoder().encode(s);
    const u32 = (v) => { const b = new Uint8Array(4); new DataView(b.buffer).setUint32(0, v >>> 0); return b; };
    const u16 = (v) => { const b = new Uint8Array(2); new DataView(b.buffer).setUint16(0, v); return b; };
    const u64 = (v) => { const b = new Uint8Array(8); const d = new DataView(b.buffer); d.setUint32(0, Math.floor(v / 2 ** 32)); d.setUint32(4, v >>> 0); return b; };
    const cat = (parts) => { const n = parts.reduce((a, p) => a + p.length, 0); const o = new Uint8Array(n); let k = 0; for (const p of parts) { o.set(p, k); k += p.length; } return o; };
    const box = (type, ...parts) => { const body = cat(parts); return cat([u32(body.length + 8), enc8(type), body]); };
    const full = (type, ver, flags, ...parts) => box(type, u32((ver << 24) | flags), ...parts);
    const zeros = (n) => new Uint8Array(n);
    const matrix = cat([u32(0x10000), u32(0), u32(0), u32(0), u32(0x10000), u32(0), u32(0), u32(0), u32(0x40000000)]);
    const n = samples.length;
    // Decode order = output order; shift decode times so pts − dts ≥ 0.
    let shift = 0;
    samples.forEach((s, i) => { shift = Math.max(shift, i - s.pts); });
    const offs = samples.map((s, i) => s.pts - (i - shift));
    const needCtts = offs.some((v) => v !== 0);
    const dur = n; // track timescale = fps, one tick per frame
    const movieDur = Math.round((dur * 1000) / fps);
    const ftyp = box("ftyp", enc8("isom"), u32(0x200), enc8("isomiso2avc1mp41"));
    const dataLen = samples.reduce((a, s) => a + s.data.length, 0);
    const mdatHead = cat([u32(1), enc8("mdat"), u64(dataLen + 16)]);
    const chunkOffset = ftyp.length + mdatHead.length;
    const avc1 = box("avc1", zeros(6), u16(1), zeros(16), u16(W), u16(H), u32(0x480000), u32(0x480000), u32(0), u16(1), zeros(32), u16(0x18), u16(0xffff), box("avcC", avcC));
    const stts = full("stts", 0, 0, u32(1), u32(n), u32(1));
    const keys = []; samples.forEach((s, i) => s.key && keys.push(u32(i + 1)));
    const stss = full("stss", 0, 0, u32(keys.length), ...keys);
    const ctts = needCtts ? full("ctts", 0, 0, u32(n), ...offs.flatMap((v) => [u32(1), u32(v)])) : new Uint8Array(0);
    const stsc = full("stsc", 0, 0, u32(1), u32(1), u32(n), u32(1));
    const stsz = full("stsz", 0, 0, u32(0), u32(n), ...samples.map((s) => u32(s.data.length)));
    const co64 = full("co64", 0, 0, u32(1), u64(chunkOffset));
    const stbl = box("stbl", full("stsd", 0, 0, u32(1), avc1), stts, ctts, stss, stsc, stsz, co64);
    const minf = box("minf", full("vmhd", 0, 1, zeros(8)), box("dinf", full("dref", 0, 0, u32(1), full("url ", 0, 1))), stbl);
    const mdia = box("mdia",
      full("mdhd", 0, 0, u32(0), u32(0), u32(fps), u32(dur), u16(0x55c4), u16(0)),
      full("hdlr", 0, 0, u32(0), enc8("vide"), zeros(12), enc8("VideoHandler\0")),
      minf);
    const edts = shift > 0 ? box("edts", full("elst", 0, 0, u32(1), u32(movieDur), u32(shift), u32(0x10000))) : new Uint8Array(0);
    const tkhd = full("tkhd", 0, 3, u32(0), u32(0), u32(1), u32(0), u32(movieDur), zeros(8), u16(0), u16(0), u16(0), u16(0), matrix, u32(W << 16), u32(H << 16));
    const mvhd = full("mvhd", 0, 0, u32(0), u32(0), u32(1000), u32(movieDur), u32(0x10000), u16(0x100), zeros(10), matrix, zeros(24), u32(2));
    const moov = box("moov", mvhd, box("trak", tkhd, edts, mdia));
    return new Blob([ftyp, mdatHead, ...samples.map((s) => s.data), moov], { type: "video/mp4" });
  }

  async function record(o, modal, prog, bGo, bCancel, close) {
    const canvas = $("#canvas");
    const editor = document.querySelector(".editor");
    const prevScale = setRenderScale(o.scale);
    const job = { cancel: false };
    st.exporting = job;
    modal.classList.add("busy");
    bGo.disabled = true;
    bCancel.textContent = T("停止", "Stop");
    editor && editor.classList.add("ui-hidden", "recording");
    root.classList.add("recording");
    // Let the new resolution settle and the first keyframe pose render.
    st.t = 0; apply(0);
    await new Promise((r) => setTimeout(r, 600));
    const stream = canvas.captureStream(o.fps);
    const rec = new MediaRecorder(stream, { mimeType: o.mime, videoBitsPerSecond: o.mbps * 1e6 });
    const chunks = [];
    rec.ondataavailable = (e) => e.data && e.data.size && chunks.push(e.data);
    const done = new Promise((r) => (rec.onstop = r));
    rec.start(250);
    const t0 = performance.now();
    const bar = prog.querySelector("i"), pct = prog.querySelector("span");
    await new Promise((resolve) => {
      const step = () => {
        const t = (performance.now() - t0) / 1000;
        if (job.cancel || t >= st.dur) { apply(Math.min(t, st.dur)); resolve(); return; }
        apply(t); st.t = t;
        const p = t / st.dur;
        bar.style.transform = `scaleX(${p})`;
        pct.textContent = `${Math.round(p * 100)}%`;
        requestAnimationFrame(step);
      };
      requestAnimationFrame(step);
    });
    await new Promise((r) => setTimeout(r, 120));
    rec.stop();
    await done;
    stream.getTracks().forEach((t) => t.stop());
    editor && editor.classList.remove("ui-hidden", "recording");
    root.classList.remove("recording");
    if (prevScale != null) setRenderScale(parseFloat(prevScale) / 100);
    st.exporting = null;
    modal.classList.remove("busy");
    render();
    if (job.cancel) { close(); return; }
    const blob = new Blob(chunks, { type: o.mime.split(";")[0] });
    await saveBlob(o, blob);
    finish(o, blob, prog, bCancel, close, modal);
  }

  // ---------------------------------------------------------------- mount
  function mount() {
    const vp = $("#viewport");
    if (!vp || root.isConnected) return;
    vp.append(root);
    titles(); layoutRuler(); render();
    requestAnimationFrame(tick);
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", mount); else mount();
  window.addEventListener("skycam-ready", () => { if (st.open) { load(); layoutRuler(); render(); } });
  // Language switch (i18n.js sets window.skyLang).
  document.addEventListener("click", (e) => { if (e.target.closest && e.target.closest("#btn-lang")) setTimeout(() => { titles(); render(); }, 0); });
})();

// FOV slider (top bar): drag to change, double-click resets to 60°.
(() => {
  const init = () => {
    const sl = document.getElementById("fov-slider"), val = document.getElementById("fov-val");
    if (!sl || !window.skyCam || !window.skyCam.setFov) return;
    const show = (d) => { sl.value = String(Math.round(d)); val.textContent = `${Math.round(d)}°`; };
    const set = (d) => { window.skyCam.setFov(d); show(d); try { localStorage.setItem("sky.fov", String(d)); } catch (_) {} };
    let saved = 60;
    try { saved = parseFloat(localStorage.getItem("sky.fov")) || 60; } catch (_) {}
    set(saved);
    sl.addEventListener("input", () => set(parseFloat(sl.value)));
    sl.addEventListener("dblclick", () => set(60));
    window.addEventListener("skyfov", () => show(window.skyCam.fov()));
  };
  if (window.skyCam) init(); else window.addEventListener("skycam-ready", init, { once: true });
})();
