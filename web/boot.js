// Sky Editor: 禁止未经授权绕过软件保护或分发破解版本，适用法律另有规定的除外。
import { projectSources, enterProject, showProjects } from "./projects.js";

const params = new URLSearchParams(location.search);
const project = params.get("project");
const nativeProjects = !!window.ipc && location.hostname === "sky.localhost";
if (params.get("play") !== "1" && (project !== null || !location.search)) {
  const sources = await projectSources(nativeProjects);
  if (project === null) showProjects(sources, nativeProjects);
  else {
    try { enterProject(project, sources); }
    catch (error) {
      history.replaceState(null, "", location.pathname);
      showProjects(sources, nativeProjects, error.message);
    }
  }
}
if (document.getElementById("screen-projects").hidden) await startEditor();

function wireModelImport(levelName, importModel) {
  const trigger = document.getElementById("edit-model-import");
  const picker = document.getElementById("edit-model-files");
  if (!trigger || !picker) return;
  const dialog = document.createElement("dialog");
  dialog.id = "edit-model-dialog";
  dialog.setAttribute("aria-labelledby", "edit-model-title");
  dialog.setAttribute("aria-describedby", "edit-model-help");
  dialog.innerHTML = `
    <h2 id="edit-model-title">导入模型</h2>
    <p id="edit-model-help">请选择一个 OBJ、glTF、GLB 或 GLF 模型。请同时选择所需的 MTL、BIN 和贴图文件。</p>
    <p id="edit-model-status" role="status" tabindex="-1"></p>
    <div class="edit-model-actions">
      <button type="button" id="edit-model-cancel">取消</button>
      <button type="button" id="edit-model-choose" autofocus>选择文件…</button>
      <button type="button" id="edit-model-confirm" disabled>确认导入</button>
    </div>`;
  dialog.append(picker);
  document.body.append(dialog);
  const choose = document.getElementById("edit-model-choose");
  const confirm = document.getElementById("edit-model-confirm");
  const cancel = document.getElementById("edit-model-cancel");
  const status = document.getElementById("edit-model-status");
  let scene, busy = false;
  let files = [];
  const describe = (text, error = false) => {
    status.textContent = text;
    status.classList.toggle("is-error", error);
  };
  const setBusy = value => {
    busy = value;
    choose.disabled = confirm.disabled = cancel.disabled = value;
  };
  trigger.addEventListener("click", () => {
    if (dialog.open) return;
    scene = levelName();
    setBusy(false);
    cancel.textContent = "取消";
    choose.hidden = confirm.hidden = false;
    confirm.disabled = true;
    describe("尚未选择文件。");
    dialog.showModal();
  });
  cancel.addEventListener("click", () => dialog.close());
  dialog.addEventListener("cancel", event => { if (busy) event.preventDefault(); });
  dialog.addEventListener("close", () => {
    files = [];
    picker.value = "";
    if (trigger.isConnected) trigger.focus();
  });
  dialog.addEventListener("keydown", event => event.stopPropagation());
  choose.addEventListener("click", () => picker.click());
  picker.addEventListener("change", () => {
    if (!dialog.open || busy) return;
    files = Array.from(picker.files);
    picker.value = "";
    const entries = files.filter(file => /\.(obj|gltf|glb|glf)$/i.test(file.name));
    confirm.disabled = entries.length !== 1;
    if (confirm.disabled) {
      describe("请选择且仅选择一个模型主文件，并同时选择它的配套文件。", true);
      return;
    }
    describe(`${entries[0].name} · 共 ${files.length} 个文件`);
    confirm.focus();
  });
  confirm.addEventListener("click", async () => {
    if (!dialog.open || busy || confirm.disabled) return;
    describe("正在读取模型与配套材质…");
    status.focus();
    setBusy(true);
    try {
      const { parseModelFiles, decodeImportedImages } = await import("./model-import.mjs");
      const model = await decodeImportedImages(await parseModelFiles(files));
      if (levelName() !== scene) throw new Error("地图已切换，请关闭窗口后在当前地图重新导入模型。");
      importModel(JSON.stringify(model));
      setBusy(false);
      files = [];
      describe(`已导入 ${model.name}。`);
      choose.hidden = confirm.hidden = true;
      cancel.textContent = "完成";
      cancel.focus();
    } catch (error) {
      setBusy(false);
      describe(`导入失败：${error?.message ?? String(error)}`, true);
      choose.focus();
    }
  });
}

