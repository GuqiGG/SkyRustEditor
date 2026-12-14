// Only timeline presentation lives here; the scene document and playback are owned by Rust.
(() => {
  const root = document.getElementById("object-track");
  const st = { keys: [], sel: -1, dur: 5, t: 0, loop: false, playing: false };
  const send = (action, index = -1, time = 0) => {
    if (!root.classList.contains("open")) return false;
    root.dataset.command = JSON.stringify([st.target, action, index, time]);
    root.dispatchEvent(new Event("sky-object-timeline"));
  };
  const ui = window.skyKeyframeTimeline(st, {
    active: () => root.classList.contains("open") && !root.closest(".ui-hidden") && !document.querySelector(".ct-modal-bg"),
    canDelete: () => st.sel > 0 && st.sel < st.keys.length - 1,
    reserveDelete: () => true,
    canMove: i => i > 0 && i < st.keys.length - 1,
    select: i => send("select", i), seek: t => send("seek", -1, t),
    drag: (i, t) => { st.keys[i].t = t; st.t = t; ui.render(); },
    drop: (i, t) => send("move", i, t),
    cancel: () => sync(),
    play: () => send("play"), record: () => send("record"), remove: () => send("delete", st.sel),
    loop: () => send("loop"), duration: t => send("duration", -1, t)
  }, { min: 0.1, max: 86400, step: "any" });
  root.append(ui.panel);
  function sync() {
    const data = JSON.parse(root.dataset.track || "null");
    root.classList.toggle("open", !!data);
    root.hidden = !data;
    if (JSON.stringify(data?.target) !== JSON.stringify(st.target)) ui.cancelDrag();
    if (!data) { st.target = undefined; return; }
    const relayout = st.dur !== data.dur || !st.target;
    Object.assign(st, data, { keys: data.keys.map(t => ({ t })), t: Number(root.dataset.time) });
    if (relayout) ui.layoutRuler();
    ui.render();
  }
  new MutationObserver(records => {
    if (records.some(r => r.attributeName === "data-track")) sync();
    else if (root.classList.contains("open")) { st.t = Number(root.dataset.time); ui.renderTime(); }
  }).observe(root, { attributeFilter: ["data-track", "data-time"] });
  document.addEventListener("click", e => { if (e.target.closest?.("#btn-lang")) setTimeout(sync, 0); });
  sync();
})();
