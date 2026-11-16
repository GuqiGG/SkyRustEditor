// Worker bootstrap: same wasm module, worker entry point.
import init, { worker_start } from "./pkg/sky_editor.js";

const early = [];
self.onmessage = (e) => early.push(e);
await init();
worker_start();
// Replay messages that arrived while wasm was loading.
for (const e of early) self.onmessage(e);
