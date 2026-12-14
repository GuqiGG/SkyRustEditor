# Sky Editor desktop browser access

Start `SkyEditor.exe` and let it find the game or select its assets directory. While the desktop window is open, visit **[http://localhost:8137/?dev=1](http://localhost:8137/?dev=1)** in your browser. The editor and its read-only game assets are served on IPv4 loopback. Use [http://127.0.0.1:8137/?dev=1](http://127.0.0.1:8137/?dev=1) if your browser cannot resolve `localhost`.

Closing the desktop window stops the server. If port 8137 is already in use (for example, by the development server), Sky Editor shows a warning and opens the desktop window. Free the port and restart Sky Editor to enable browser access.

## 旧版关卡导入

在桌面窗口的地图列表中使用「导入旧版 APK / IPA / ZIP」。Windows x64 单文件发布版内嵌 Python 和 Node.js，导入时临时解压，并在结束后清理。导入无需联网、安装运行时或修改 PATH。转换结果储存在 `%LOCALAPPDATA%/SkyEditor/imports`，导入完成后可在地图列表中选择资源库。浏览器可通过本地服务打开已导入的资源库。

通过 `scripts/build_hardened.ps1` 构建发布版时会校验并嵌入这两个官方运行时及其许可证。未指定运行时压缩包的普通 Cargo 开发构建不提供桌面导入。

转换器读取 `Objects.level.bin` 和 `BstBaked.meshes`，将支持的旧版 LVL0 转换为编辑器使用的 0x3D，保留烘焙顶点光照数据。旧包的模型和贴图优先，缺项可回退到本机安装资源。旧版云层距离场的转换有近似。
