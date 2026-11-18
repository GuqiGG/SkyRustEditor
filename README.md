# Skyforge · Sky Rust Editor

<p align="center">
  <img src="docs/images/editor.jpg" alt="Editor UI: Starlight Gallery · City" width="100%">
</p>

<p align="center">
  <strong>A community map editor / viewer for Sky: Children of the Light.</strong><br>
  Rust → WebAssembly + WebGL2, rendered with the game's own official shaders.
</p>

<p align="center">
  <a href="./README.md">🇺🇸 English</a> &nbsp;·&nbsp;
  <a href="./README_CN.md">🇨🇳 简体中文</a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-wasm32-B7410E?style=flat-square&logo=rust" alt="Rust">
  <img src="https://img.shields.io/badge/WebGL2-official%20shaders-5586A4?style=flat-square" alt="WebGL2">
  <img src="https://img.shields.io/badge/License-Custom%20Non--Commercial-C9A227?style=flat-square" alt="License">
  <img src="https://img.shields.io/badge/Status-In%20Development-8A8A8A?style=flat-square" alt="Status">
</p>

---

## ✦ What it is

Skyforge reads the Sky: Children of the Light installation on your machine and renders any level of the game, aiming to look **exactly like the game**.

- **Shading comes 100% from the official shaders.** The game's own `.spv` files are machine-translated to WebGL2 GLSL and run as-is; no hand-written look-alike shaders.
- **CPU-side logic is ported from the game binary.** Baked lighting, environment blending, atmosphere and animation data follow the game's implementation, with source addresses noted in the code.
- **The game directory is read-only.** The repository and releases contain no game assets, and nothing talks to the network or game servers.

## ✦ Screenshots

| | |
|---|---|
| ![Butterfly Fields](docs/images/prairie.jpg) | ![Village of Dreams](docs/images/sunset-village.jpg) |
| Butterfly Fields: official terrain, grass & flowers, volumetric clouds | Village of Dreams: snow, ice (MeshIceRefraction), map markers |
| ![Daylight Prairie cloud sea](docs/images/prairie-village.jpg) | ![OrbitEnd](docs/images/orbit.jpg) |
| Daylight Prairie: official volumetric clouds and atmosphere | OrbitEnd: blended layer and UV-scrolling effects |

> Screenshots are from a development build; brightness and fog in some scenes are still being tuned — see [current status](docs/STATUS.md).

## ✦ What works

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>🌄 Official rendering</h3>
      Terrain, sky & atmospheric scattering, volumetric clouds + fog composite, ocean, official model materials, blended layer, ice, grass & flowers, glowing shoreline foam, bloom, auto exposure, simple fog.
    </td>
    <td width="50%" valign="top">
      <h3>🦴 Animation</h3>
      Embedded skeletal animation (321/321 clips byte-aligned) and BIN object motion (rotation, rail movement).
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>🗺️ 116 levels</h3>
      Grouped by realm and collapsible; Chinese names read from the game's string table; search in either language; one-click switching.
    </td>
    <td width="50%" valign="top">
      <h3>📍 Map markers</h3>
      Save points, portals, shrines, spirits, NPCs, interactables; per-kind toggles; coordinates on hover; left-click a portal to travel.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>🎥 Free camera</h3>
      WASD / QE fly, right-drag to look, wheel to dolly, F to focus. Position and heading in the status bar; the URL tracks <code>?level=&amp;cam=</code> so a copied link reopens the same view.
    </td>
    <td width="50%" valign="top">
      <h3>🧩 Layers</h3>
      Toggle terrain, cloud sea, opaque / blended models, decals, event objects, grass and more.
    </td>
  </tr>
</table>

## ✦ Not done yet

Full list in [docs/STATUS.md](docs/STATUS.md). Main items:

- Lit surfaces too bright in some scenes (Pearl Island at night, some houses)
- Temporal anti-aliasing (fine jaggies where clouds meet geometry)
- Moon, lighthouse beacons, official foliage shading, local water / underwater
- Performance (CPU-heavy on levels with many draw calls)
- Editing: selection, transform, terrain sculpting, keyframes, export

## ✦ Running

Requires Rust (with the `wasm32-unknown-unknown` target), `wasm-bindgen-cli`, Python 3, and a local Steam install of Sky.

```bash
bash scripts/build.sh
python scripts/dev.py --assets "<game root>" --port 8137
```

Open `http://localhost:8137/?dev=1&level=Dawn`.

**Desktop build** (single exe; finds the game in your Steam libraries):

```bash
bash scripts/build_exe.sh
```

Output: `dist/SkyEditor.exe`.

| Action | Keys |
|---|---|
| Move / up-down | `W A S D` / `Q E` (hold Shift for speed) |
| Look | Right-drag |
| Dolly | Mouse wheel |
| Focus selection | `F` |
| Hide UI | `F1` |

## ✦ Layout

```
crates/
  sky-spirv     official .spv → GLSL ES 3.00 machine translation
  sky-formats   game formats (.mesh / Objects.level.bin / BstBaked.meshes / .ktx …)
  sky-render    WebGL2 renderer: official terrain / sky / clouds & fog / models / ocean / grass / bloom
  sky-editor    wasm entry: UI, viewport, workers
  sky-desktop   desktop shell (wry / WebView2)
  sky-assets    asset directory detection and indexing
  sky-tools     local CLI: format dumps, reverse-engineering helpers
data/semantics.json   engine-bound parameters (reverse-engineered)
web/                  page and styles
docs/                 developer docs (Chinese)
```

Developer docs (Chinese): [Development](docs/DEVELOPMENT.md) · [Status](docs/STATUS.md) · [Architecture](docs/ARCHITECTURE.md) · [Formats](docs/FORMATS.md) · [Changelog](docs/PROGRESS.md)

## ✦ Disclaimer

This is a community project, not affiliated with or endorsed by thatgamecompany. Sky: Children of the Light and related names and assets belong to their respective owners. The repository contains no game assets; at runtime it only reads the game files already installed on your machine.

## ✦ License

[Custom Non-Commercial License](LICENSE): free for personal, educational, research and other non-commercial use, modification and distribution; commercial use requires prior written permission.
