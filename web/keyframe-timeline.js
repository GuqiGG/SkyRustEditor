// Shared viewport timeline for camera and object tracks. Adapters own their poses and persistence.
(() => {
  const h = (tag, cls, html) => { const e = document.createElement(tag); if (cls) e.className = cls; if (html != null) e.innerHTML = html; return e; };
  const T = (zh, en) => window.skyLang === "en" ? en : zh;
  const fmt = (t) => { const m = Math.floor(t / 60), s = t - m * 60; return `${String(m).padStart(2, "0")}:${s.toFixed(1).padStart(4, "0")}`; };
  const ICON_PLAY = `<svg viewBox="0 0 24 24" width="16" height="16" fill="currentColor"><path d="M8 5.5v13a1 1 0 0 0 1.5.86l10.4-6.5a1 1 0 0 0 0-1.72L9.5 4.64A1 1 0 0 0 8 5.5z"/></svg>`;
  const ICON_PAUSE = `<svg viewBox="0 0 24 24" width="16" height="16" fill="currentColor"><rect x="6.5" y="5" width="4" height="14" rx="1.2"/><rect x="13.5" y="5" width="4" height="14" rx="1.2"/></svg>`;
  const ICON_KEY = `<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"><path d="M12 3.5l8.5 8.5-8.5 8.5L3.5 12z"/><path d="M12 8.5v7M8.5 12h7" stroke-linecap="round"/></svg>`;
  const ICON_DEL = `<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M5 7h14M10 7V5h4v2M7 7l1 12h8l1-12"/></svg>`;
  const ICON_LOOP = `<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M17 3l3 3-3 3"/><path d="M4 12V9a3 3 0 0 1 3-3h13M7 21l-3-3 3-3"/><path d="M20 12v3a3 3 0 0 1-3 3H4"/></svg>`;

  window.skyKeyframeTimeline = function (st, a, { min = 1, max = 600, step = 1, extra } = {}) {
    const panel = h("div", "ct-panel");
    const bar = h("div", "ct-bar");
    const bPlay = h("button", "ct-btn", ICON_PLAY);
    const bKey = h("button", "ct-btn ct-accent", ICON_KEY);
    const bDel = h("button", "ct-btn", ICON_DEL);
    const bLoop = h("button", "ct-btn", ICON_LOOP);
    const time = h("span", "ct-time");
    const durWrap = h("label", "ct-dur");
    const durIn = h("input");
    for (const [button, action] of [[bPlay, "play"], [bKey, "record"], [bDel, "delete"], [bLoop, "loop"]]) {
      button.type = "button"; button.dataset.action = action;
    }
    Object.assign(durIn, { type: "number", min: String(min), max: String(max), step: String(step) });
    durWrap.append(h("span"), durIn, h("span", "", "s"));
    bar.append(bPlay, bKey, bDel, bLoop, time, h("span", "ct-sp"), durWrap);
    if (extra) bar.append(extra);
    const track = h("div", "ct-track");
    const ruler = h("div", "ct-ruler"), lane = h("div", "ct-lane");
    const curve = h("div", "ct-fill"), head = h("div", "ct-head");
    lane.append(curve); track.append(ruler, lane, head); panel.append(bar, track);

    const titles = () => {
      for (const [e, title] of [[bPlay, T("播放 / 暂停（P）", "Play / pause (P)")],
        [bKey, T("在播放头处记录关键帧（I）", "Record keyframe at playhead (I)")],
        [bDel, T("删除选中的关键帧（Delete）", "Delete selected keyframe (Delete)")],
        [bLoop, T("循环播放", "Loop")]]) {
        e.title = title; e.setAttribute("aria-label", title);
      }
      durWrap.firstChild.textContent = T("时长", "Length");
    };
    const layoutRuler = () => {
      ruler.replaceChildren();
      const interval = st.dur <= 12 ? 1 : st.dur <= 30 ? 2 : st.dur <= 90 ? 5 : Math.max(10, Math.ceil(st.dur / 120) * 10);
      for (let s = 0; s <= st.dur + 1e-6; s += interval) {
        const tick = h("span", "ct-tick", `<i></i><b>${s}s</b>`);
        tick.style.left = `${(s / st.dur) * 100}%`; ruler.append(tick);
      }
    };
    const renderTime = () => {
      head.style.left = `${(st.t / st.dur) * 100}%`;
      time.textContent = `${fmt(st.t)} / ${fmt(st.dur)}`;
    };
    const render = () => {
      lane.querySelectorAll(".ct-key").forEach(e => e.remove());
      st.keys.forEach((k, i) => {
        const d = h("button", "ct-key" + (i === st.sel ? " sel" : ""));
        d.type = "button"; d.dataset.key = String(i);
        d.style.left = `${(k.t / st.dur) * 100}%`;
        d.title = fmt(k.t);
        d.setAttribute("aria-label", `${T("关键帧", "Keyframe")} ${i + 1} · ${d.title}`);
        d.setAttribute("aria-pressed", String(i === st.sel));
        d.addEventListener("pointerdown", e => startKeyDrag(e, i));
        d.addEventListener("click", e => { if (e.detail === 0) a.select(i); });
        lane.append(d);
      });
      const ts = st.keys.map(k => k.t);
      if (ts.length > 1) {
        const lo = Math.min(...ts), hi = Math.max(...ts);
        curve.style.left = `${(lo / st.dur) * 100}%`;
        curve.style.width = `${((hi - lo) / st.dur) * 100}%`;
        curve.style.opacity = "1";
      } else curve.style.opacity = "0";
      renderTime();
      bPlay.innerHTML = st.playing ? ICON_PAUSE : ICON_PLAY;
      bPlay.disabled = !st.keys.length;
      bLoop.classList.toggle("on", st.loop);
      bLoop.setAttribute("aria-pressed", String(st.loop));
      bDel.disabled = !a.canDelete();
      if (document.activeElement !== durIn) durIn.value = String(st.dur);
      a.render?.();
    };
    function record() {
      if (a.record() === false) return;
      bKey.classList.remove("pulse"); void bKey.offsetWidth; bKey.classList.add("pulse");
    }
    const laneTime = e => { const r = lane.getBoundingClientRect(); return Math.max(0, Math.min(st.dur, (e.clientX - r.left) / r.width * st.dur)); };
    let cancelDrag;
    function drag(e, move, finish) {
      cancelDrag?.();
      const onMove = ev => { if (ev.pointerId === e.pointerId) move(laneTime(ev)); };
      const up = ev => { if (ev.pointerId === e.pointerId) { cancelDrag(); finish?.(); } };
      cancelDrag = () => {
        window.removeEventListener("pointermove", onMove); window.removeEventListener("pointerup", up);
        window.removeEventListener("pointercancel", cancelDrag); window.removeEventListener("blur", cancelDrag); cancelDrag = undefined;
      };
      window.addEventListener("pointermove", onMove); window.addEventListener("pointerup", up);
      window.addEventListener("pointercancel", cancelDrag); window.addEventListener("blur", cancelDrag);
    }
    function startKeyDrag(e, i) {
      if (e.button !== 0) return;
      e.stopPropagation(); e.preventDefault();
      a.select(i);
      if (a.canMove?.(i) === false) return;
      let last;
      drag(e, t => { last = t; a.drag(i, t); }, () => { if (last !== undefined) a.drop(i, last); });
    }
    track.addEventListener("pointerdown", e => {
      if (e.button !== 0 || e.target.closest(".ct-key")) return;
      e.preventDefault(); a.seek(laneTime(e)); drag(e, a.seek);
    });
    bPlay.addEventListener("click", a.play);
    bKey.addEventListener("click", record);
    bDel.addEventListener("click", a.remove);
    bLoop.addEventListener("click", a.loop);
    durIn.addEventListener("change", () => {
      a.duration(Math.max(min, Math.min(max, parseFloat(durIn.value) || st.dur)));
      durIn.value = String(st.dur);
    });
    window.addEventListener("keydown", e => {
      if (!a.active() || e.defaultPrevented || e.target.closest?.("input, textarea, select, [contenteditable=true]") || e.ctrlKey || e.metaKey || e.altKey) return;
      const act = e.code === "KeyI" ? record : e.code === "KeyP" ? a.play :
        ((e.code === "Delete" || e.code === "Backspace") && (st.sel >= 0 || a.reserveDelete?.())) ? () => { if (a.canDelete()) a.remove(); } : null;
      if (!act) return;
      e.preventDefault(); e.stopPropagation();
      if (!e.repeat) act();
    }, true);
    document.addEventListener("click", e => { if (e.target.closest?.("#btn-lang")) setTimeout(titles, 0); });
    titles();
    return { panel, render, renderTime, layoutRuler, cancelDrag: () => cancelDrag?.() };
  };
  window.skyKeyframeTime = fmt;
})();
