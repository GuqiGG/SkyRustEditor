# 开发说明

光遇（Sky: Children of the Light）地图编辑器：Rust → wasm + WebGL2，画面 100% 来自游戏自带的官方着色器（`.spv` 机器翻译），桌面版是一个单文件 exe（wry / WebView2）。

## 先读哪份文档

| 文档 | 内容 |
|---|---|
| [STATUS.md](STATUS.md) | **现在做到哪了**：完成 / 未完成 / 已知问题 / 下一步 |
| [计划.md](../计划.md) | 愿景、铁律、要做到的能力、UI 设计规范 |
| [ARCHITECTURE.md](ARCHITECTURE.md) | crate 划分、线程模型、渲染管线 |
| [FORMATS.md](FORMATS.md) | 游戏文件格式（.mesh / .level.bin / BstBaked.meshes / .ktx …） |
| [PROGRESS.md](PROGRESS.md) | 开发日志（最新在上），每一步的细节、逆向地址、验证方法 |

## 开发记录

每完成一个实现或排查步骤，同步在 [PROGRESS.md](PROGRESS.md) 或对应专题文档记下改动、探索结论、验证结果和待确认项。

## 铁律（摘要，全文见 计划.md）

1. 游戏画面的着色**只用官方 `.spv` 机器翻译**，不手写、不手改近似着色器。
2. CPU 侧的数据和逻辑**从 Sky.exe 逆向移植**，常量注明来源地址。
3. **游戏目录只读**；仓库和发布包不放任何官方素材；不联网、不碰服务器。
4. 深色 UI、零渐变、只有按钮有边框。

## 运行

```bash
bash scripts/build.sh
```

```bash
python scripts/dev.py --assets "<游戏根目录>" --port 8137
```

浏览器打开 `http://localhost:8137/?dev=1&level=Dawn`。

桌面 exe（自动在 Steam 库里找游戏目录）：

```bash
bash scripts/build_exe.sh
```

输出 `dist/SkyEditor.exe`。如果 exe 正开着，先关掉或另存为别的名字。

Windows 加固发布使用 `scripts/build_hardened.ps1`。它需要 Rust、wasm-bindgen、Node.js 24 和 npm，在临时目录使用 BLA 3.5.1 的 `maximum` 档处理 WASM 和 Windows EXE。脚本检查 WASM 的原有导入、导出和模块可编译性，候选产物位于 `target/release-hardened/SkyEditor.exe`。通过桌面启动和固定机位回归后，再将候选产物复制到 `dist/SkyEditor.exe`。需要 Authenticode 签名时，应在 BLA 处理完成后签名。

调试参数：`?level=<关卡>`、`?cam=x,y,z,yaw,pitch`、`?ae=0`（关自动曝光）、`?probe=1`、`?fogdbg=N`（着色器中间量探针）、`?om=`。

## 目录

```
crates/
  sky-core      基础：错误、路径、读取器
  sky-formats   游戏格式解析
  sky-spirv     官方 .spv → GLSL ES 3.00 转译
  sky-assets    资源目录识别与索引
  sky-render    WebGL2 渲染：官方地形/天空/云雾/模型/海面/泡沫/草花/泛光
  sky-scene     场景模型（预留）
  sky-editor    wasm 入口：UI、视口、Worker
  sky-desktop   桌面壳（wry），只读地提供游戏资源
  sky-tools     本机 CLI：格式转储、逆向辅助
data/semantics.json   引擎在代码里绑定、数据文件里没写的参数（逆向所得）
web/                  页面、样式、i18n
scripts/              构建与开发服务器
docs/                 文档
dist/                 构建产物（SkyEditor.exe、源码包）；dist/archive 是旧备份
```
