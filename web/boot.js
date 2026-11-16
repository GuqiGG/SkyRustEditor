// Loads the wasm module and hands control to Rust. All logic lives in Rust.
import init, { main_start } from "./pkg/sky_editor.js";

try {
  await init();
  main_start();
} catch (e) {
  document.body.textContent = "无法启动编辑器：" + (e && e.message ? e.message : e);
  console.error(e);
}
