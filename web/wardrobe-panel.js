// Outfit viewer overlay: the bundled wardrobe page in an iframe, loaded on first open.
(() => {
  const toggle = document.getElementById("wardrobe-toggle");
  const overlay = document.getElementById("wardrobe-overlay");
  const frame = document.getElementById("wardrobe-frame");
  const close = document.getElementById("wardrobe-close");
  if (!toggle || !overlay || !frame) return;
  const setOpen = (open) => {
    if (open && !frame.getAttribute("src")) frame.setAttribute("src", "wardrobe/index.html");
    frame.onload = () => { try { frame.contentWindow.__wardrobePaused = overlay.hidden; } catch (_) {} };
    overlay.hidden = !open;
    try { frame.contentWindow.__wardrobePaused = !open; } catch (_) {}
    toggle.setAttribute("aria-pressed", String(open));
    if (open) close.focus(); else toggle.focus();
  };
  toggle.addEventListener("click", () => setOpen(overlay.hidden));
  close.addEventListener("click", () => setOpen(false));
  overlay.addEventListener("click", (e) => { if (e.target === overlay) setOpen(false); });
  document.addEventListener("keydown", (e) => { if (e.key === "Escape" && !overlay.hidden) { e.stopPropagation(); setOpen(false); } }, true);
})();
