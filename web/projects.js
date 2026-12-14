import { chooseLatestApk } from "./apk-download.js";

const registry = "sky.projects.v1";
const legacyId = /^[a-zA-Z0-9-]{1,40}$/;
const projectId = /^[a-f0-9]{32}$/;
const savedKey = /^sky\.(?:(?:sceneEdits|portalDestinations)\.[a-f0-9]+:[^\x00-\x1f]+|camtrack\.[^\x00-\x1f]+)$/;
const fileLimit = 12 * 1024 * 1024;
const $ = (id) => document.getElementById(id);

async function json(path, fallback) {
  try {
    const response = await fetch(path, { cache: "no-store" });
    if (response.ok) return await response.json();
  } catch (error) {
    console.warn(path, error);
  }
  return fallback;
}

export async function projectSources(native) {
  const steam = native ? json("/__project-sources.json", {}).then(s => s?.steam === true)
    : fetch("/__assets/__list.json", { method: "HEAD" }).then(r => r.ok, () => false);
  const [available, imports] = await Promise.all([steam, json("/__imports.json", [])]);
  const old = new Map();
  if (Array.isArray(imports)) for (const item of imports) {
    if (Array.isArray(item) && typeof item[0] === "string" && legacyId.test(item[0])) {
      old.set(item[0], typeof item[1]?.package === "string" ? item[1].package : item[0]);
    }
  }
  return { steam: available, old };
}

function metadata(value) {
  if (!value || typeof value.name !== "string" || !value.name.trim() || value.name.length > 80 ||
      typeof value.source !== "string" || (value.source !== "" && !legacyId.test(value.source)) ||
      typeof value.level !== "string" || value.level.length > 512) {
    throw new Error("项目文件格式无效。");
  }
  return { name: value.name.trim(), source: value.source, level: value.level };
}

function readProjects() {
  const items = JSON.parse(localStorage.getItem(registry) ?? "{}");
  return Object.entries(items).filter(([id]) => projectId.test(id)).map(([id, value]) => ({
    ...metadata(value), id, used: Number.isFinite(value.used) ? value.used : 0,
  })).sort((a, b) => b.used - a.used);
}

function saveProject(project) {
  const items = Object.fromEntries(readProjects().map(p => [p.id, p]));
  items[project.id] = project;
  localStorage.setItem(registry, JSON.stringify(items));
}

function prefix(id) { return "sky.project." + id + "."; }

function installProject(project, entries = []) {
  const id = Array.from(crypto.getRandomValues(new Uint8Array(16)), n => n.toString(16).padStart(2, "0")).join("");
  const created = { ...project, id, used: Date.now() };
  const written = [];
  try {
    for (const [key, value] of entries) {
      const path = prefix(id) + key;
      localStorage.setItem(path, value);
      written.push(path);
    }
    saveProject(created);
  } catch (error) {
    for (const path of written) localStorage.removeItem(path);
    throw error;
  }
  return created;
}

function decodeProject(text) {
  const data = JSON.parse(text);
  if (data?.format !== "sky-editor-project" || data.version !== 1 || !Array.isArray(data.saves)) {
    throw new Error("请选择版本兼容的 .skyproj 项目文件。");
  }
  const seen = new Set();
  for (const pair of data.saves) {
    if (!Array.isArray(pair) || pair.length !== 2 || typeof pair[0] !== "string" ||
        !savedKey.test(pair[0]) || seen.has(pair[0]) || typeof pair[1] !== "string") {
      throw new Error("项目文件中的存档格式无效。");
    }
    seen.add(pair[0]);
  }
  return installProject(metadata(data.project), data.saves);
}

