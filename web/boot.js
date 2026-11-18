// Loads the wasm module and hands control to Rust. All logic lives in Rust.
import init, { main_start, cam_get, cam_set, level_name, clock_now, clock_fix, cam_fov_get, cam_fov_set } from "./pkg/sky_editor.js";

try {
  await init();
  main_start();
  // Camera bridge for the keyframe timeline (camtrack.js).
  window.skyCam = { get: () => Array.from(cam_get()), set: (x, y, z, yaw, pitch, roll) => cam_set(x, y, z, yaw, pitch, roll || 0), level: () => level_name(), clockNow: () => clock_now(), clockFix: (t) => clock_fix(t), fov: () => cam_fov_get(), setFov: (d) => cam_fov_set(d) };
  window.dispatchEvent(new Event("skycam-ready"));
} catch (e) {
  document.body.textContent = "无法启动编辑器：" + (e && e.message ? e.message : e);
  console.error(e);
}
