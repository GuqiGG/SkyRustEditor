// Steam export / apply sheet: replaces the native text dialog with stat tiles.
(() => {
  const svg = (d) => `<svg viewBox="0 0 24 24" aria-hidden="true">${d}</svg>`;
  const ICONS = {
    objects: svg('<path d="M12 3 4 7.5v9L12 21l8-4.5v-9z"/><path d="M4 7.5 12 12l8-4.5M12 12v9"/>'),
    terrainStamps: svg('<path d="m3 19 6-9 4 5 3-4 5 8z"/>'),
    clayStamps: svg('<circle cx="12" cy="12" r="8"/><circle cx="12" cy="12" r="3"/>'),
    clouds: svg('<path d="M7 18a4 4 0 0 1-.6-7.96A6 6 0 0 1 18 9a4.5 4.5 0 0 1-.5 9z"/>'),
    originalObjects: svg('<rect x="4" y="4" width="16" height="16" rx="3"/><path d="m9 12 2 2 4-4"/>'),
    originalTerrain: svg('<path d="m3 18 5-7 4 4 3-3 6 6z"/><circle cx="17" cy="7" r="2"/>'),
    terrainCopies: svg('<rect x="8" y="8" width="12" height="12" rx="2"/><path d="M16 4H6a2 2 0 0 0-2 2v10"/>'),
    animations: svg('<circle cx="12" cy="12" r="8"/><path d="m10 9 5 3-5 3z"/>'),
  };
  const BADGE = {
    confirm: svg('<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>'),
    done: svg('<path d="m6 12.5 4 4 8-9"/>'),
  };

  const root = document.createElement("div");
  root.className = "export-sheet";
  root.hidden = true;
  root.innerHTML = `
    <div class="export-sheet-card" role="dialog" aria-modal="true" aria-labelledby="export-sheet-title">
      <div class="export-sheet-badge"></div>
      <h2 id="export-sheet-title"></h2>
      <p class="export-sheet-sub"></p>
      <div class="export-sheet-stats"></div>
      <details class="export-sheet-omitted"><summary></summary><ul></ul></details>
      <p class="export-sheet-path mono"></p>
      <p class="export-sheet-note"></p>
      <div class="export-sheet-actions">
        <button type="button" class="btn large" data-act="cancel">取消</button>
        <button type="button" class="btn large primary" data-act="ok"></button>
      </div>
    </div>`;
  document.body.appendChild(root);
  const $ = (sel) => root.querySelector(sel);
  let reply = null;

  function fill(report, { mode, title, note, ok }) {
    root.dataset.mode = mode;
    $(".export-sheet-badge").innerHTML = BADGE[mode];
    $("#export-sheet-title").textContent = title;
    $(".export-sheet-sub").textContent = report.map || "";
    $(".export-sheet-stats").replaceChildren(...(report.stats || []).map(({ key, label, value }) => {
      const tile = document.createElement("div");
      tile.className = "export-stat";
      tile.dataset.zero = value ? "false" : "true";
      tile.innerHTML = `${ICONS[key] || ""}<strong></strong><span></span>`;
      tile.querySelector("strong").textContent = Number(value).toLocaleString();
      tile.querySelector("span").textContent = label;
      return tile;
    }));
    const count = (report.stats || []).length;
    $(".export-sheet-stats").style.setProperty("--cols", count === 4 || count <= 2 ? Math.min(count, 2) || 1 : 3);
    const omitted = report.omitted || [];
    const box = $(".export-sheet-omitted");
    box.hidden = !omitted.length;
    box.open = false;
    box.querySelector("summary").textContent = `${omitted.length} 项未写入游戏`;
    box.querySelector("ul").replaceChildren(...omitted.map((text) => {
      const li = document.createElement("li");
      li.textContent = text;
      return li;
    }));
    const path = $(".export-sheet-path");
    path.hidden = !report.path;
    path.textContent = report.path || "";
    $(".export-sheet-note").textContent = note;
    $('[data-act="cancel"]').hidden = mode !== "confirm";
    $('[data-act="ok"]').textContent = ok;
    root.hidden = false;
    requestAnimationFrame(() => root.classList.add("open"));
    $('[data-act="ok"]').focus();
  }

  function close(answer) {
    if (root.hidden) return;
    root.classList.remove("open");
    root.hidden = true;
    const send = reply;
    reply = null;
    if (send) send(answer);
  }

  root.addEventListener("click", (e) => {
    const act = e.target.closest("[data-act]")?.dataset.act;
    if (act) close(act === "ok");
    else if (e.target === root && root.dataset.mode !== "confirm") close(false);
  });
  root.addEventListener("keydown", (e) => {
    if (e.key === "Escape") { e.stopPropagation(); close(false); }
  });

  window.skyExportSheet = {
    confirm(report) {
      document.getElementById("edit-operation")?.setAttribute("hidden", "");
      reply = (ok) => window.ipc?.postMessage(`steam-confirm\n${ok ? 1 : 0}`);
      fill(report, {
        mode: "confirm", title: "应用到 Steam", ok: "应用",
        note: "将写入本地关卡文件，首次应用会保留原版备份，可随时在编辑器还原。请先关闭游戏。",
      });
    },
    done(report) {
      document.getElementById("edit-toast")?.classList.remove("visible");
      document.getElementById("edit-operation")?.setAttribute("hidden", "");
      const exported = !!report.path;
      fill(report, {
        mode: "done", ok: "完成",
        title: exported ? "补丁已导出" : "已应用到 Steam",
        note: exported ? "详细清单在补丁内的 manifest.json。" : "从 Steam 启动游戏即可体验。退出游戏后可在编辑器还原。",
      });
    },
  };
})();