function exportProject(project) {
  const base = prefix(project.id);
  const saves = [];
  for (const key of Object.keys(localStorage)) {
    if (key.startsWith(base) && savedKey.test(key.slice(base.length))) {
      saves.push([key.slice(base.length), localStorage.getItem(key)]);
    }
  }
  const blob = new Blob([JSON.stringify({ format: "sky-editor-project", version: 1, project: metadata(project), saves })], { type: "application/json" });
  if (blob.size > fileLimit) throw new Error("项目文件过大，无法导出。");
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = project.name.replace(/[<>:"/\\|?*\x00-\x1f]/g, "_") + ".skyproj";
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function activeUrl(project) {
  const url = new URL(location.pathname, location.origin);
  url.searchParams.set("project", project.id);
  return url;
}

export function enterProject(id, sources) {
  const project = readProjects().find(p => p.id === id);
  if (!project) throw new Error("找不到这个项目。");
  if (project.source && !sources.old.has(project.source)) {
    throw new Error("找不到项目使用的旧包体。请先重新导入对应的包体。");
  }
  if (!project.source && !sources.steam) throw new Error("找不到 Steam 资源。请先选择 Steam assets 目录。");
  window.skyProjectId = project.id;
  window.skyProjectLevel = level => {
    try {
      const current = readProjects().find(p => p.id === project.id);
      if (current) saveProject({ ...current, level, used: Date.now() });
    } catch (error) {
      console.error(error);
      const button = $("project-back");
      button.textContent = "项目记录保存失败 · 返回项目管理器";
    }
  };
  $("project-back").onclick = () => location.assign(location.pathname);
  $("project-import-back").href = location.pathname;
  document.title = project.name + " · Sky Editor";
  // Rust's source loader reads these parameters from the current document.
  const url = activeUrl(project);
  url.searchParams.set("dev", "1");
  url.searchParams.set("legacy", project.source);
  if (project.level) url.searchParams.set("level", project.level);
  history.replaceState(null, "", url);
}

export function showProjects(sources, native, error = "") {
  const list = $("project-list");
  const status = $("project-status");
  const dialog = $("project-dialog");
  const dialogStatus = $("project-dialog-status");
  const source = $("project-source");
  const name = $("project-name");
  const open = $("project-open");
  const download = $("project-export");
  const remove = $("project-delete");
  const deleteDialog = $("project-delete-dialog");
  let selected, pendingDelete, busy = false;
  status.textContent = error;

  function select(project) {
    selected = project;
    open.disabled = download.disabled = remove.disabled = !project;
    for (const row of list.children) row.setAttribute("aria-pressed", String(row.dataset.id === project?.id));
  }
  function render(id) {
    const projects = readProjects();
    list.replaceChildren();
    $("project-empty").hidden = projects.length > 0;
    for (const project of projects) {
      const row = document.createElement("button");
      row.type = "button";
      row.className = "project-row";
      row.dataset.id = project.id;
      const label = document.createElement("strong");
      label.className = "project-name";
      label.textContent = project.name;
      const detail = document.createElement("span");
      detail.className = "project-meta";
      detail.textContent = [project.source ? sources.old.get(project.source) ?? "旧包体缺失" : "Steam", project.level.split("/").at(-1)].filter(Boolean).join(" · ");
      row.append(label, detail);
      row.onclick = () => select(project);
      row.ondblclick = () => launch(project);
      row.onkeydown = event => {
        if (event.key === "Enter") { event.preventDefault(); launch(project); }
      };
      list.append(row);
    }
    select(projects.find(p => p.id === id) ?? projects[0]);
  }
  function run(action, target = status) {
    try { return action(); } catch (failure) { target.textContent = failure.message; }
  }
  function launch(project) {
    if (!project) return;
    if (!project.source && !sources.steam && native) {
      status.textContent = "请选择 Steam assets 目录。";
      nativePick("project-pick-assets", false, () => location.assign(activeUrl(project)));
      return;
    }
    location.assign(activeUrl(project));
  }
  function create(sourceId) {
    const project = installProject(metadata({ name: name.value, source: sourceId, level: "" }));
    location.assign(activeUrl(project));
  }
  function nativePick(message, inDialog, done) {
    if (busy) return;
    const target = inDialog ? dialogStatus : status;
    const archive = message === "project-import-mobile";
    busy = true;
    $("project-create").disabled = $("project-cancel").disabled = true;
    target.textContent = archive ? "正在读取并转换包体…" : "请选择 Steam assets 目录…";
    function finish(result, failure) {
      busy = false;
      $("project-create").disabled = $("project-cancel").disabled = false;
      target.textContent = failure || "";
      if (result) run(() => done(result), target);
    }
    if (archive) window.skyProjectArchive = finish;
    else window.skyProjectAssets = finish;
    try { window.ipc.postMessage(message); }
    catch (failure) { finish(null, failure.message); }
  }

  $("screen-projects").hidden = false;
  document.title = "项目管理器 · Sky Editor";
  const oldEntry = $("project-legacy-entry");
  if (!native && !sources.steam) {
    oldEntry.href = "?setup=1";
    oldEntry.textContent = "使用本地资源目录";
    oldEntry.hidden = false;
  }
  run(() => {
    const oldLevel = localStorage.getItem("sky.lastLevel");
    const previous = localStorage.getItem("sky.legacyLibrary") ?? "";
    if (oldLevel) {
      const legacy = oldLevel.toLowerCase().startsWith("zlegacy/");
      if (legacy ? sources.old.has(previous) : sources.steam) {
        oldEntry.href = "?" + new URLSearchParams({ dev: "1", legacy: legacy ? previous : "", level: oldLevel });
        oldEntry.hidden = false;
      }
    }
    render();
  });
  $("projects-title").focus();
  open.onclick = () => launch(selected);
  download.onclick = () => run(() => { if (selected) exportProject(selected); });
  remove.onclick = () => {
    if (!selected || busy) return;
    pendingDelete = selected;
    deleteDialog.returnValue = "";
    $("project-delete-description").textContent =
      "将永久删除「" + selected.name + "」及其本地存档。Steam 资源、已导入的包体和导出的项目文件都会保留。";
    deleteDialog.showModal();
  };
  deleteDialog.onclose = () => {
    const project = pendingDelete;
    pendingDelete = undefined;
    if (!project || deleteDialog.returnValue !== "delete") return;
    run(() => {
      const remaining = readProjects().filter(item => item.id !== project.id);
      localStorage.setItem(registry, JSON.stringify(Object.fromEntries(remaining.map(item => [item.id, item]))));
      const base = prefix(project.id);
      for (const key of Object.keys(localStorage)) {
        if (key.startsWith(base)) localStorage.removeItem(key);
      }
      render();
      status.textContent = "已删除项目「" + project.name + "」。";
      (list.querySelector('[aria-pressed="true"]') ?? $("project-new")).focus();
    });
  };
  $("project-new").onclick = () => {
    if (busy) return;
    $("project-form").reset();
    dialogStatus.textContent = "";
    source.replaceChildren();
    if (sources.steam) source.add(new Option("Steam 版", "steam"));
    else if (native) source.add(new Option("Steam 版 · 选择 assets 目录…", "pick"));
    if (native) source.add(new Option("最新版 APK · 检查并确认下载…", "latest"));
    if (native) source.add(new Option("导入新包体 · APK / IPA / ZIP…", "archive"));
    for (const [id, label] of sources.old) source.add(new Option("已导入 · " + label, "old:" + id));
    $("project-create").disabled = !source.options.length;
    if (!source.options.length) dialogStatus.textContent = "没有可用资源。请在桌面版中选择 Steam 或导入包体。";
    dialog.showModal();
  };
  $("project-cancel").onclick = () => dialog.close();
  dialog.oncancel = event => { if (busy) event.preventDefault(); };
  $("project-form").onsubmit = event => {
    event.preventDefault();
    if (busy || !source.value) return;
    if (!name.value.trim()) { dialogStatus.textContent = "请输入项目名称。"; name.focus(); return; }
    if (source.value === "latest") {
      busy = true;
      dialog.close();
      chooseLatestApk().then(sourceId => {
        busy = false;
        if (sourceId) run(() => create(sourceId), status);
        else { dialog.showModal(); source.focus(); }
      }).catch(failure => {
        busy = false;
        dialogStatus.textContent = failure.message;
        dialog.showModal();
      });
    }
    else if (source.value === "archive") nativePick("project-import-mobile", true, create);
    else if (source.value === "pick") nativePick("project-pick-assets", true, () => { sources.steam = true; create(""); });
    else run(() => create(source.value === "steam" ? "" : source.value.slice(4)), dialogStatus);
  };
  const picker = document.createElement("input");
  picker.type = "file";
  picker.accept = ".skyproj,application/json";
  picker.hidden = true;
  $("screen-projects").append(picker);
  $("project-import").onclick = () => picker.click();
  picker.onchange = async () => {
    const file = picker.files[0];
    picker.value = "";
    if (!file) return;
    try {
      if (file.size > fileLimit) throw new Error("项目文件过大。");
      const project = decodeProject(await file.text());
      render(project.id);
      status.textContent = "项目已导入。";
    } catch (failure) {
      status.textContent = "导入失败 · " + failure.message;
    }
  };
}
