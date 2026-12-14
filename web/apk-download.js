let nextId = 0;
const listeners = new Map();
window.skyApkDownloadStatus = event => {
  if (event && Number.isSafeInteger(event.id)) listeners.get(event.id)?.(event);
};
const bytes = value => {
  if (!Number.isFinite(value) || value < 0) return "—";
  const units = ["B", "KiB", "MiB", "GiB"];
  const power = Math.min(3, Math.floor(Math.log2(Math.max(1, value)) / 10));
  return (value / 1024 ** power).toFixed(power ? 1 : 0) + " " + units[power];
};
function send(id, action) {
  if (!window.ipc?.postMessage) throw new Error("请在桌面版中下载最新版 APK。");
  window.ipc.postMessage("apk-download\n" + JSON.stringify({ id, action }));
}
function installStyle() {
  if (document.getElementById("apk-download-style")) return;
  const style = document.createElement("style");
  style.id = "apk-download-style";
  style.textContent = `
  .apk-sheet{--apk-label:var(--label,#f5f5f7);--apk-muted:var(--label-2,rgba(235,235,245,.65));--apk-tint:var(--tint,#0091ff);color:var(--apk-label);background:rgba(30,30,32,.86);backdrop-filter:blur(24px) saturate(180%);-webkit-backdrop-filter:blur(24px) saturate(180%);border:0;border-radius:28px;box-shadow:0 18px 65px rgba(0,0,0,.24);padding:30px;width:min(420px,calc(100vw - 48px));max-height:calc(100vh - 48px);overflow:auto;font:15px/1.5 -apple-system,BlinkMacSystemFont,Inter,"Segoe UI",sans-serif}
  .apk-sheet::backdrop{background:rgba(0,0,0,.35)}
  .apk-sheet h2{margin:0 0 10px;font-size:25px;line-height:1.25;letter-spacing:-.015em;font-weight:650}
  .apk-sheet p{margin:8px 0;color:var(--apk-muted);overflow-wrap:anywhere}
  .apk-sheet .apk-details{font-size:13px;min-height:20px;font-variant-numeric:tabular-nums}
  .apk-sheet progress{display:block;appearance:none;width:100%;height:6px;border:0;border-radius:99px;overflow:hidden;margin:22px 0 12px;background:rgba(142,142,147,.2)}
  .apk-sheet progress::-webkit-progress-bar{background:rgba(142,142,147,.2);border-radius:99px}
  .apk-sheet progress::-webkit-progress-value{background:var(--apk-tint);border-radius:99px;transition:width .15s linear}
  .apk-sheet progress:indeterminate{background:linear-gradient(90deg,rgba(142,142,147,.15),rgba(142,142,147,.5),rgba(142,142,147,.15));background-size:200% 100%;animation:apk-wait 1.4s linear infinite}
  .apk-sheet progress:indeterminate::-webkit-progress-bar{background:transparent}
  .apk-sheet [hidden]{display:none!important}
  .apk-actions{display:flex;gap:10px;justify-content:flex-end;margin-top:25px;flex-wrap:wrap}
  .apk-sheet button{min-height:44px;min-width:84px;padding:10px 20px;border:0;border-radius:999px;background:rgba(142,142,147,.18);color:var(--apk-label);font-family:inherit;font-size:14px;font-weight:600;line-height:1.3;cursor:pointer;box-shadow:none}
  .apk-sheet button.apk-primary{background:var(--apk-tint);color:#fff}
  .apk-sheet button:disabled{opacity:.4;cursor:default}
  .apk-sheet button:active{opacity:.8}
  .apk-sheet button:focus-visible{outline:3px solid var(--apk-tint);outline-offset:3px}
  @keyframes apk-wait{to{background-position:-200% 0}}
  @media(prefers-color-scheme:light){.apk-sheet{--apk-label:var(--label,#1d1d1f);--apk-muted:var(--label-2,rgba(60,60,67,.65));background:rgba(255,255,255,.85)}}
  @media(prefers-reduced-motion:reduce){.apk-sheet progress:indeterminate{animation:none}.apk-sheet progress::-webkit-progress-value{transition:none}}
  @media(prefers-contrast:more){.apk-sheet{background:#1c1c1e;color:#f5f5f7;--apk-muted:#ddd}}
  `;
  document.head.append(style);
}

