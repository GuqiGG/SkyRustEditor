(() => {
  const byId = (id) => document.getElementById(id);
  const saveState = byId("edit-save-state");
  const operation = byId("edit-operation");
  const operationMessage = byId("edit-operation-message");
  const operationClose = byId("edit-operation-close");
  const progressBar = byId("edit-operation-progress");
  const toast = byId("edit-toast");
  const status = byId("edit-toast-status");
  const alert = byId("edit-toast-error");
  const toastClose = byId("edit-toast-close");
  let toastTimer;
  let operationBusy = false;

  function clearToast() {
    clearTimeout(toastTimer);
    toast.classList.remove("visible");
    status.textContent = "";
    alert.textContent = "";
  }

  toastClose.addEventListener("click", clearToast);
  toastClose.addEventListener("focus", () => clearTimeout(toastTimer));
  operationClose.addEventListener("click", () => { operation.hidden = true; });

  // Progress is a real percentage (0–100), or null/omitted when the total is unknown.
  window.skyEditFeedback = ({ message, kind = "info", progress, busy, saved } = {}) => {
    if (typeof message !== "string" || !message.trim()) return;

    const saveEvent = typeof saved === "boolean" || kind === "saving" || kind === "saved";
    if (saveEvent) {
      saveState.dataset.state = kind === "saving" ? "saving" : saved === false ? "error" : "saved";
      saveState.textContent = message;
      if (kind === "saving") return;
    }

    const running = busy === true || (busy !== false && kind === "progress");
    if (!saveEvent && (running || (operationBusy && busy === false))) {
      operationBusy = running;
      operation.hidden = false;
      operationMessage.textContent = message;
      operationClose.hidden = running;
      progressBar.hidden = !running;
      if (running && Number.isFinite(progress)) progressBar.value = Math.max(0, Math.min(progressBar.max, progress));
      else progressBar.removeAttribute("value");
      if (running) return;
    }

    const failure = kind === "error" || saved === false;
    clearToast();
    toast.dataset.kind = failure ? "error" : kind === "success" || kind === "saved" ? "success" : "info";
    toast.classList.add("visible");
    (failure ? alert : status).textContent = message;
    if (!failure) toastTimer = setTimeout(clearToast, 4500);
  };
})();
