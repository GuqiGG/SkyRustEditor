# Skyforge · Sky Rust Editor

<p align="center">
  <img src="docs/images/editor.jpg" alt="编辑器界面：星空画廊·城市" width="100%">
</p>

<p align="center">
  <strong>一个面向《光·遇》（Sky: Children of the Light）的社区地图编辑器 / 查看器。</strong><br>
  Rust → WebAssembly + WebGL2，画面直接使用游戏自带的官方着色器。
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

## ✦ 这是什么

Skyforge 读取你电脑上已安装的《光·遇》游戏目录，把任意一张地图完整地渲染出来，目标是**和游戏里一模一样**。

- **画面 100% 来自官方着色器**：游戏自带的 `.spv` 被机器翻译成 WebGL2 的 GLSL 后直接运行，不手写近似着色器。
- **CPU 端逻辑从游戏程序逆向移植**：烘焙光、环境混合、大气、动画等数据处理都对照游戏实现，代码里注明了来源地址。
- **游戏目录只读**：仓库和发布包里不包含任何官方素材，不联网，不连接游戏服务器。

## ✦ 截图

| | |
|---|---|
| ![蝴蝶原野](docs/images/prairie.jpg) | ![圆梦村](docs/images/sunset-village.jpg) |
| 蝴蝶原野：官方地形、草与花、体积云 | 圆梦村：雪、冰（MeshIceRefraction）、地图标签 |
| ![云野村庄云海](docs/images/prairie-village.jpg) | ![OrbitEnd](docs/images/orbit.jpg) |
| 云野：官方体积云与大气 | OrbitEnd：半透明层与 UV 滚动特效 |

> 截图来自开发中的版本，部分场景的亮度和雾效还在调整中，详见 [当前状态](docs/STATUS.md)。

## ✦ 已经能做的

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>🌄 官方渲染</h3>
      地形、天空与大气散射、体积云 + 雾合成、海面、模型官方材质、半透明层、冰、草与花、岸边发光泡沫、泛光、自动曝光、简易雾。
    </td>
    <td width="50%" valign="top">
      <h3>🦴 动画</h3>
      模型内嵌骨骼动画（321/321 段字节对齐）、BIN 物件动态（旋转、沿轨道移动）。
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>🗺️ 117 张地图</h3>
      按区域分组、可折叠，中文名直接读取游戏字符串表；中英文搜索；一键切换。
    </td>
    <td width="50%" valign="top">
      <h3>📍 地图标签</h3>
      存档点、传送、神龛、先祖、NPC、互动；分类开关；悬停显示坐标；左键点传送标签直接跳到目标地图。
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>🎥 自由镜头</h3>
      WASD / QE 飞行，右键环视，滚轮推拉，F 聚焦。右下角显示坐标与朝向，地址栏同步 <code>?level=&amp;cam=</code>，复制链接即可回到同一视角。
    </td>
    <td width="50%" valign="top">
      <h3>🧩 图层</h3>
      地形、云海、不透明 / 半透明模型、贴花、活动物件、草花等分层显示与隐藏。
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>🌼 草与花（PC 版 FlowerBarn）</h3>
      FlowerPatch 分布、每帧生长预算、距离 LOD（草 60 米 / 花 500 米）和点精灵大小都对照 PC 版 <code>Sky.exe</code>；笔刷种的草就是原生 FlowerPatch，编辑器所见即游戏所得。
    </td>
    <td width="50%" valign="top">
      <h3>🦋 生物</h3>
      蝴蝶（SpawnMotes、游走转向、官方 MoteAnim）与冥龙（沿轨道巡逻、警觉、追击、俯冲攻击、冷却、眼睛变色、地面探照光圈，官方 Mesh 材质）。
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>✏️ 编辑与导出</h3>
      放置物件、传送门、空气墙、点光源；草 / 花 / 地面笔刷；地形形状；关键帧动画；材质编辑；模型导入。可写回本机游戏（Steam / APK），带备份与安全检查。
    </td>
    <td width="50%" valign="top">
      <h3>👕 光崽衣柜</h3>
      官方 Avatar 着色器的服装查看器，原版动作栏（站姿 / 动作、1–4 级、长按），可拖动打光与天空盒。动作栏图标从本机游戏解码；服装缩略图属于官方美术，不包含在本仓库和发布包里。
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>⚡ 性能</h3>
      官方 LOD 字段、逐实例视锥 / 屏幕尺寸剔除、GL 状态缓存、自适应分辨率、不限帧率。
    </td>
    <td width="50%" valign="top">
      <h3>🎬 镜头工具</h3>
      第一人称“真实模式”行走、运镜轨道、真实子帧动态模糊、视频导出。
    </td>
  </tr>