/** Returns an isolated imported-library id, or null when dismissed. No download before confirmation. */
export function chooseLatestApk() {
  installStyle();
  const restore = document.activeElement;
  return new Promise(resolve => {
    const dialog = document.createElement("dialog");
    dialog.className = "apk-sheet";
    dialog.setAttribute("aria-labelledby", "apk-download-title");
    dialog.setAttribute("aria-describedby", "apk-download-message");
    dialog.innerHTML = '<h2 id="apk-download-title">最新版 APK</h2><p id="apk-download-message" role="status" aria-live="polite"></p><p class="apk-details"></p><progress aria-label="APK 下载进度" hidden></progress><p class="apk-details apk-transfer" aria-live="off" hidden></p><div class="apk-actions"><button type="button" class="apk-cancel">关闭</button><button type="button" class="apk-primary" hidden>确认下载</button></div>';
    const message = dialog.querySelector("[role=status]");
    const details = dialog.querySelector(".apk-details");
    const progress = dialog.querySelector("progress");
    const transfer = dialog.querySelector(".apk-transfer");
    const cancel = dialog.querySelector(".apk-cancel");
    const primary = dialog.querySelector(".apk-primary");
    let id, state = "checking", retry = "metadata", settled = false, dismissWhenCancelled = false;
    function finish(source = null) {
      if (settled) return;
      settled = true;
      listeners.delete(id);
      dialog.close(); dialog.remove();
      if (restore?.isConnected) restore.focus();
      resolve(source);
    }
    function request(action) {
      listeners.delete(id);
      id = ++nextId;
      listeners.set(id, update);
      retry = action;
      state = action === "metadata" ? "checking" : "starting";
      message.textContent = action === "metadata" ? "正在检查包体服务…" : "正在连接下载服务…";
      primary.hidden = true; cancel.disabled = false; cancel.textContent = "取消";
      progress.hidden = action === "metadata"; progress.removeAttribute("value"); transfer.hidden = true;
      try { send(id, action); }
      catch (error) { update({ state: "error", error: error.message }); }
    }
    function update(event) {
      state = event.state;
      if (dismissWhenCancelled && ["ready", "empty", "cancelled", "error", "busy"].includes(state)) { finish(); return; }
      if (state === "ready") {
        message.textContent = "下载后将为此项目创建独立资源库。";
        details.textContent = [event.version ? "版本 " + event.version : "接口未提供版本号", event.total ? bytes(event.total) : "大小未知", event.sha256 ? "将校验 SHA-256" : "接口未提供 SHA-256"].join(" · ");
        cancel.textContent = "取消"; primary.hidden = false; primary.textContent = "确认下载";
        progress.hidden = true;
      } else if (state === "empty") {
        message.textContent = event.message || "还没有导入包体";
        details.textContent = "服务当前没有可下载的 APK。可稍后重试，或返回导入本地包体。";
        progress.hidden = transfer.hidden = true; cancel.textContent = "返回";
        primary.hidden = false; primary.textContent = "重新检查"; retry = "metadata";
      } else if (state === "downloading") {
        message.textContent = "正在下载 APK…"; details.textContent = "完成后会校验包体并导入项目资源。";
        progress.hidden = transfer.hidden = false;
        const known = Number.isFinite(event.total) && event.total > 0;
        const received = Number.isFinite(event.received) ? Math.max(0, event.received) : 0;
        if (known) { progress.max = event.total; progress.value = received; }
        else progress.removeAttribute("value");
        transfer.textContent = bytes(received) + (known ? " / " + bytes(event.total) + " · " + Math.floor(Math.min(100, received / event.total * 100)) + "%" : " · 总量未知") + " · " + bytes(event.speed) + "/s";
        cancel.textContent = "取消下载";
      } else if (state === "importing") {
        message.textContent = event.message || "正在创建独立资源库…";
        progress.hidden = false; progress.removeAttribute("value");
        transfer.hidden = true; cancel.disabled = true; cancel.textContent = "导入中";
      } else if (state === "complete") {
        if (typeof event.source === "string" && /^[a-zA-Z0-9-]{1,40}$/.test(event.source)) finish(event.source);
        else update({ state: "error", error: "下载完成，但资源库编号无效。" });
      } else if (state === "cancelled") {
        if (dismissWhenCancelled) { finish(); return; }
        message.textContent = "下载已取消。"; details.textContent = "未完成的下载已清理，完整缓存会保留。";
        progress.hidden = transfer.hidden = true; primary.hidden = false; primary.textContent = "重试"; cancel.textContent = "关闭"; cancel.disabled = false;
      } else if (state === "error" || state === "busy") {
        message.textContent = event.error || "下载失败，请重试。";
        details.textContent = "完整缓存会保留。重试不会覆盖已有包体。";
        progress.hidden = transfer.hidden = true; primary.hidden = false; primary.textContent = "重试"; cancel.textContent = "关闭"; cancel.disabled = false;
      }
    }
    function dismiss() {
      if (state === "importing") return;
      if (["checking", "starting", "downloading"].includes(state)) {
        dismissWhenCancelled = true; cancel.disabled = true; cancel.textContent = "正在取消…";
        try { send(id, "cancel"); } catch { finish(); }
      } else finish();
    }
    primary.onclick = () => request(state === "ready" ? "start" : retry);
    cancel.onclick = dismiss;
    dialog.addEventListener("cancel", event => { event.preventDefault(); dismiss(); });
    dialog.addEventListener("keydown", event => {
      if (event.key !== "Tab") return;
      const controls = [...dialog.querySelectorAll("button:not([disabled]):not([hidden])")];
      const first = controls[0], last = controls.at(-1);
      if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last?.focus(); }
      else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first?.focus(); }
    });
    document.body.append(dialog); dialog.showModal(); cancel.focus(); request("metadata");
  });
}
