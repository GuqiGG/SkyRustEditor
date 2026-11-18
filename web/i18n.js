// Chinese / English switch for the static UI (top-right button).
// Elements carry their English text in data-en (and data-en-placeholder).
(function () {
  const KEY = "sky.lang";
  let lang = "zh";
  try { lang = localStorage.getItem(KEY) || "zh"; } catch (e) {}
  function apply() {
    document.documentElement.lang = lang === "en" ? "en" : "zh-CN";
    document.querySelectorAll("[data-en]").forEach((el) => {
      if (el.dataset.zh === undefined) el.dataset.zh = el.textContent;
      el.textContent = lang === "en" ? el.dataset.en : el.dataset.zh;
    });
    document.querySelectorAll("[data-en-placeholder]").forEach((el) => {
      if (el.dataset.zhPlaceholder === undefined) el.dataset.zhPlaceholder = el.placeholder;
      el.placeholder = lang === "en" ? el.dataset.enPlaceholder : el.dataset.zhPlaceholder;
    });
    const b = document.getElementById("btn-lang");
    if (b) b.textContent = lang === "en" ? "中" : "EN";
    window.skyLang = lang;
  }
  window.skySetLang = function (l) { lang = l; try { localStorage.setItem(KEY, l); } catch (e) {} apply(); };
  document.addEventListener("click", (e) => {
    if (e.target && e.target.closest && e.target.closest("#btn-lang")) window.skySetLang(lang === "en" ? "zh" : "en");
    const fold = e.target && e.target.closest && e.target.closest("#maps-fold");
    if (fold) {
      const open = fold.getAttribute("aria-expanded") !== "true";
      fold.setAttribute("aria-expanded", String(open));
      document.getElementById("panel-maps").classList.toggle("folded", !open);
      try { localStorage.setItem("sky.mapsFolded", open ? "0" : "1"); } catch (e) {}
    }
  });
  function init() {
    apply();
    let folded = false;
    try { folded = localStorage.getItem("sky.mapsFolded") === "1"; } catch (e) {}
    const p = document.getElementById("panel-maps"), f = document.getElementById("maps-fold");
    if (p && f && folded) { p.classList.add("folded"); f.setAttribute("aria-expanded", "false"); }
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init); else init();
})();