</table>

## ✦ 还没做完的

完整清单见 [docs/STATUS.md](docs/STATUS.md)，主要有：

- 部分场景受光表面偏亮（珍珠岛夜景、个别房屋）
- 时间抗锯齿（云与物体交界有细小锯齿）
- 月亮、灯塔信标、局部水体 / 水下
- 草花阴影（FlowerShadow）、水模拟对草的推开
- 生物：鸟群、螃蟹、鱼；冥龙的音效 / 粒子 / 命中特效；蝴蝶的携带与灯塔
- 衣柜：动作道具与粒子、眼睛发光

## ✦ 运行

需要：Rust（`wasm32-unknown-unknown` 目标）、`wasm-bindgen-cli`、Python 3，以及本机安装的《光·遇》Steam 版。

```bash
bash scripts/build.sh
python scripts/dev.py --assets "<游戏根目录>" --port 8137
```

浏览器打开 `http://localhost:8137/?dev=1&level=Dawn`。

**桌面版**（单文件 exe，自动在 Steam 库中寻找游戏目录）：

```bash
bash scripts/build_exe.sh
```

产物在 `dist/SkyEditor.exe`。

| 操作 | 按键 |
|---|---|
| 移动 / 升降 | `W A S D` / `Q E`（按住 Shift 加速） |
| 环视 | 右键拖动 |
| 推拉 | 滚轮 |
| 聚焦选中物体 | `F` |
| 隐藏界面 | `F1` |

## ✦ 项目结构

```
crates/
  sky-spirv     官方 .spv → GLSL ES 3.00 机器翻译
  sky-formats   游戏格式解析（.mesh / Objects.level.bin / BstBaked.meshes / .ktx …）
  sky-render    WebGL2 渲染：官方地形 / 天空 / 云雾 / 模型 / 海面 / 草花 / 泛光
  sky-editor    wasm 入口：界面、视口、Worker
  sky-desktop   桌面壳（wry / WebView2）
  sky-assets    资源目录识别与索引
  sky-tools     本机命令行：格式转储、逆向辅助
data/semantics.json   引擎在代码里绑定的参数（逆向所得）
web/                  页面与样式
docs/                 开发文档
```

开发者文档：[开发说明](docs/DEVELOPMENT.md) · [当前状态](docs/STATUS.md) · [架构](docs/ARCHITECTURE.md) · [文件格式](docs/FORMATS.md) · [开发日志](docs/PROGRESS.md) · [计划](计划.md)

## ✦ 致谢

草与花（FlowerBarn）、蝴蝶、冥龙的逻辑最初移植自 **县小威（XianXiaoWei）** 的
[Sky_Map_Editor_0318](https://github.com/XianXiaoWei/Sky_Map_Editor_0318)，已获作者许可；
之后又对照 PC 版 `Sky.exe` 重新核对和改写。原项目许可见
[licenses/Sky_Map_Editor_0318-LICENSE.md](licenses/Sky_Map_Editor_0318-LICENSE.md)，移植文件的文件头保留了署名。

## ✦ 声明

本项目为社区作品，与 thatgamecompany 无关，也未获其认可。《光·遇》及相关名称、素材的权利归各自所有者。仓库不包含任何游戏素材，运行时只读取你本机已安装的游戏文件。

## ✦ 许可

[Custom Non-Commercial License](LICENSE)：允许个人、教育、研究等非商业用途的使用、修改与分发；未经书面许可禁止商业使用。