async function startEditor() {
  const params = new URLSearchParams(location.search);
  const legacyId = params.get("legacy");
  const player = params.get("play") === "1";
  const native = !player && window.ipc && location.hostname === "sky.localhost";
  if (native && !window.skyProjectId) {
    const archiveButtons = ["btn-import-mobile", "btn-import-mobile-setup"].map(id => document.getElementById(id));
    const assetsButton = document.getElementById("btn-import-assets");
    for (const button of archiveButtons) {
      button.hidden = false;
      button.addEventListener("click", () => window.ipc.postMessage("import-mobile"));
    }
    assetsButton.hidden = false;
    assetsButton.addEventListener("click", () => window.ipc.postMessage("import-assets"));
    document.getElementById("btn-import-back").hidden = !legacyId;
    window.skyImportBusy = (busy) => {
      for (const button of archiveButtons) {
        button.disabled = busy;
        button.textContent = busy ? "正在读取并转换…" : "导入 APK / IPA / ZIP";
      }
      assetsButton.disabled = busy;
    };
  }
  let redirecting = false;
  if (!window.skyProjectId && !player && params.get("dev") === "1" && params.get("setup") !== "1") {
    await fetch("/__imports.json").then((response) => response.ok ? response.json() : []).then((imports) => {
      if (!imports.length) return;
      const preferenceKey = "sky.legacyLibrary";
      const selected = imports.find(([id]) => id === legacyId);
      if (legacyId === null && !params.has("level")) {
        const previous = localStorage.getItem(preferenceKey);
        if (previous !== "") {
          const remembered = imports.find(([id]) => id === previous) || imports[0];
          params.set("legacy", remembered[0]);
          location.replace("?" + params);
          redirecting = true;
          return;
        }
      }
      if (selected || legacyId === "") localStorage.setItem(preferenceKey, selected?.[0] ?? "");
      const library = document.getElementById("legacy-library");
      library.add(new Option("Steam 版（本机 assets）", ""));
      for (const [id, report] of imports) {
        const skipped = Object.keys(report.skipped).length;
        library.add(new Option(report.package + (skipped ? "（跳过 " + skipped + " 关）" : ""), id));
      }
      library.value = selected?.[0] ?? "";
      library.hidden = false;
      library.addEventListener("change", () => {
        // An explicit empty legacy value selects Steam even with an old preference.
        location.search = new URLSearchParams({ dev: "1", legacy: library.value }).toString();
      });
    }).catch(console.error);
  }

  try {
    if (!redirecting) {
      if (player) {
        const response = await fetch("/player-scene.json");
        if (!response.ok) throw new Error("缺少遇境场景快照");
        window.skyPlayerScene = await response.text();
        document.body.classList.add("scene-player");
        document.getElementById("screen-editor").classList.add("ui-hidden");
      }
      const wasm = await import("./pkg/sky_editor.js");
      const { default: init, main_start, cam_get, cam_set, level_name, clock_now, clock_fix, cam_fov_get, cam_fov_set, import_model_json } = wasm;
      await init();
      main_start();
      if (!player) wireModelImport(level_name, import_model_json);
      if (native && !legacyId) {
        const { attachMusic } = await import("./music.js");
        attachMusic(level_name);
      }
      // Camera bridge for the keyframe timeline (camtrack.js).
      window.skyCam = { get: () => Array.from(cam_get()), set: (x, y, z, yaw, pitch, roll) => cam_set(x, y, z, yaw, pitch, roll || 0), level: () => level_name(), clockNow: () => clock_now(), clockFix: (t) => clock_fix(t), fov: () => cam_fov_get(), setFov: (d) => cam_fov_set(d) };
      window.dispatchEvent(new Event("skycam-ready"));
      // Wardrobe bridge (wardrobe-mode.js): Sky Kid in the official renderer.
      window.skyAvatar = {
        outfit: (items) => wasm.avatar_outfit(JSON.stringify(items)),
        play: (pack, seq) => wasm.avatar_play(JSON.stringify({ pack, seq })),
        setPlaying: (on) => wasm.avatar_set_playing(!!on),
        setLooping: (on) => wasm.avatar_set_looping(!!on),
        state: () => JSON.parse(wasm.avatar_state()),
        focus: () => wasm.avatar_focus(),
        actionBar: async () => JSON.parse(await wasm.avatar_actionbar()),
        dataDir: () => wasm.avatar_data_dir(),
        setBackdrop: (on) => wasm.avatar_set_backdrop(!!on),
        center: () => Array.from(wasm.avatar_center()),
        project: (x, y, z) => Array.from(wasm.avatar_project(x, y, z)),
        ray: (sx, sy) => Array.from(wasm.avatar_ray(sx, sy)),
        setLight: (pos, rgb, intensity, radius) => wasm.avatar_set_light(pos[0], pos[1], pos[2], rgb[0], rgb[1], rgb[2], intensity, radius),
      };
      window.dispatchEvent(new Event("skyavatar-ready"));
    }
  } catch (e) {
    document.body.textContent = "无法启动编辑器：" + (e && e.message ? e.message : e);
    console.error(e);
  }
}
