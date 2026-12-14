# 桌面编辑器原版背景音乐

Windows 桌面编辑器打开 Steam 地图时自动播放对应的原版音乐。顶部提供暂停、静音和音量滑杆。三项偏好记在编辑器本地，切换地图时继续使用。关闭窗口或离开编辑器时停止播放并释放音频设备。

桌面端从地图的 `Objects.level.bin` 读取 `PlayMusic` 对象，优先选择标记自动播放的后台事件，其次选择代表性地图曲目。事件 GUID 取自 Steam 安装内的 `MasterBankGold.strings.bank` 文本索引，匹配原版音乐 bank，再交给同一 Steam 安装的 FMOD Studio 播放。已验证 FMOD 2.02.22。安装文件全程只读，音频和 FMOD DLL 都不随编辑器分发。

这是编辑器的场景音乐预览。它不执行原游戏的剧情、地点或联机触发逻辑。遇境 CandleSpace 缺少非空的自动播放后台事件，因此使用同一游戏内 Nintendo 遇境变体的原版 `nincandlespace`。没有可用事件的地图维持安静，缺少音乐库或音频设备时会显示状态与错误提示。浏览器访问、旧手机包项目和单机试玩版没有接入此播放路径。

在装有 Steam 版光遇且可正常输出音频的 Windows 机器上运行：

```powershell
cargo test -p sky-desktop --offline music::tests
cargo test -p sky-desktop --offline installed_steam_music -- --ignored --nocapture
```

真实输出测试通过 FMOD 主混音 DSP 测量信号。当前 Steam 安装中遇境峰值约 0.171，静音和暂停均为 0，切换到雨林的 `explore3` 后峰值约 0.036。测试也检查事件进入 FMOD PLAYING 状态，以及退出场景时释放系统。
