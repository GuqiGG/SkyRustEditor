# 开发日志

> 按时间倒序（最新在最上面）。**当前状态请先看 [STATUS.md](STATUS.md)**；这里是每一步的过程、逆向地址和验证方法，供追溯。
> 新的一节加在本说明下面，标题格式 `# 日期 时间 主题`。

## 目录（最近）

- 2026-11-18 18:45 相机 FOV 滑块
- 2026-11-18 18:30 exe 图标：左上角星标
- 2026-11-18 18:10 Q/E 改为倾斜镜头 + 逐帧导出（修 60fps 卡顿）
- 2026-11-18 16:00 沿轨道转向的物件倒着走：模型朝向是 −Z（已修）
- 2026-11-18 15:30 泛光按游戏重写 + 地形材质参数
- 2026-11-18 14:40 暴风眼等地图大量模型无材质：地形材质模型（已修）
- 2026-11-18 14:10 遇境时间变化 + 渲染倍率 + 性能
- 2026-11-18 13:20 受光表面发白的根因：u_pointLight 少除 1000（已修）
- 2026-11-18 12:50 状态栏摄像机读数 + 地址栏同步视角
- 2026-11-18 12:20 简易雾 cheapFog（墓土发白的原因）
- 2026-11-18 01:30 AO 调查 + 小农舍发白（未解决）
- 2026-11-18 00:50 抗锯齿逆向（TemporalAa，未接入）+ IDA 直连
- 2026-11-18 00:30 泛光 + 冰/雪材质（从朋友版 rar-fix 单独移植）+ 冰湖变黄修复
- 2026-11-17 23:45 草花开关
- 2026-11-17 23:30 只合入朋友版（SkyEditor-rar-fix）的草与花
- 2026-11-17 14:40 性能排查（用户反馈：GPU 只跑 10%，fps 低；未修）
- 2026-11-17 14:30 地图中文名补全 + 「中文」开关
- 2026-11-17 14:05 交接前界面整理：地图中文名、分区折叠、标签开关、左键传送
- 2026-11-17 11:30 交接总览
- 2026-11-17 11:10 SandSh 光照项探针（工具已加，结论未出）
- 2026-11-17 10:55 珍珠岛：岛比雾亮约 10 倍
- 2026-11-17 10:35 探针改用 abs()，但读数在两次运行间不一致
- 2026-11-17 10:20 FogUpsampleHalf 天空项实测
- 2026-11-17 09:50 EnvNode 缺省 tint
- 2026-11-17 09:40 u_averageSkyColor 的移植是对的（排除项）
- 2026-11-17 09:20 天空像素不走 FogUpsample 大气项
- 2026-11-17 09:00 FogUpsample 天空项逐项探针（进行中）
- 2026-11-17 08:30 夜景亮度实测（`?probe=1`）
- 2026-11-17 08:00 太阳色 / 大气太阳色的来源（逆向进行中）
- 2026-11-17 07:40 夜景过亮的根因定位
- 2026-11-17 07:10 岸边发光泡沫 OceanFoamLine 已实现
- 2026-11-17 06:40 IDA / rea 连接方式
- 2026-11-17 06:10 MCP 重连 + 岸边发光泡沫 OceanFoamLine 逆向（进行中）
- 2026-11-17 05:40 总览：已解析 / 已实现 / 未完成
- 2026-11-17 05:20 自动曝光改为官方 LumFeedback 算法
- 2026-11-17 04:50 珍珠岛泛白 + 植物黑影
- 2026-11-17 04:20 骨骼动画：f32 位移变体，全部 321 段动画字节对齐
- 2026-11-17 04:00 骨骼动画"面条"修复：位移量化盒
- 2026-11-17 03:30 骨骼动画抽搐修复：缩放关键帧
- 2026-11-17 03:00 骨骼动画（模型内嵌骨架 + 动画）
- …… 共 58 节

---

# 2026-11-18 18:45 相机 FOV 滑块

- 顶栏新增 FOV 滑块（10°–140°，拖动实时生效，双击回 60°，localStorage `sky.fov`）；wasm `cam_fov_get/set`。
- 运镜关键帧加入第 7 通道 FOV（平滑插值，可做推拉变焦）；旧关键帧按 60° 补齐。

# 2026-11-18 18:30 exe 图标：左上角星标

- 图标沿用界面左上角的四角星（`#i-mark`），深色圆角底 + 浅色星：`crates/sky-desktop/icon/`（star.svg / sky.ico 16–256 / sky.rc）。
- build.rs 用 Windows SDK 的 rc.exe 编译 .res 并链接（找不到 SDK 时警告并跳过）；窗口/任务栏图标用 `Icon::from_resource(1)`。

# 2026-11-18 18:10 Q/E 改为倾斜镜头 + 逐帧导出（修 60fps 卡顿）

- Q / E 改为**倾斜（滚转）**镜头：绕视线方向旋转，约 45°/s（Shift ×2），Q 向左倾、E 向右倾；**R 回正**；T 仍切换「倾斜 / 升降」。`Camera` 新增 `roll`，`view()` 用绕 forward 旋转后的上方向做 look_to；右键拖动按屏幕方向换算（倾斜时向右拖仍向画面右边转）。状态栏显示「倾斜 N°」，地址栏 `?cam=` 第 6 个数为倾斜（为 0 时省略）。
- 运镜关键帧加入第 6 个通道 roll（同样 Hermite 平滑、角度展开）；旧关键帧自动补 0。
- 导出卡顿原因（ffprobe 实测用户文件）：3840×2118 实时录制只能跑约 32 fps，帧间隔 19–33 ms、最长 183 ms；而镜头按墙钟时间走，掉的帧就成了跳变。
- 新导出（WebCodecs 可用时）：**逐帧渲染**——时间轴和场景时钟（水、云、动画）每帧精确前进 1/fps，等编辑器自己的 rAF 画完这一帧再抓取，送入 H.264 `VideoEncoder`（时间戳 i/fps，2 秒一个关键帧），最后由 `camtrack.js` 里自写的极简 MP4 封装（ftyp/mdat/moov，co64）输出。渲染慢只会让导出变慢，不会掉帧。不支持 WebCodecs 时退回旧的实时录制。
- Rust 新增 `clock_now` / `clock_fix`（`viewport::FIXED_CLOCK`）固定场景时钟。
- 保存：支持「另存为」对话框时（Chrome / WebView2）先让用户选位置；否则下载到「下载」文件夹，完成提示里写明位置。
- 验证（内置浏览器）：烛光空间 2 秒、60 fps 导出 → 时长 2.0167 s（121 帧）、可解码、各时间点画面随镜头移动与倾斜变化。

# 2026-11-18 17:50 Q/E 转向（T 切换）+ 关闭文字选择

- Q / E 默认左右转动镜头（约 90°/s，Shift ×2），T 在「转向」与「升降」之间切换，localStorage `sky.qeRotate`；左下角提示同步显示当前模式。真实模式下 Q/E 同样转身。代码：`CameraCtl::qe_rotate` / `turn()`（viewport.rs），`app::toggle_qe()`。
- 关闭页面文字选择（body / .editor / 时间轴 / 导出弹窗 `user-select: none`，输入框除外），拖动视口或面板不再选中文字。

# 2026-11-18 17:30 运镜：关键帧时间轴 + 平滑插值 + 视频导出

- 入口：视口右下角、底栏上方的圆角方形磨砂按钮（相机 SVG 图标）；点开后关键帧时间轴以宽度 + 透明度动画向左展开（cubic-bezier(0.22,1,0.36,1)，420 ms），展开时左下角按键提示淡出。
- 操作：I 或 ◆＋ 在播放头处添加关键帧（同一时刻已有则覆盖），之后播放头自动后移 1 秒；点选 / 拖动菱形改时间；Delete 删除；P 或播放键播放 / 暂停（播放头已过最后一帧时从头播放）；循环开关；时长输入框（改时长会按比例拉伸关键帧）；点击 / 拖动轨道拖播放头预览。关键帧按关卡存 localStorage `sky.camtrack.<关卡>`。
- 平滑：x / y / z / 朝向 / 俯仰各自做三次 Hermite 样条，切线按时间做中心差分（关键帧处速度连续，不卡顿），首尾切线为 0（缓入缓出）；角度先展开再插值（总走短路）。
- 导出：磨砂弹窗，可选分辨率倍率 1× / 1.5× / 2×（临时切换渲染倍率）、30 / 60 fps、画质 16 / 40 / 80 Mbps；用 `canvas.captureStream` + `MediaRecorder` 实时录制（优先 MP4 / H.264，退回 WebM VP9/VP8），录制时隐藏全部界面和地图标签，进度条，可中途停止，完成后自动下载 `Sky_<关卡>_<时间>.mp4`。
- 代码：`web/camtrack.js`（界面、样条、播放、导出）；Rust 只暴露 `cam_get` / `cam_set` / `level_name`（lib.rs）和 `CameraCtl::place`；boot.js 挂到 `window.skyCam`；样式在 style.css 末尾 `.ct-*`。
- 验证：内置浏览器中展开、添加 3 个关键帧、播放、刷新后关键帧保留、导出弹窗显示正常（检测到 MP4 支持）。实际录制下载未在测试中执行。

# 2026-11-18 16:40 源码整理 + 真实模式（重力 / 碰撞行走）

- 整理：清掉全部编译警告（未用的工作区依赖 sky-scene、sky-tools 的 serde_json、两处多余 mut、clouds.rs 未读字段 lum_time / lum_samples）。
- 真实模式（`crates/sky-editor/src/walk.rs`）：顶栏「真实模式」或快捷键 G。碰撞 = 烘焙地形（不含云海块）+ 静态不透明模型（无 BIN 运动、无蒙皮），按 4 m XZ 网格分桶，射线用 Möller–Trumbore。角色半径 0.35、高 1.6、眼高 1.5；重力 20、最大下落 50 m/s；WASD 5 m/s、Shift 9 m/s、空格跳 7 m/s；可跨 0.5 m 台阶，法线 y < 0.6 的坡站不住会下滑；膝 / 腰 / 头三条射线挡墙并沿墙滑动。开启时放到镜头正下方地面，没有地面则放到关卡出生点。验证：蝴蝶原野落地后按 W 稳定前进。

# 2026-11-18 16:00 沿轨道转向的物件倒着走：模型朝向是 −Z（已修）

- 用户反馈蓝鸟戏院的鸟（CharBirdDawnAnim）倒着飞。新命令 `sky-tools birdpath <dir> <mesh> [头部骨骼名]`：逐帧算根骨骼与头部骨骼的模型空间位置。结果：该鸟的动画根骨骼只在原地上下起伏（无水平位移），在场景中的移动来自 BIN MoveObjectAlongRail；头部骨骼 M_head 在胸部 M_chest 的 −Z 方向（headdir ≈ (0, 0.25, −0.97)）。
- 原因：`sky-render/src/motion.rs` 轨道朝向把切线对到模型 +Z。修复：朝向基改为 `Mat3::from_cols(-right, up, -forward)`（绕 Y 转 180°，不镜像），前进方向对到 −Z。影响所有 orientationUpdate 开启的沿轨道物件。
- 已排除：贴图上传与模型 UV 均未翻转，UV 滚动类（BirdStripCurve 等）方向不受影响。

# 2026-11-18 15:30 泛光按游戏重写 + 地形材质的金属度 / 粗糙度 / UV 缩放

- **泛光**（`bloom.rs` 重写，取代朋友版的单级 + 自定强度）：渲染图 sub_141433AE0 的 "BloomOld"：rtBloom（½）+ rtBloomChain_1..7（¼…1/256），7 次 BloomDownOld；放大从第 6 级到第 0 级，BloomUpOld 采样下一级、以输出 alpha = u_mix 混合（SRC_ALPHA/ONE_MINUS_SRC_ALPHA）；u_mix(0) = 1，u_mix(i) = 1 − 1/(1+k+…+k^(7−i))，k = 0.75（dword_142266F74）；u_scalar = 5.5（unk_142266F58）；最大级数 7（dword_142266F54）。CompositeHDR：最终 = 泛光 × u_postParams1.xyz + 解码画面 × u_postParams1.w；sub_141445490：b = 设置+0x20 × 大气+0x22C × 0.5（dword_142266F5C）+ 大气+0x230，xyz = b × 曝光 × (2.2, 2.0, 1.8)（xmmword_141F2E6D0），w = (1 − b) × 0.25（qword_141DE64D0）× 曝光。实现：b ≈ bloomIntensity × 0.5 + bloomOverbright（设置项取 1）；CompositeHDR 的 w 乘 (1 − b)；泛光链在合成后对线性画面执行，最后用常量混合系数 xyz / w 加回（线性等价）；最终一步用 BloomUpOld 以 u_scalar = 2.7（4+2+2+1 权重 × 0.3）做单位放大。自动曝光换算 w 同步乘 (1 − b)。去掉朋友版无依据的 0.12 上限。调试：`?bloom=0.7` 强制 b。
- **地形材质参数**：sub_140F65D00 每个材质结构 +0x84 金属度、+0x88 粗糙度、+0x8C UV 缩放（由 sub_140F6E850 作为 u_matMetalness / u_matRoughness / u_matUvScale 上传）。脚本解析整张表（含 sub_140F6DAB0 + sub_140F6F6E0 的继承），写入 semantics.json 每个材质的 metalness / roughness / uvScale（35 个）。例：21 Gold 金属 1 / 粗糙 0.05；22 Glacier 粗糙 0.05；28 CliffWet 粗糙 0.25；3 号继承 20（0.1 / 0.95）。`official::material_surface()` 供地形与地形材质模型使用。条件回调（3 号 sub_140F72830：纯黑、金属 1、粗糙 1，可能是夜行的镜面路）的触发条件未逆，未套用。
- 夜行：泛光链生效（?bloom=0.7 时门与星星明显光晕）；按游戏数据 b = 0.2×0.5 = 0.1，光晕较克制。门（Portal）与镜面路仍待做。

# 2026-11-18 14:40 暴风眼等地图大量模型无材质：地形材质模型（已修）

- 现象：暴风之门（StormStart）大片岩石灰白无材质。该图 548 个 Beamo + 331 个 LevelMesh；无材质的是 `Mesh` 着色器、贴图参数全空的实例（StormBrokenGround*、StormRock*、SharpRock、RocksIStoleFromJourney…）。
- 原因：它们引用的 LevelMaterial 没勾 useCustomShader（Cliff 16 / CliffWet 28 / CliffDamaged 18 / Gold 21，shaderName 只是占位的 "Mesh"）。引擎此时按材质编号用地形材质表的着色器的 Mesh 变体（RockFaceSh → RockFaceShMesh，官方着色器，PerObject：u_model、u_matColor、u_matUvScale、u_matMetalness、u_matRoughness、u_reflected；采样器 u_topGeoTexture、u_sideGeoTexture），贴图与颜色也取地形材质表。显式写 RockFaceShMesh 的 SpRock* 也是参数为空、由材质编号补全。
- 实现：`level.rs` 中 LevelMesh `useCustomShader = 0`、Beamo 的 LevelMaterial 非自定义 → 着色器置空；worker `terrain_mesh_materials()` 把空着色器解析为 `shader_for_material(id) + "Mesh"`，并为这些实例（以及无贴图参数的 *ShMesh）注入材质参数：地形表贴图、u_matColor（`material_color`：优先关卡非自定义 LevelMaterial 的非白底色，否则表内颜色）、u_matUvScale / Metalness / Roughness（semantics perObject）。模型渲染器无需改动（按参数绑贴图、填 PerObject）。
- 验证：StormStart 原坐标岩石出现深青色岩石质感与明暗；Dawn / SunsetVillage 正常加载无报错。

# 2026-11-18 14:10 遇境时间变化 + 渲染倍率 + 性能（骨骼动画剔除、自动曝光异步读回）

- **遇境时间**：worker 已取出遇境的夜/昼/黄昏 EnvNode（BstNode_405405778 夜：sunToMoon 0.95、天色近黑；405405781 昼：太阳 45°；405405780 黄昏：太阳 0.5°、sunInt 3）。原 `set_time` 把时间写进基础环境，又被遇境自己启用的环境体积整个覆盖 → 时间无效；现在时间配置在体积混合之后覆盖。时段按关卡 OnLocalTime 触发（5:00 白天、21:00 夜晚）：0–5 夜、5–6 夜→昼、6–17 昼、17–18 昼→黄昏、18–20 黄昏、20–21 黄昏→夜、21–24 夜（1 小时过渡为推断）。图层面板「时间」滑块 + 「本地时间」（默认跟随电脑时间）；只在有时间配置的地图显示。验证：3:00 夜、12:00 昼、19:00 黄昏。
- **渲染倍率**：顶栏「渲染 50/75/100/150/200%」，画布内部分辨率 = 显示尺寸 × DPR × 倍率（上限 8192），浏览器缩放到元素大小显示（200% ≈ 2×2 超采样）。localStorage `sky.renderScale`。
- **骨骼动画**（`preview.rs animate`）：只给画面内（视锥剔除，包围盒外扩 25%）且 250 m 内的蒙皮模型重新蒙皮；按距离降频：<60 m 30 Hz、<150 m 15 Hz、其余 8 Hz（`skin_last` 记录每个网格上次蒙皮时间）。
- **自动曝光**：`measure_luminance` 改为 PIXEL_PACK_BUFFER + fenceSync 异步读回，`clientWaitSync(…, 0)` 未完成就跳过，不再每帧阻塞 CPU；换算用请求那帧的 averageLum，适应从当前值出发。
- 遇境云巢传送门（#972 Portal，name_mainstreet，portalType 12，贴图 PortalAP，默认禁用）：我们还没渲染 Portal 类对象（官方 Portal / PortalGeo 着色器，引擎在 CPU 端生成门面网格，参数 u_uCenter / u_vCenter / u_glowIntensity / u_lumScale / u_seed …），待逆向；`enable_nest_home_choice` 功能开关只决定家园传送去向，与门无关。

# 2026-11-18 13:20 受光表面发白的根因：u_pointLight 少除 1000（已修）

- MeshSh 顶点着色器：`v_light0.xyz = (light0.rgb²/light0.a) × mix(u_averageSkyColor, u_sunColor, light1.x)`，`v_light0.w = light1.w × 2^(255·light1.z − 128)`（烘焙点光源系数）；片元着色器环境项用 `v_light0.xyz + u_pointLight × v_light0.w`（PerFrame 成员 _m70 = u_pointLight）。
- 引擎 sub_141937560：`u_pointLight`（大气对象 +0x69440）= pointColor(+0x2A0) × pointIntensity(+0x2B0，× dword_1423D1A1C = 1.0) **/ 1000（dword_141DD9FF8）**。我们一直没除 1000 → 带点光源烘焙的模型/地形亮了 1000 倍：小农舍发白、珍珠岛整岛发白都是它。
- 修复：`Environment::point_light()` 除以 1000。结果：星空画廊·城市小农舍恢复棕色墙、深色屋顶和明暗；珍珠岛恢复深蓝雾夜景，灯塔光束、发光海岸线、亮灯窗户可见。
- 同时按引擎改了 `u_probeExposure` = max(averageLum × 10, 1e-4)（+0x69A24，dword_141DCC7C0 = 10、dword_141DCC560 = 1e-4），由自动曝光每次测量后发布（`official::AVERAGE_LUM`）。MeshSh 里探针项与 v_probeAmb 相乘后会抵消，对它影响不大，但对其他着色器是正确值。
- u_sunAccess（+0x699A4 / +0x699A8）：y 分量由太阳高度计算（常数 −600、1200、9e8、30000、−0.5、1.5），尚未移植。
- IDA：会话会被服务回收，`idb_open` 重新打开后用新的会话 id（scratchpad/db.txt）。get_int 浮点要用 `u32` 读再转换。

# 2026-11-18 12:50 状态栏摄像机读数 + 地址栏同步视角

- 状态栏右侧 `#stat-cam`：`X Y Z · 朝向 ° · 俯仰 °`（等宽数字）。
- 地址栏 `?level=<关卡>&cam=x,y,z,yaw,pitch` 跟随镜头（`history.replaceState`，不产生历史记录、不刷新）；复制链接即可回到同一视角。`dom::set_url_params`、`app::update_cam_hud`；web-sys 开 `History`。
- 写入规则：只在地图加载完（`?cam=` 已经应用）之后才写——否则加载前的默认镜头 (0,50,100) 会覆盖链接里的 `?cam=`（第一版就踩了这个坑）；最多每 300 ms 写一次，并保证镜头停下后补写最终位置。
- 验证（Chrome CDP）：打开带 `?cam=119.32,66.10,-84.12,3.415,-0.293` 的链接，30 秒内读数稳定在该位置；按 D 平移后地址栏与读数一致。

# 2026-11-18 12:20 简易雾 cheapFog（墓土发白的原因）

- 用户指出墓土、珍珠岛、小农舍"都白白的"，是同一类问题。墓土 EnvNode #89：`cheapFogEnabled = 1`，cheapFogNear 0 / Far 700，cheapFogTint* 很暗（约 0.003–0.005），cheapFogHeight 20，HeightDensity ≈ 0.001，LumReduction 1，exposure 0.4。我们没实现简易雾 → 没有暗雾、天空近黑 → 自动曝光放大约 70 倍（avgLum 0.0144）→ 沙子发白。
- 逆向（sub_141935860 / sub_141937560）：`u_fogDensityHeightDist` = 大气对象 +0x204（fogDensity×0.01，已对）、+0x208（fogHeight）、+0x20C（距离，默认插向 15000）；`u_cheapFog` = +0x210 近、+0x214 远、+0x218、+0x21C = 1/(远−近)；`u_cheapFog2` = +0x220 高度、+0x224 高度密度；+0x120 字节 = 简易雾开关。开关为 0 时颜色带走高斯混合分支，为 1 时走另一分支（未细读）。
- 实现：worker 解析 1 字节 `cheapFogEnabled`（SetEnvDefault 与 EnvNode）；环境混合时开关按 w≥0.5 阶跃；`Environment::cheap_fog()` / `fog_tints()`（开时颜色带用 cheapFogTint*，沿用朋友版，标为推断）；fill_frame 填 u_cheapFog / u_cheapFog2；clouds.rs 开关打开时改用官方 `FogUpsampleCheap` / `FogUpsampleCheapHalf`。
- 结果：墓土 avgLum 0.0144 → 0.108，远景和天空沉入暗绿雾。近处沙子仍偏亮。
- 开了简易雾的地图（抽查）：Dusk、DuskGraveyard、Night_GO_City、Prairie_ButterflyFields。珍珠岛没开 → 珍珠岛和小农舍（城市里仍发白）是另一个原因。
- 下一个嫌疑：semantics.json 里标 guess 的全局参数 u_lightShadowConsts (0,0,1,1)、u_sunAccess (1,1)、u_probeExposure 1，地形和模型着色器都用，猜错会让所有受光表面一起偏亮。

# 2026-11-18 01:30 AO 调查 + 小农舍发白（未解决）

- 用户对比图：星空画廊·城市（Night_GO_City）的小农舍 `S31_Farmhouse_Sm_01_Undutched`（MeshSh）在游戏里是棕色、屋檐有暗部；我们的官方路径下发白、没有明暗。
- 排除：材质与大农舍 Md_02 完全相同（u_diffuse2Tex = CharRampS27、u_diffuse1Tex = WoodBase）；UV 范围正常（新命令 `sky-tools uv`）；LOD0 烘焙光 2052 顶点 = 位置+法线焊接数，a 通道全 255（新开关 `DUMP=<名字> sky-tools meshlight`）；运行时焊接与工具一致。
- 关键现象：切到"烘焙光"视图（预览路径）时这栋房子颜色和屋檐阴影都正确 → 问题只在官方路径。
- 顺手合入朋友版的保护：逐顶点烘焙光和常数烘焙光的 light0.a 至少为 1（着色器除以它）。对这栋房子无效。
- AO 来源核对：游戏里的遮蔽 = LOD0 逐顶点烘焙光 + GEO0 地形烘焙光 + `u_averageSkyOcclusion`，三者已接。球谐探针 `u_probeSh*`（sub_141935860 登记，环境对象 +0x699AC 起）全代码段无写入 → 大概率恒 0。BstBaked 只有 GEO0 / LOD0 / METR。
- 下一步：在页面里点选该实例读出官方路径实际绑定（是否走逐顶点缓冲、着色器变体、常数光），或用 `?fogdbg` 式探针改 MeshSh 输出中间量。

# 2026-11-18 00:50 抗锯齿逆向（TemporalAa，未接入）+ IDA 直连

- **IDA 直连**：会话内 MCP 客户端记住了连接失败不会自动重连。重启服务 `D:/Apps/Python/Scripts/idalib-mcp.exe --port 8745 "C:/Users/guqig/.local/re/Sky.exe.i64"` 后，用 scratchpad 里的 `ida.mjs`（Streamable HTTP：initialize → notifications/initialized → tools/call，每个调用要带 `database=<idb_list 给出的会话 id>`）直接调用。`scan.py <start> <end> <正则> [助记符,…]` 按段扫描 insn_query。
- 云与物体交界锯齿的原因：FogUpsample 用半分辨率云深度（texelFetch ×0.5）与全分辨率物体深度逐像素比较，交界两像素一跳。CloudDepth 的 textureGatherOffset 取最远深度，我们的 gather 模拟正确；半分辨率尺寸正确；与官方一致。
- 渲染图 sub_141433AE0："Motion Gen" → "Motion Dilate" → "Antialias"（`Fxaa` 读 u_texColor，`TemporalAa` 读 u_texMotion / u_texColorNew / u_texColorAccum），两步开关 `v190+85` / `v190+84`。游戏 Pass 不支持 MSAA。
- TemporalAa.frag：本帧 + 4 邻点（u_aaCornerUvs0.xy/.zw、u_aaCornerUvs1.xy/.zw）取平均与最大值，历史按运动向量回找后夹到邻域范围，mix(本帧, 历史, 0.9)；u_cameraCut ≠ 0 时直接输出本帧。
- 字段：u_jitterFullHalf = 帧结构 +60h，Old = +70h，u_zFar +14h，u_projPlaneU +80h，u_eyePos +120h，u_view +170h，u_proj +1F0h，u_viewProj +230h；u_aaCornerUvs0/1、Weights、CenterWeight = 渲染对象 +250h/+260h/+270h/+280h（登记函数 sub_1414EFED0）。写入这些字段的代码尚未找到（直接位移扫描无结果，可能整块拷贝）。
- FogUpsampleHalf 只把 jitter 加到射线方向，CloudFluffy 不用 jitter。

# 2026-11-18 00:30 泛光 + 冰/雪材质（从朋友版 rar-fix 单独移植）+ 冰湖变黄修复

- **泛光**：`crates/sky-render/src/bloom.rs`（朋友版原样，官方 BloomDownOld → 半分辨率 → BloomUpOld 加回 HDR 场景，强度 = EnvNode `bloomIntensity`，夹到 0..0.12）。接线：`Environment::bloom_intensity()`（official.rs，未带朋友版的水下倍率）；`clouds::Rt::color` 改 pub(crate)；app 加载两个着色器、构建/释放 `App.bloom`；viewport 在官方 tonemap 之前、`renderer.terrain_view == 0` 时绘制。两个程序在圆梦村/隐士山谷/冰封湖都编译成功。
- **冰 MeshIceRefraction**：
  - target.rs `capture_color()`：不透明画面拷贝（RGBA16F），绑定给 `u_opaqueColor`。
  - models.rs：`ICE` 常量；`u_opaqueColor`、`u_attribTex/u_waterSim`(黑) 采样器映射。
  - **关键修复**：官方 ShaderDefs 里冰的分组是 `BlendedDepth`，它自己已经 mix(冰下画面, 冰光照, u_alpha)，引擎直接画进主画面并写深度。我们原先按 "Blended*" 扔进半透明层再让 FogUpsample 叠一次 → 颜色歪成橙黄。现在 viewport 里 `shader == ICE` 的批次不进半透明层，关混合、写深度直接画（在不透明拷贝之后）。冰块变回浅蓝。
- **雪模型 SnowMesh/SnowMeshSh/SnowShMesh/SnowShMeshDecal**：`models::shader_images()` 额外加载 Noise3Ch / OceanNormal / SandMask，`u_normalTex/u_normalTex2/u_grassMaskTexture` 映射，PerObject 设 `u_matColor=1`、`u_matUvScale=1`。测试的几张霞谷图里没出现这些着色器，尚未看到实际效果。
- **冰湖（地形材质 22 Glacier）变黄**：不是冰模型，是地形。data/semantics.json 22 号的默认色由推断的 HSV(0.61 弧度,1,0.7) 得到橙色 (0.456,0.139,0)；关卡 LevelMaterial「Glacier」baseColor 是纯白，但 `material_color` 把纯白当作"未设置"退回表里的橙色。按朋友版改为白色 (1,1,1)。圆梦村湖面不再发黄（现在偏白/淡紫，和雪同色调，还没有游戏里那么蓝——可能缺冰面专用的反射/探针，待查）。
- 工具：sky-tools `params <dir> <Level> <着色器名>`（按着色器列出实例参数）、`mats <dir> <Level>`（列关卡材质）。
- 未合入（朋友版）：update_sky_probe 天空探针（依赖他的 water.rs），冰仍用灰色固定 cube。

---

# 2026-11-17 23:45 草花开关

- 图层面板标签开关后面加「草花」（`#btn-grass`，绿色点），关掉后不画草与花；状态存 localStorage `sky.grass`（"0" = 关），默认开。
- 代码：`App.show_vegetation`（app.rs，初始读 localStorage；wire_editor 里接点击）；viewport.rs opaque_ready 里 `use_official && *show_vegetation` 才调用 `Vegetation::draw`。
- 验证：Chrome 黎明之环 开/关截图对比，草叶消失/出现。

---

# 2026-11-17 23:30 只合入朋友版（SkyEditor-rar-fix）的草与花

- 第一次整包合并（水体/雾/泛光/水下/便携版/安卓等全部进来）后用户反馈「一堆问题」，**已整体回退**到合并前（备份 dist/premerge-rarfix/src.tar），**只移植草与花**。
- 新文件（来自朋友版，原样）：`crates/sky-render/src/vegetation.rs`（官方 GrassBlade / Flower 程序绘制，按 24 m 瓦片视锥剔除，草 55 m、花 110 m 内绘制，风纹理 Noise2Ch + BIN 风区滚动）、`crates/sky-editor/src/vegetation.rs`（worker 端：按烘焙地形的草材质权重撒草根，FlowerPatch 体积投影到地面，含烘焙光）。
- 接线：payload `vegetation: VegetationData`（+ VegetationTile / WindRegion）；worker `crate::vegetation::scatter(&tg, &terrain, &level::materials(&tg))`；app 加载 required_shaders + Noise2Ch、构建/释放 `Vegetation`；viewport 在 opaque_ready 回调开头（深度拷贝之前）画草，画完恢复原深度函数；`official::material_color` 改为 pub。
- 没有合入：水体 water.rs、水下、fog.rs/fog_volume.rs、bloom、环境体积新混合规则、tonemap 曝光、ice 折射、雪材质、MeshFoliage 改官方路径、sky-portable、android、移动端界面。若以后要，逐个单独合并、单独验证。
- 验证：Chrome 下 黎明之环 草叶可见，107 fps；地图中文名/折叠/标签开关/泡沫线均保留。

---

# 2026-11-17 14:40 性能排查（用户反馈：GPU 只跑 10%，fps 低；未修）

- **确认有 GPU 加速**：exe 的 WebView2 和独立 Chrome 都是 `ANGLE (NVIDIA GeForce RTX 5070, D3D11)`；gl.rs 已设 powerPreference=high-performance。
- **独立 Chrome 实测**（1600×900，DPR 1.25，`--disable-renderer-backgrounding` 等）：Dawn 139 fps（CPU 7.9 ms、194 次绘制）、Dusk_PearlIsland 99 fps（CPU 9.7 ms、918 次绘制）、Prairie_Village 147 fps、OrbitEnd 210 fps、MainStreet **51 fps（CPU 19.1 ms、1308 次绘制、105 万三角形）**。→ 瓶颈是 **CPU 侧**，GPU 利用率低是正常现象（GPU 在等 CPU）。
- exe 里加载地图后的 fps 还没测完（用户中断交接）。测法：复制 exe 到别名（避免与已打开的 exe 共用 WebView2 数据目录冲突），`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9223` 启动，CDP 跑 rAF 计数（脚本思路见 scratchpad fps3.mjs：Page.navigate 到 `?dev=1&level=X` 等 30 s 再数 4 s 帧）。
- **头号嫌疑与修法（按收益排序）**：
  1. `crates/sky-render/src/clouds.rs` `measure_luminance` **每帧同步 `readPixels`**（64×64 RGBA32F）→ CPU 等 GPU 整帧完成，流水线串行。改为 PIXEL_PACK_BUFFER + `fenceSync`，下一帧/几帧后 `clientWaitSync(0)` 就绪再 `getBufferSubData`；并且每 4–8 帧测一次即可（适应速率 0.08 本来就慢）。
  2. 绘制调用多（MainStreet 1308 次）：每次 draw 都重新上传 PerObject UBO、重复 bind 程序/贴图。按程序+材质排序、合并 UBO 上传（一个大 UBO + bindBufferRange）、缓存状态。
  3. CPU 蒙皮 `preview.rs skin_mesh`（250 m、30 Hz）：改 GPU 蒙皮（骨骼矩阵进 UBO/贴图）——但官方着色器不支持蒙皮，需在官方顶点着色器前做 transform feedback 预蒙皮。
  4. `update_markers` 每帧写几十个 DOM style：只在相机变化时更新。
  5. 标签/调试：`?probe=1` 会额外读回，正常使用不要开。
  6. 窗口大时体积云/雾全分辨率开销大，可加「渲染缩放」选项（0.5–1.0）。

---

# 2026-11-17 14:30 地图中文名补全 + 「中文」开关

- **问题**：14:05 版只认 `title_<关卡>_01`，116 张图只有 42 张有中文（试炼图等没有）。
- **现在 116/116 都有中文名**，查找顺序（`crates/sky-editor/src/worker.rs` 的 `level_titles(v, root, levels)`）：
  1. 游戏字符串表 `title_<关卡小写>_01` → `title_<关卡>` → `name_<关卡>` → `name_<关卡>01`（例：DayEnd = name_dayend 云野神庙、RainMid = name_rainmid 埋骨之地、Dusk_CrabField 走别名）。
  2. `TITLE_ALIASES`：关卡名与游戏 key 不同名的对照表（全部是游戏自己的 key）：Dawn_TrialsAir/Earth/Fire/Water → title_air/earth/fire/water_trial_01（风/土/火/水之试炼）、DuskOasis → title_oasis_01、Dusk_CrabField → name_duskcrabfield（暗蟹沙原）、Night_Jumble → title_jumble_01、Night_InfiniteDesert → title_infinitedesert_01、Sunset_YetiPark → title_yetipark_01、SunsetVillage_MusicShop → title_sunsetmusicshop_01、MainStreet_Soundbath → title_soundbath_01、MainStreet_StorySpace → name_portal_storyspace、Event_DaysOfMischief → title_mischief_01、Event_Personality → eventboard_name_personality、Event_DaysOfMoonlight_HugeMoon → eventboard_name_moonlight、StormEvent_VoidSpace → name_darkvoidspace、NightDesert_Planets → title_lp_planet_01、Season24Void1 → title_stormy_void_memeory_01。
  3. `TITLE_FALLBACK`：游戏字符串表里根本没有条目的内部/子场景，用编辑器自己写的描述性名字（AR 测试场景、云巢商店/咖啡厅/公寓、星空画廊各分场景、姆明谷子场景、星光净土 OrbitMid/OrbitEnd、终点场景、珍珠海等）。这些不是官方名，接手如找到官方 key 应移到 TITLE_ALIASES。
  - 解析范围：`title_*`、`name_*`、`eventboard_name_*` 三类 key，按小写 key 建表，重复 key 取第一个。
- **「中文」开关**（地图面板搜索框右边，`#btn-zh-names`，localStorage `sky.zhFirst`，默认开）：开 = 中文作为主名、英文小字灰色在后；关 = 英文（中文）。同时作用于左侧列表、选图大屏、顶栏地图名、传送标签；切换时即时重建列表和标签（`build_markers` 重新调用）。
- 相关函数（app.rs）：`zh_first()`、`level_label()`（单行显示）、`level_parts()`（主名/副名两段）。
- 验证：dev 服务器 116 行全部有副名，`noZh` 为空；开关切换后顶栏「黎明之环」↔「Dawn（黎明之环）」。

---

# 2026-11-17 14:05 交接前界面整理：地图中文名、分区折叠、标签开关、左键传送

## 这一轮做了什么（都已在浏览器 dev 服务器和 dist/SkyEditor.exe 里验证）
1. **地图显示中文名（括号里）**
   - 来源：游戏自带字符串表 `data/Strings/zh-Hans.lproj/Localizable.strings`（UTF-8，CRLF），只在运行时只读读取，不把游戏文字复制进仓库。
   - 规则：行 `"title_<关卡名小写>_01" = "<中文>";` → 关卡名 → 中文。例：`title_dusk_pearlisland_01` = 珍珠村、`title_candlespace_01` = 遇境、`title_dawn_01` = 黎明之环。只取 `_01` 后缀，同名取第一个。现有 116 张图里能匹配上 42 张；匹配不上的（如 Dusk_PearlSea、试炼图）只显示英文名，属正常。
   - 代码：
     - `crates/sky-editor/src/protocol.rs`：`ResponseBody::Index` 新增 `titles: Vec<(String, String)>`（小写关卡名, 中文）。
     - `crates/sky-editor/src/worker.rs`：`BuildIndex` 结束时调用新函数 `level_titles(&v, &root)`；候选路径依次为 ①assets 根的上一级 + `Strings/zh-Hans.lproj/Localizable.strings`（root 以 `assets` 结尾时，例如 `data/assets` → `data/Strings/...`）；②`data/Strings/...`（选的是游戏根目录时）；③`__strings/...`（桌面 exe 的只读别名）。都读不到就返回空表，界面退回只显示英文。
     - `crates/sky-desktop/src/main.rs`：`serve()` 新增 `/__assets/__strings/<文件>` → `assets 目录的上一级/Strings/<文件>`；只允许 `.strings` 结尾、禁止 `..` 和 `:`，只读。（exe 原本只暴露 assets 目录，字符串表在它旁边。）
     - `crates/sky-editor/src/app.rs`：`App.level_titles: HashMap<String,String>`；`level_title(name)`、`level_label(name)`（"Name（中文）"）。用在：左侧地图列表（英文名 + 灰色 `.zh` 括号中文 + 悬停 title 显示全名）、地图选择大屏（`render_map_list`）、顶栏当前地图名（`map-switch-name`）、传送标签文字。
     - 搜索框现在也能搜中文（`grouped_levels` 同时比对英文名、区域名、中文名）。
2. **地图列表按区域折叠**
   - 每个区域标题（通用 / 晨岛 / 云野 / 雨林 / 霞谷 / 暮土 / 禁阁 / 暴风眼）变成按钮：左边小箭头、右边地图数；当前地图所在区域的数字前有蓝点，折叠后也能看出当前图在哪。
   - 折叠状态存在 localStorage `sky.foldedRegions`（逗号分隔的区域 id，例如 `dawn`），重启保留。
   - 搜索时忽略折叠（有关键字就全部展开显示匹配项）。
   - 整个地图面板的折叠（`#maps-fold`）保持原样，仍由 web/i18n.js 存 localStorage。
3. **图层面板里的标签开关**
   - 图层面板顶部新增 6 个圆角小开关（`web/index.html` 的 `.mk-chips`，id `mk-0`…`mk-5`）：存档点 / 传送 / 神龛 / 先祖 / NPC / 互动，颜色点与视口标签图标一致；关掉时变灰。
   - 实现：给 `#markers` 加 `hide-k<n>` class，CSS `.markers.hide-kN .kN { display:none !important }`（`!important` 是因为 `update_markers` 每帧写内联 `display:flex`）。
   - 状态存 localStorage `sky.hiddenMarkers`；原来的总开关「标记」按钮（`btn-markers`）保留。
   - 支持中英切换（`data-en`）。
4. **左键传送标签直接切图**
   - `build_markers(markers, titles, levels)`：kind 1（LevelLink，label = 目标关卡名）如果索引里存在同名关卡（不区分大小写），标签加 class `go`（手型光标、悬停变蓝），`title` = 左键传送；左键点击 → `open_level(目标)`。
   - 目标不在索引里的（例如某些活动图）不加点击，只显示。
   - 注意：`build_markers` 是在 `App` 可变借用期间调用的，所以 titles/levels 作为参数传进去，不能在里面调 `app()`（否则 RefCell 重复借用 panic）。
   - 视口的拖拽是在 canvas 上 `pointerdown` + `set_pointer_capture`，标签是 canvas 之上的兄弟元素，点击不会被吞。
5. **样式（web/style.css 末尾新增一段）**：区域标题按钮、箭头旋转动画、`.zh` 灰色、`.mk-chip` 开关、`.marker.go`。无边框、无渐变，符合项目 UI 规则。

## 验证
- dev 服务器（`python scripts/dev.py --assets "D:/Steam/steamapps/common/Sky Children of the Light" --port 8137`，`?dev=1&level=Dusk_PearlIsland`）：左侧列表显示「CandleSpace（遇境）」「Dawn（黎明之环）」等；折叠晨岛后列表项 116→96、localStorage = `dawn`；点存档点开关 → `#markers` 加 `hide-k0`；点「传送 · Dusk（外堡）」标签 → 顶栏变「Dusk（外堡）」并加载该图。
- exe（`dist/SkyEditor.exe`，CDP 端口 9223）：列表 42 个中文名，经 `/__assets/__strings/` 读取成功。

## 改动文件
- crates/sky-editor/src/protocol.rs、worker.rs、app.rs；crates/sky-desktop/src/main.rs；web/index.html、web/style.css。

## 仍未完成（交接清单，按优先级；详细背景见下面 11:30 总览和 计划.md 末尾）
1. 夜景（珍珠岛）亮度：岛比雾亮约 10 倍，嫌疑 SandSh 环境项放大；下一步 probe 指定屏幕点、在雾合成前读 scene_fbo。
2. 月亮（sunToMoon）、灯塔信标、u_cheapFog、u_causticAttrib。
3. Blended 列表真实混合状态（OrbitEnd 星空卡）、u_alphaFade 运行时淡入。
4. 泡沫线贴地射线、onWaveRise。
5. MeshFoliage* 官方路径输出黑色；AO/阴影；多 part 烘焙光。
6. 动画：速度倍率/随机起始帧、群体、NPC 行为（石巨人走路）、角色 .animpack。
7. 中英切换覆盖动态文字（层名、属性面板等仍是中文）；没有中文名的地图可考虑用区域名补。

---

# 2026-11-17 11:30 交接总览

## 本会话完成
- 官方着色：地形、天空盒、体积云 + 雾合成 + Fxaa + Tonemap、海面、模型官方材质（含 Blended 半透明层 rtAlpha → FogUpsample、Decal 混合、软粒子、逐实例排序）、BlendedBackground 归半透明层、岸边发光泡沫 OceanFoamLine（逆向 sub_140DE0970/sub_140DE12B0）。
- 烘焙：LOD0 逐顶点烘焙光（焊接规则已验证）；官方 SandSh 烘焙光公式已核对。
- 骨骼动画：模型内嵌骨架 + 动画，321/321 段字节对齐（缩放/旋转/位移 u16 或 f32、1 基索引、根校正、位移 min+u·extent）。
- 自动曝光 = 官方 LumFeedback 算法；BIN 动态；环境体积混合；EnvNode 缺省 tint 用注册表默认值。
- UI：磨砂悬浮、图层/地图分开、地图折叠、中英切换（静态文字）、地图标记（悬停显示 XYZ）、细滚动条、F1。
- 工具：sky-tools anim/animlist/skin/skinstats/meshlight/params；调试 URL：?probe=1、?fogdbg=N（1–9 FogUpsample、10–14 FogUpsampleHalf、20–23 SandSh）、?ae=0、?om=、?cam=x,y,z,yaw,pitch。
- 逆向环境：ida-idalib（idalib-mcp 2.0，会话 sky）、rea（已注册，需 IDA 后端）、spirv-cross、idalib 脚本。

## 最重要的未完成：夜景（珍珠岛）亮度
- 已排除：u_averageSkyColor 移植（与 sub_14193F9C0 一致）、太阳色（+0x20 = EnvNode sunColor×sunInt，预设分支仅事件触发）、雾密度换算、天空公式（FogUpsampleHalf 实测天空≈1e-3 与沙同量级）。
- 现象：被月光照亮的岛（≈0.03）比雾色（≈0.0024）亮 ~10 倍，曝光触底（averageLum=2^−8）后岛发白、天/雾发黑；原版岛与雾亮度接近。
- 头号嫌疑：SandSh 环境项 (_1726+_1555)/(0.2·_1746+0.06) 的放大；以及 light0²/a、light1.x 的实际值。下一步：probe 改为指定屏幕点、在雾合成前读 scene_fbo。
- 其余未完成见 计划.md 末尾。

---

# 2026-11-17 11:10 SandSh 光照项探针（工具已加，结论未出）

- SandSh 最终颜色 = 太阳项 _1589（u_sunColor × _1633 × _2288 × _1706 × (1+_1505) × min(0.25·_2288+0.75,1)）+ 环境项 _1606（_1564（烘焙/点光）× (_1726+_1555)/(0.2·_1746+0.06) × …）；分母 0.06 时环境项可放大约 16 倍——是沙子偏亮的候选。
- fogdbg 模式 20–23（SandSh，替换 `o_frag0 = _2322;`，读数 = v·w/averageLum 再经雾合成）：20 (太阳项, 环境项, _1564 亮度)；21 (_1598, _1746, _2288)；22 (_1633, _1706, _1505)；23 (_1726, _1555, _2187)。问题：probe 只取中列 3 个点，很少落在沙子上，且雾合成会混入 → 读数稀疏难解读。下一步：probe 改成取屏幕指定点（URL ?px=x,y），并在 FogUpsample 之前读场景颜色（读 scene_fbo 而不是最终 HDR）。

---

# 2026-11-17 10:55 珍珠岛：岛比雾亮约 10 倍

- `?cam` 的 pitch 是生效的（-1.2 vs 1.0 截图 84% 像素不同），之前两张一样是偶然。固定 cam=-23,25,270,4.71,-0.25 后：中心像素（灯塔崖）距离 ≈ 488 m；FogUpsample 块A：雾 alpha ≈ 0.74（mode 5 第三分量 0.276/0.375），雾内散射亮度 ≈ 0.0024（场景单位），大气项 ≈ 0.0005。mode 1/9 仍读 0、与 mode 5 矛盾（变量名可能对应不同作用域），先不用它们。
- 估算：被月光（u_sunColor 0.036，亮度约 0.016）照亮的白沙 ≈ 反照率 0.8 × 0.036 × light0²/a ≈ 0.03，是雾色 0.0024 的 ~10 倍 → 即使 74% 雾，岛仍然远亮于雾，所以曝光后岛白、雾/天黑。游戏里岛与雾亮度接近。
- 待查：①地形/模型 light0²/a 与 light1.x（太阳可见度）的实际值（GEO0 烘焙光，可用探针读 SandSh 的 v_loc3/v_loc4）；②u_sunColor 进入地形着色时是否还有系数（SandSh.frag 第 811 行起用 u_sunColor）；③雾内散射里的 mix(日盘项, phase, 雾alpha) 在游戏里是否更大（月亮盘面 1/(2000·sunToMoon+200)）。

---

# 2026-11-17 10:35 探针改用 abs()，但读数在两次运行间不一致

- official.rs 调试替换改为 1/(1+abs(v))。重跑 mode 1/9 全 0、mode 8 与上次不同 → 探针取样的像素/相机在两次加载间不稳定（`?cam` 的 pitch 没生效，镜头可能随加载微动），块A 的深度结论暂不可信。下一步先修 `?cam` pitch（app.rs 设置后可能被 frame_level/start_at 覆盖），并让探针打印取样像素的世界距离再比较。

# 2026-11-17 10:20 FogUpsampleHalf 天空项实测

- 夜空颜色来自 **FogUpsampleHalf**（同一套公式，输出 ÷u_averageLum 编码后进 CloudBlur → u_cloudFog → FogUpsample）。CloudFluffy 只给云本身着色，不碰大气。
- 新 fogdbg 模式（≥10 作用于 FogUpsampleHalf，在 `_987 = _1578.x;` 前替换）：10 = 标定(输出 1)；11 = (空气深度 _1074, 雾深度 _1076, 雾alpha _1254)；12 = 大气贴图采样 _1310；13 = (大气项亮度, 内散射项亮度, 雾alpha)；14 = (距离·1e-6, μ _788, 0.4μ)。
- Dusk_PearlIsland 天空像素（标定读数 0.375 = w，即直通）：空气=雾深度 0.21，雾alpha 0.94；大气贴图 (0.040,0.067,0.108)；大气项亮度 ≈5e-4，内散射项 ≈2.5e-3 → 天空 ≈ 0.5×mix ≈ 1e-3（场景单位），与被照亮的沙地（≈1e-3~6e-3）同量级——**天空公式和输入都正常**。
- 剩下的差异：岛屿在 200–500 m 处应被雾大量遮盖（雾密度 1、fogHeight 1 时按公式雾深度 ≈ 0.00058·距离 → 500 m 约 0.28，alpha≈0.98），游戏截图里也确实一片蓝雾；我们画面里岛很清楚。FogUpsample 不透明分支（块A）探针读到雾深度 0.013–0.05，**比预期小 5–20 倍**。注意探针用 max(v,0)，负值会读成 0（向下的射线 dy<0、exp 差也为负），模式 9 的 0 读数不可信；下一步把探针改成 abs() 或加偏移，逐项核对块A：_1312（距离）、_1382 长度、_4382/_3257 的海拔替换、_3290、_3303。
- `?cam=x,y,z,yaw,pitch` 的 pitch 似乎没生效（向上/向下截图一样），待查 camera 字段。

---

# 2026-11-17 09:50 EnvNode 缺省 tint

- official.rs：每个 EnvNode 体积缺的 5 个 tint 用 SetEnvDefault 注册表默认值补齐（TINT_DEFAULTS），不再沿用关卡 base。珍珠岛 #1426 的 tintMidTop/MidMid 在数据里就是 0，所以对它没有变化（夜空中间带黑是数据本身）。

# 2026-11-17 09:40 u_averageSkyColor 的移植是对的（排除项）

- ida-idalib 会话名现在是 **sky**（idb_open C:/Users/guqig/.local/re/Sky.exe.i64，idle_ttl 36000）。上一个 worker 崩溃后留下未打包的 .id0/.id1/.nam 被占用；.id2/.til 已移到 re/stale-unpacked-1331/。
- 反编译 sub_14193F9C0（单方向天空辐射）：地球交点 → 光学深度 (atmosphereDensity, fogDensity×0.01)·(exp 差)·长度/max(|dy|,0.01)，NaN/上限 dword_141F6AC38；μ = dot(−dir, +0x69430)；Rayleigh 相位 (二次式 qword_141ED9420/141E6E3C0)；查 64 项渐变表 (+0x69A50) × **+0x69A30 (=太阳色)**；内散射 = (max(μ³−sunToMoon,0) + 3·averageSkybox(+0x69980))·**+0x20 (太阳色)**；结果 × 0.5（dword_141DCC600），w = 遮蔽。→ 全部与太阳色成正比，夜里（sunInt 0.15）本来就只有千分之几；我们 atmosphere::sky_radiance 的 0.0027 与之一致。**结论：夜景暗不是 averageSkyColor 移植错**。
- 剩下的嫌疑：①游戏怎么让这么暗的场景可见——LumFeedback 的适应速率/下限我们已对上（下限 2^−8 已触底），可能 u_bloom 输入或 exposure(1.5) 的使用位置不同；②月亮：u_sunSizeIntMoonPhase.z = sunToMoon，该 EnvNode 没有 sunToMoon 字段（默认 0）——需要查 EnvNode 缺省字段到底继承谁（SetEnvDefault 的值？还是注册表默认？）；③云层夜间光照（CloudFluffy 的 u_averageSkyColor/太阳色同样很小）。

---

# 2026-11-17 09:20 天空像素不走 FogUpsample 大气项

- FogUpsample 第 1270–1280 行：_1419 = max(天空?1:0, 1−2^(−2·(不透明距离−云距离))^…)；**_1419 ≥ 0.99（天空像素或被云完全遮住）时整段雾/大气计算跳过**，像素颜色直接来自云合成结果（_4166，rtCloud/u_cloudFog）。所以夜空颜色 = CloudFluffy 等云 pass 的输出，而云的环境光用 u_averageSkyColor（CloudFluffy 用了 8 次）。
- 我们的 u_averageSkyColor（atmosphere::ambience = 256 方向 sky_radiance 平均，移植自 sub_14193F9C0）在珍珠岛夜里 = (0.00012,0.00073,0.0027)，比 u_averageSkyboxColor (0.022,0.059,0.094) 小 35 倍；它同时是地形烘焙光公式 mix(averageSky, sunColor, light1.x) 的环境光部分。
- **下一步**：用 ida-idalib 反编译 sub_14193F9C0（以及 AmbienceRays sub_14193E270），逐项核对 atmosphere.rs::sky_radiance 在 sunInt 0.15、tintMidTop/MidMid=0 时的取值；特别是是否有月亮/夜空项（sunToMoon、moonPhase）或最低亮度。

---

# 2026-11-17 09:00 FogUpsample 天空项逐项探针（进行中）

- 新调试：URL `?fogdbg=N`（app.rs start 读入 → official::FOG_DEBUG；GlProgram::build 编译 FogUpsample 时在 `_1716 = _4425.x;` 前把输出替换成中间量 v，编码 1/(1+v)，经 CompositeHDR 解码后 = v·w）配合 `?probe=1` 读回（读数 ÷ w=0.375）。模式：1 块A (空气深度 _3164, 雾深度 _3166, 雾 alpha _3345)；2 块B 同上 (_3683,_3685,_3864)；3 块A 大气贴图采样 _3401；4 块B _3920；5 块A (大气项亮度, 内散射项亮度, 雾alpha)；6 块B 同；7 (u_atmosphereDensity, fogDensity, fogHeight)；8 (eye.y·1e-3, 海拔·1e-3, 距离·1e-6)；9 (_3254.x, 长度/dy·1e-3, exp 差)。变量名来自 13f 变体转译结果（确定性），换变体要重查。
- FogUpsample 天空颜色 = mix(大气项, 雾内散射项, 雾alpha)：大气项 = u_atmosphereSunColor × atmosphereTex(exp2((−0.4−phase)·空气深度·u_atmosphereSample·0.15)) × 空气深度 × (cos²+1) × phase × (1−2^(−5·空气深度))；内散射 = u_sunColor × (3·u_averageSkyboxColor + max(cos³−sunToMoon,0)) × mix(日盘项, phase, 雾alpha)；雾alpha = 1−2^(−20·雾深度)；phase = 0.2cos²+0.4cos+0.4。光学深度 = 密度·0.000832548/k·(2^(−k·y0) − 2^(−k·y1))·长度/max(|dy|,0.1)，k = (0.000901684, 0.000901684/fogHeight)；距离 ≥ 256000 时按地球球面取 25 km 处的海拔。
- Dusk_PearlIsland cam=-23,25,270,4.71,-0.5 实测：密度/fogHeight 都是 1（正确）；眼高 25.5；画面顶部中心像素距离约 490 m（打到云层），块A 的 exp 差项 ≈ 0、长度/dy ≈ 0 → 空气/雾深度只有 0.013（正常应为 O(1–10)）；块B 变量全 0（说明该像素走块A）。**下一步**：查 _1441（眼位置？）在块A 里的取值与 _4382/_3257 的构造，确认为什么 dy≈0、exp 差≈0；对照 u_eyePos、u_earthPosRad 我们传的值（u_earthPosRad = (0,−640000,0,640000)）。

---

# 2026-11-17 08:30 夜景亮度实测（`?probe=1`）

- 新调试开关 `?probe=1`：clouds.rs measure_luminance 每次测量时打印 averageLum、w 和 64×64 下采样中列 顶/中/底 三个像素的最终 HDR（row 0 = 底）。
- Dusk_PearlIsland cam=-23,25,270,4.71,-0.5：**averageLum 卡在 LumFeedback 下限 0.00391 (2^−8)**；最终 HDR：天空(顶) (0.0004,0.0018,0.0067)，海(中) (0.0009,0.0049,0.0177)，沙(底) (0.0048,0.0277,0.101)。换回场景值（×avg/w）：天空 ≈ 0.00007，沙 ≈ 0.001。
- 游戏截图线性亮度均值 0.064、几何均值 0.051（天空和地面亮度接近）；我们开曝光 0.318/0.026、关曝光 0.016/0.0012（天空比地面暗约 15 倍）。
- 按 FogUpsample 公式，夜里天空内散射 ≈ u_sunColor(0.036) × 3·u_averageSkyboxColor(0.094) × … ≈ 1e-2 量级，我们只有 7e-5 → **天空项小了约 100 倍**。嫌疑：①我们 CPU 生成的 u_atmosphereTex（夜里 tintMidTop/MidMid=0，中间行全黑）；②FogUpsample 里 mix(_3883 日盘项, _3856, _3864) 的 _3856/_3864 取值；③u_atmosphereSample（我们 0.183）。
- 下一步：把 FogUpsample 天空分支逐项拆开（临时把 o_frag0 换成各中间量读回，做法同 18:10 的 NaN 探针），定位哪一项比游戏小两个数量级；同时逆 AtmosphereTex 的生成（+0x79A50，sub_141937560 里写 0x69A50 渐变表的那段）。
- 本次其余改动：面板滚动条样式。

---

# 2026-11-17 08:00 太阳色 / 大气太阳色的来源（逆向进行中）

- UI：面板滚动条改成细圆角、无箭头（style.css 末尾 ::-webkit-scrollbar）。
- FogUpsample 天空/雾颜色两项：① 内散射 = u_sunColor × (3·u_averageSkyboxColor + max(dot·…−z,0)) × mix(日盘项, …)；② 大气 = u_atmosphereSunColor × u_atmosphereTex(exp2(…·u_atmosphereSample·0.15))。我们没设：u_cheapFog、u_beaconPosEnable/u_beaconColor（灯塔信标！）、u_causticAttrib。
- **u_sunColor 与 u_atmosphereSunColor 是同一个值**：sub_141935860 里 u_sunColor = 环境运行时对象 +0x20；sub_141937560 在 0x1419387ea 把 [r14+0x20] 复制到 +0x69A30（u_atmosphereSunColor）。所以两者相同是对的。
- **但 +0x20 不是 sunColor×sunInt**（我们现在的猜测，official.rs Environment::sun_color）。sub_141937560 里对 [r14+0x20] 有多次修改（atmo2/func_141937560.c）：
  - 约 476 行：[r14+20h] *= (xmmword_141F6AC10 + [r14+250h])·k − 141F6AC10 型因子（k = clamp(1−x)，与日落/月亮过渡有关），并保留 w。
  - 约 950–985 行、1234–1258 行：用 sub_1400523F0（HSV→RGB）生成颜色 var_CF0，按太阳仰角相关的权重 lerp 进 [r14+20h]（两次：一次 xmm6，一次 clamp(xmm9,0,1)）——即引擎按太阳高度给太阳色上日落/夜色调。
  - 约 1440 行：+0x69430 = −太阳方向；+0x699A8 / +0x69A40 由太阳方向 y 计算（(1−y)^5 等）。
- **下一步**：逐段读这几处的常量（141F6AC10、141DCE714、141E6F918、141DDB08C、141DDA3CC、141DDA02C、141DD9FA0、141F6ABE8 等）和 xmm6/xmm9 的来源，把 +0x20 的完整计算移植进 Environment::sun_color；再做 u_beaconPosEnable（灯塔）、月亮（u_sunSizeIntMoonPhase.z = sunToMoon，FogUpsample 里 1/(2000·z+200) 的盘面项）。

---

# 2026-11-17 07:40 夜景过亮的根因定位

- **烘焙光公式（官方 SandSh.vert，已核对，我们的输入格式正确）**：irradiance = (light0.rgb² / light0.a) × mix(u_averageSkyColor, u_sunColor, light1.x)；light1.z/w = 点光指数/尾数（exp2(255·z−128)·w）；light1.y² = 另一项（AO/遮蔽类）；light2.xyz·2.007874−1.007874 = 方向；light2.w 另存。地形亮度直接 ∝ u_averageSkyColor 与 u_sunColor。
- Dusk_PearlIsland（夜，EnvNode #1426：sunInt 0.15、exposure 1.5、tintTop (0.057,0.092,0.149)、tintBot (0,0.89,1)）实测：sunColor×int = (0.007,0.016,0.036)，averageSky = (0.00012,0.00073,0.0027)，averageSkybox = (0.022,0.059,0.094)。场景 HDR 很暗 → LumFeedback 把均值拉到中灰 → 沙地发白；而我们的天空/雾（atmosphere::sky_radiance、atmosphere_texture，CPU 移植/近似）在夜里几乎黑，相对亮度错了——原版是天空和雾保持可见的深蓝。
- **下一步**：用 IDA 逆 FogUpsample 的大气输入（u_atmosphereTex 生成、u_atmosphereSunColor、u_averageSkyColor 的 ambience 积分 sub_141935860/sub_141937560），对照引擎在低 sunInt 时的取值；以及月亮（u_sunSizeIntMoonPhase / sunToMoon）。
- 本次改动：ShaderDefs group **BlendedBackground**（LitAlphaColorBackground：GodLightTemple、StormCard 闪电/光晕等）不再归"天空"层（之前默认隐藏、且画在雾合成之前被覆盖），改走半透明层（preview.rs layer_for_group）。

---

# 2026-11-17 07:10 岸边发光泡沫 OceanFoamLine 已实现

- IDA 现在用 MCP `ida-idalib`（idalib-mcp 2.0，会话 id 用 idb_list 查，Sky.exe.i64）。
- 逆出的顶点生成（sub_140DE12B0 反汇编 0x140de161f–0x140de18c8）：
  - t = 行号/段数；P = rail 上 t 处的点（sub_140BDD910）；切线（sub_140BDDC10）；宽度 = rail 点缩放 × width（+0x10，sub_140BDD9D0）。
  - dir = normalize(−tan.z, 0, tan.x)（常量 141DDB070=(−0,−0,−1,0)、141DCE750=(0,1,0,0) + 两次 shufps 0xD2）。
  - 顶点 0：P − dir·宽度，snapToGeometry（+0x1D）时 y=0；color=(0,0,0, float(fadeEdges(+0x1C) xor 1))；uv=(t,0)。
  - 顶点 1：P，color=(0,0,0,1)（141DCE760），uv=(t,0.5)。
  - 内部 i=1..n（n=列数−2）：P + (i/n)·宽度·dir，snap 时射线从 +5 m 向下 20 m（141E3BE30、141DDA004=20）；alpha = 1 + (i/n)(a0−1)；uv.y = 0.5 + 0.5·i/n。
- 实现：sky-render/src/foam.rs（FoamLines::build/draw，48 B 顶点，官方 OceanFoamLine 程序，材质常量见上一节），sky-formats motion::rail_points，payload.foam_lines（worker 从 OceanFoamLine 收集），app 加载 OceanFoamLine 程序和 FoamLine 图片，viewport 在半透明层开始后立即画进 rtAlpha（与其他 Blended 一起由 FogUpsample 合成）。
- 未做：内部点贴地射线（现在保持岸线高度）、rail 点的宽度缩放（取 1）、onWaveRise/alwaysUpdate 动态。
- `?cam=x,y,z,yaw,pitch` 深链现在可设朝向（测试用）。
- 验证：Dusk_PearlIsland cam=-23,25,270,4.71,-0.5 岸线出现蓝色发光线（$TEMP/cdp/out/foamzoom.png）。整体仍偏亮（夜景亮度待查）。

---

# 2026-11-17 06:40 IDA / rea 连接方式

- ida-pro-mcp 已从 GitHub 升级到 **2.0.0**（D:/Apps/Python；PyPI 最新只有 1.4.0，不支持 HTTP）。无头服务：`D:/Apps/Python/Scripts/idalib-mcp.exe --port 8745 C:/Users/guqig/.local/re/Sky.exe.i64`（streamable HTTP，端点 http://127.0.0.1:8745/mcp，直接打开已分析好的 .i64，几秒就绪）。
- ~/.claude.json：`ida-idalib` = {"type":"http","url":"http://127.0.0.1:8745/mcp"}（用户 /mcp 重连或重启会话后可用；后台服务随会话结束会停，需要重新运行上面的命令）。`ida-pro-mcp`（stdio）仍需 IDA GUI + 插件。
- rea：mcpServers.rea 加了 env REA_IDA_MCP_CONFIG=C:/Users/guqig/.rea/ida-mcp.json（headless http → 8745/mcp，timeoutMs 1800000），`rea doctor --provider ida` 通过。但 rea 不接受 .i64，headless 模式会把原始 Sky.exe 复制到私有工作区重新分析（5 分钟超时失败），对 Sky.exe 不实用；要用 rea 分析 Sky.exe 需改成 attached 模式（IDA GUI 打开 .i64 + ida-pro-mcp 插件）。
- 1.4.0 的 idalib_server.py 只有 SSE（rea POST 会报 Method Not Allowed）——已弃用。

---

# 2026-11-17 06:10 MCP 重连 + 岸边发光泡沫 OceanFoamLine 逆向（进行中）

- **MCP**：ida-pro-mcp 原路径（C:/Users/guqig/.workbuddy/…/envs/ida-mcp）已被删除 → ~/.claude.json 改为 D:/Apps/Python/python.exe + D:/Apps/Python/Lib/site-packages/ida_pro_mcp/server.py（需要 IDA GUI 打开 Sky.exe.i64 并加载 MCP 插件，端口 13337；现在没开，所以 check_connection 超时）。另加 `ida-idalib`（SSE http://127.0.0.1:8745/sse，需先运行 `D:/Apps/Python/python.exe D:/Apps/Python/Lib/site-packages/ida_pro_mcp/idalib_server.py --port 8745 C:/Users/guqig/.local/re/Sky.exe.i64`）。
- 用户要求的 **rea**（github.com/morluto/rea，npm rea-agents 6.7.0）已全局安装，`rea setup --client claude_code --yes` 注册到 ~/.claude.json（mcpServers.rea）。它的原生二进制分析也需要后端：`REA_IDA_MCP_CONFIG` 指向上面的 IDA MCP 注册，或设 GHIDRA_INSTALL_DIR。重启会话后生效。备份：~/.claude.json.bak-ida、~/.claude.json.bak-rea。
- 不依赖 MCP 也能逆：`D:/Apps/Python/python.exe C:/Users/guqig/.local/re/xref_decompile.py Sky.exe.i64 <输出目录> <字符串>`、`dump_func.py Sky.exe.i64 <输出目录> 0x…`、`execonsts.py 0x…`（读常量）。
- **珍珠岛原版的发光岸线 = TGCL 类型 OceanFoamLine**（珍珠岛 20 个）。字段：rail（Rail 点列）、width（例 3.0）、samplesPerUnit（例 0.1/0.2/0.3）、shoreSubdivisions、fadeEdges、snapToGeometry、alwaysUpdate、onWaveRise。着色器 OceanFoamLine（group Blended，defines SELF_LIT LIT ALPHA）：输入 a_position vec3、a_normal vec3、a_color vec4、a_uv vec2；PerObject vs：u_model、u_zFightOffsetMin/Max/DistanceScale；fs：u_selfLit、u_lumGlowAdapt、u_alphaFade、u_scatter；采样 u_texture + u_lightPRTex/CSTex。
- 引擎（sub_140DE0970 → re/foam/OceanFoamLine.txt；顶点更新 sub_140DE12B0 → re/foam/func_140de12b0.c）：
  - 材质：u_texture = 图片 **"FoamLine"**；u_alphaFade = 0.9；u_scatter = 0.5；u_selfLit = (1.0, 0.14)；u_zFightOffsetMin 0.02、Max 0.25、DistanceScale 12.5×1e-4（常量 0x141E3CAE8 / 0x141DCC600 / 0x141EC3FF0 / 0x1421F46A8..B0 / 0x141DCC560）。
  - 网格：沿 rail 段数 = max(1, int(rail 长度 × samplesPerUnit))（对象 +1488）；横向列数 = min(shoreSubdivisions,16)+3（+1492）；u16 索引网格，每格 2 个三角形。
  - 顶点 48 B：pos(12) normal(12) color(16, +24) uv(8, +40)。每个采样行：第 1 个顶点 color=(0,0,0,a)、uv=(xmm7, 0)；第 2 个顶点 = 岸线点，color = 常量 xmmword_141DCE760，uv=(xmm7, 0.5)；之后 i=1..shoreSubdivisions 的内部点沿方向偏移 t·width，snapToGeometry 时用射线（sub_140048840）贴到地形，uv.y = t·k + k。xmm7 应是沿 rail 的距离（待确认）；常量 xmmword_141DCE760、xmm12/xmm14、方向向量（xmmword_141DDB070 / 141DCE750 的组合）还要读。
  - **未完成**：读出这些常量和方向后，在编辑器里生成 FoamLine 条带，用官方 OceanFoamLine 着色器画进半透明层。

---


# 2026-11-17 05:40 总览：已解析 / 已实现 / 未完成

## 已解析（格式与引擎逻辑，均有数据验证）
- 资源：.mesh v0x20（多 LOD、打包位置/UV、蒙皮）、TGCL Objects.level.bin、BstBaked.meshes（GEO0 地形、LOD0 网格烘焙光 + 云网格）、.vol、.ktx、*Defs.lua、.win.ref 反射。
- **模型骨骼动画**（mesh 负载后的骨架块）：骨骼 132 B（name、inv_bind、父+1），参考姿势 TRS，LZ4 动画块（头：1/缩放键/旋转键/f32 位移键/u16 位移键/?；每帧：缩放 f32×3 → 旋转 u16×4 → 位移 u16×3（min+u·extent）或 f32×3）；蒙皮索引 1 基；321/321 段动画字节完全对齐。
- **LOD0 逐顶点烘焙光**：每网格 = 焊接(位置+法线、首次出现顺序)顶点 × 12 B（a_light0..2），faceBytes = 三角形数（每三角 1 B，含义未知）。
- 绘制分组 → 列表编号（sub_140B51690）；Blended 半透明层 rtAlpha0/1 → FogUpsample u_alphaTex0/1（o_frag1 = 距离码 log(20/w)·20.2989 + alpha）；Decal 组需混合（MeshShAlpha 玻璃）。
- 环境：SetEnvDefault/EnvNode 字段偏移、按相机位置的体积混合；雾 fogDensity×0.01；u_sunDir = 光线方向；曝光 postParams1.w=(1−bloom)·0.25·exposure。
- **自动曝光 = 官方 LumFeedback**（u_bloom 采样、64 哈希采样、中心×亮度^¼ 权重、log2 平均、clamp[−8,7.64]）。
- BIN 动态：RotateObject / MoveObjectAlongRail（autoStart）经 Clump/Parent 传到子物件。
- 着色器 UV 滚动（u_uvScroll·u_time，如 OrbitEnd 星流卡片）由官方着色器完成。

## 已实现（编辑器里能看到）
- 官方转译着色器：地形、天空盒、体积云 + 雾合成 + Fxaa + Tonemap、海面 Ocean、模型官方材质（含半透明层、软粒子 u_opaqueDepth、逐实例从远到近排序）。
- 逐顶点烘焙光、骨骼动画（CPU 蒙皮，250 m 内、30 Hz）、BIN 动态、按位置变化的环境。
- 活动/季节/进度/光效/过场生物分类与开关；地图标记（存档点/传送/神龛/先祖/NPC/互动，悬停显示 XYZ）；界面：磨砂悬浮、图层/地图分开、地图折叠、中英切换（仅静态文字）、F1 隐藏。

## 未完成 / 已知问题
1. **雾与夜景氛围**：珍珠岛原版的浓蓝雾吞远景、岸边发光泡沫（OceanFoamLine）、月亮——未做。自动曝光适应速率 u_accumAmount 引擎取值未找到（暂 0.08）。
2. **透明/混合**：OrbitEnd 星空卡（UnlitAlpha，alphaFade=1）在游戏里是"黑透明、星星可见"，按官方公式为全透明——Blended 绘制列表的真实混合状态未逆（v309 状态结构）。u_alphaFade 运行时淡入逻辑未逆。
3. **植物**：MeshFoliage* 走官方着色器输出纯黑（原因未查），暂用预览着色。
4. **烘焙/AO/阴影**：faceBytes 含义、多 part 光照、衣柜内部 AO、TGCOffice 右侧纯黑柜子；场景阴影未做；预览着色的模型没有烘焙光。
5. **动画**：LevelMesh animationSpeedMult / RandomStartFrame 未用（同网格同相位）；群体系统（BirdV2Params 等）、NPC 行为（TGC 石巨人走路）、角色 .animpack 未做；1086 个蒙皮服装网格无自带骨架。
6. **曝光/亮度**：夜晚/太空（OrbitEnd 发灰、试炼图过白）仍需和游戏截图对照。
7. 局部水体 Water 盒、海面扇区的引擎构造（sub_140DEDF60）未完全逆；WaterSim 未做。
8. 中英切换：Rust 动态生成文字未翻译。
9. 神殿圆形垫子材质（晨岛）未查。

## 工具
- `sky-tools`：meshlight / anim / animlist / skin / skinstats / params / find / obj / type / types / env / shaders / water / lod0 / spirv。
- 逆向：idalib 脚本（C:/Users/guqig/.local/re）；MCP：`ida-pro-mcp`（需 IDA GUI + 插件，路径已改到 D:\Apps\Python）和 `ida-idalib`（无头，`python idalib_server.py --port 8745 Sky.exe.i64`，SSE http://127.0.0.1:8745/sse），用户需 /mcp 重连；SPIR-V 用 VulkanSDK `spirv-cross --vulkan-semantics`。
- 截图：exe 用 WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9223；Chrome 需 --disable-renderer-backgrounding --disable-backgrounding-occluded-windows --disable-background-timer-throttling。

---

# 2026-11-17 05:20 自动曝光改为官方 LumFeedback 算法

- 逆向工具可用：IDA MCP 连不上时用 idalib 脚本（C:/Users/guqig/.local/re/*.py，例 `python dump_func.py Sky.exe.i64 out 0x...`）；SPIR-V 用 VulkanSDK 的 `spirv-cross <spv> --vulkan-semantics` 直接读（WebGL 跑不了的 SSBO 着色器也能读算法）。
- 引擎自动曝光 = **LumFeedback**（ShaderDefs：只有 vs，NO_OUTPUTS_SSBO，结果写 SSBO → rtLuminanceReadback → post 对象 +0x2C0DC → +0x15C averageLum，sub_141445490）。绑定（sub_140FB7980 字符串）：采样器 **u_bloom**（泛光下采样），uniform u_averageLumValue(m0)、u_accumAmount(m1 适应速率)、u_uvOffset(m2 随机种子)。
- 算法（LumFeedback-13f.win.vs.spv）：8×8=64 个哈希采样点；lum = m0·dot(rgb,(0.299,0.587,0.114))，NaN 跳过，夹 [1/256, 200]；权重 = max(1−|uv−½|²,0)·lum^0.25；新 log2 = clamp(mix(log2 m0, Σw·log2(lum)/Σw, m1), −8, 7.643856)；averageLum = 2^新值。
- 实现（clouds.rs measure_luminance）：在我们 64×64 下采样的每个像素上按上式计算（exposed = 最终 HDR / w）；去掉了我手定的 [0.1,8] 夹取，改用官方 [−8, 7.64]；适应速率 m1 的引擎取值还没找到，暂用 0.08/次。
- 待办：找 u_accumAmount 的值；对比游戏截图（用户给的珍珠岛原版：深蓝夜色、浓雾吞远景、岸边发光泡沫 OceanFoamLine、月亮、灯塔光束）——雾和泡沫线还没做。

---

# 2026-11-17 04:50 珍珠岛泛白 + 植物黑影

- 泛白：用 ?ae=0（关自动曝光）对比确认是自动曝光把夜景放大过头（Dusk_PearlIsland 平均亮度 129 vs 19.5）。clouds.rs measure_luminance 的目标 averageLum 现在夹在 [0.1, 8]（之前 [1e-4, 100]），即最多提亮 10 倍、压暗 8 倍；试过 [0.35, 8] 夜景太黑（CandleSpace 又变黑）。引擎真实的适应范围未逆向。
- **截图注意**：Chrome 必须加 `--disable-renderer-backgrounding --disable-backgrounding-occluded-windows --disable-background-timer-throttling`，否则窗口被遮挡时 0 fps，自动曝光不收敛，截图亮度不可信（之前很多对比都受影响）。
- 植物黑影（Prairie/禁阁的灌木、花丛纯黑）：MeshFoliage* 走官方着色器时输出黑色（原因未查，可能缺贴图/光照输入）。models.rs 对 MeshFoliage* 退回预览（朋友的叶子修正：颜色 diffuse2、镂空 diffuse1.r×diffuse2.a）；其他 AlphaTest（UnlitAlphaTest 滚动卡片）仍走官方。
- 验证（不节流 Chrome）：Dawn 出生点 78.9、CandleSpace 47.1、PearlIsland 出生点 58.1，画面正常；PearlIsland 高空俯瞰偏暗（镜头在亮云里）。

---

# 2026-11-17 04:20 骨骼动画：f32 位移变体，全部 321 段动画字节对齐

- Dusk_PearlIsland 灯塔附近的巨大尖刺 = AP32_Oldman_Boat_Sail（解出 inf）。动画块头第 4 个 u32 = **f32 位移键数**、第 5 个 = u16 位移键数；前者不为 0 时位移是 3×f32（12 B）。验证：帆 1314×(27·12+36·8+36·12)=1371816 B、CineAncestorDuskElder 841×(45·8+7·12)=373404 B，与数据长度完全一致。修正后帆拉伸 0.065、过场长老 0.089。
- Skeleton.clip_trailing = 动画块未读字节；`sky-tools anim <dir>` 会列出不为 0 的——现在 321/321 全部为 0（格式全部覆盖）。
- 剩下的拉伸（AP32_Pearl 0.78、水母 0.26、剧场帘子 0.36）数据长度完全吻合，判断是动画本身的缩放/布料形变。

---

# 2026-11-17 04:00 骨骼动画"面条"修复：位移量化盒

- 用户视频：生物被拉成面条。原因：动画块里的位移量化不是 (min, max) 而是 **(min[3], extent[3])**，t = min + u/65535·extent。之前按 min + u·(max−min) 算，位移整体放大，沿骨骼链越来越远。验证：鳐鱼骨 1 z = −4.031 + 0.1691×6.031 = −3.011 ✓；Lighthorn 骨 0 = (0.0, 0.114, −6.0) ✓；鸟骨 8 x = 0.5 ✓（第 0 帧都等于基础姿势）。
- 三角形边长拉伸（`sky-tools skin <dir> <mesh>`）修正前 → 后：Lighthorn 2.986 → 0.010，ManateeElk 2.900 → 0.012，鳐鱼 0.095 → 0.023，鸟 0.013，石巨人 CharRockManAnim 0.014，旗子 0.000，船 0.107/0.000。鱼群 0.122 不变（每条鱼一根骨，可能本来就有形变）。
- `sky-tools skinstats <dir> <mesh>`：蒙皮索引统计（全部 1 基、无 0 号带权重、无零权重顶点）。

---

# 2026-11-17 03:30 骨骼动画抽搐修复：缩放关键帧

- 用户视频：很多东西抽搐、Dusk_PearlIsland 的船身乱翻。原因：骨骼标志 **bit 1（值 1）= 缩放有关键帧**，每个 3×f32（12 B），**在每帧最前面**（缩放 → 旋转 → 位移）。之前没读缩放，第一个带缩放的骨骼之后全部错位。证据：CharBirdLowAnim 每帧 9·12 + 13·8 + 2·6 = 224 B，与数据长度一致；第 0 帧以 27 个 1.0 开头，紧接着的旋转与基础姿势一致；第 20 帧缩放变为 0.3–1.0。动画块头 6 个 u32 = (1, 缩放键数, 旋转键数, 0, 位移键数, ?)，例 BoatDayAnim_01 (1, 3600, 6300, 0, 6300, 54) = 300 帧 × 12/21/21 骨。
- `sky-tools animlist <dir> <关卡>`：列出关卡用到的动画网格和相邻帧最大旋转差。修正后 BoatDayAnim 177°→72°；仍有 180° 的（船桨、帆、过场祖先）检查过是快速旋转或片段首尾，关键帧本身平滑、单位长度。
- TGC 石巨人 = CharRockManAnim（62 骨、75 帧、24 fps），解码平滑（最大 10.9°）。用户说它"应该走路但在萝卜蹲"：模型内嵌的这段动画本身可能就是原地动作，走路由 NPC/行为系统或 .animpack 驱动，**未做**。

---

# 2026-11-17 03:00 骨骼动画（模型内嵌骨架 + 动画）

- **格式**（sky-formats mesh.rs `Skeleton` / `parse_skeleton`，已写进代码注释）：蒙皮 .mesh 在 LZ4 负载之后（0x5A+csize）跟骨架块：u32 版本(11)、name[64]、u32 骨骼数、u32 帧数、u32 fps、u32 ?、u8 ?；每骨 132 B = name[64] + inv_bind mat4（列主序）+ i32 父索引+1（0=根）；每骨 40 B 参考姿势 TRS（s[3] q[4] xyzw t[3]）；然后 u32 csize、u32 rsize、LZ4 动画块：6×u32 头、每骨 TRS 基础姿势、u32 0、u32 帧数−1、u32 1、f32 包围盒[6]、f32 位置量化 min[3]/max[3]、每骨 u8 标志（2=旋转有关键帧，4=位移有关键帧）、每帧 {有旋转的骨骼 × u16 q[4]（v/65535·2−1），有位移的骨骼 × u16 t[3]（在量化盒内）}。CharSkyRayMotherAnim：90×(36·8+14·6)=33480 B 完全吻合，首帧旋转与基础姿势四元数一致。
- 覆盖：全部 6925 个 mesh 里 1407 个有蒙皮，321 个带骨架且 321 个都能解出动画（`sky-tools anim <dir>`）；其余（*_StripAnim 服装等）没有自带骨架，用角色骨架 + .animpack，**未做**。
- **蒙皮顶点的骨骼索引从 1 开始**（最大索引 = 骨骼数；0 = 无骨骼）。用三角形边长拉伸验证（`sky-tools skin <dir> <mesh>`）：CharFishGroupAnim 0 基 1.000 vs 1 基 0.122。
- **参考姿势 × 根骨 inv_bind 不一定是单位矩阵**（DawnFlagsAnim_03：所有骨骼都差同一个 ×0.62 缩放+旋转，导致旗子碎开）。修正：调色板左乘 (根骨参考姿势 × 根 inv_bind)⁻¹，使参考姿势正好还原绑定网格。修正后边长拉伸：旗子 0.000/0.023、宝箱 0.000、鳐鱼 0.095、鱼群 0.122。
- 渲染：worker 把 skin + skeleton 随 MeshData 发出（只有带动画的）；preview.rs GpuMesh.anim 存绑定姿势；LevelGpu::animate(gl, time, cam) 每 1/30 秒、只对 250 米内有实例的网格做 CPU 蒙皮（帧间线性/四元数 nlerp，循环），重写位置/法线缓冲 → 官方和预览路径都会动。之前对全部网格每帧蒙皮，Dawn 一帧 CPU 152 ms。
- 未做：LevelMesh 的 animationSpeedMult / animationRandomStartFrame / animationPlayDefault（同一网格的所有实例同相位）；BirdV2Params 等群体系统驱动的生物（如 OrbitEnd 的 Lighthorn，enabled=false）；角色 .animpack。

---

# 2026-11-17 02:00 玻璃（Decal 组混合）+ 标记悬停 + 左栏间距

- TGCOffice 玻璃不透明：SpTGCOffice_EntranceWindows / DoorA 用 MeshShAlpha，ShaderDefs 里是 **group = "Decal"，defines "BAKED DECAL"**，Mesh.frag 输出 alpha。我们的贴花阶段之前不混合 → 纯白不透明。现在 preview.rs 贴花阶段开 blend_func_separate(SRC_ALPHA, 1−SRC_ALPHA, ZERO, ONE)（场景 alpha 不变）、不写深度。验证：TGCOffice 门窗能看到室内（$TEMP/cdp/out/tgc.png）。
- 标记悬停：.marker 可接收鼠标，悬停时右侧展开 X/Y/Z（max-width + opacity 过渡 260ms，尊重减少动态效果）；初始 display:none，避免首帧堆在左上角。
- 左栏：#panel-layers 和 #panel-maps 包进 .left-col（fixed、flex 纵向、间距 = --float-gap 12px），图层卡按内容高度（最多 55%），地图卡占剩余高度，折叠后只剩标题行。

---

# 2026-11-17 01:30 界面改版 + 地图标记

- 用户要求：图层和地图选择分开、地图列表可折叠、右上角中英切换、悬浮标记（传送点/互动/NPC），磨砂、无边框；遇境时间滑条"没用，还是要官方"→ 已删除（HTML、CSS、app.rs 接线都删了；Environment::set_time 和 payload.time_profiles 代码还在但不再使用）。
- index.html：左侧拆成 #panel-layers（图层，右上角"标记"开关）和 #panel-maps（地图，标题行是折叠按钮，状态存 localStorage sky.mapsFolded）；顶栏右上角 #btn-lang。web/i18n.js（新）：带 data-en / data-en-placeholder 的静态元素中英切换，存 localStorage sky.lang，window.skyLang 给 Rust 读。**Rust 动态生成的文字（图层行、属性面板、状态栏）还没翻译。**
- 地图标记：payload.markers（MapMarker{kind,label,pos}）。worker 收集 Checkpoint(0 存档点)、LevelLink(1 传送，label=目标关卡 levelName)、MapShrine(2 神龛)、AncientSpirit(3 先祖)、Npc(4，仅 enabled)、BenchChat(5 互动)；位置优先取引用的 resumeRegion/spawnPos/anchor 标记，否则自身 transform/pos。app.rs build_markers（加载时建 DOM）+ update_markers（每帧用 view_proj_gl 投影，600 米外或镜头后隐藏，远处变淡）。CSS .marker 磨砂胶囊 + 彩色圆形图标。
- 验证：Prairie_Village 截图（$TEMP/cdp/out/ui-a.png）两块面板分开、折叠箭头、EN 按钮、"存档点"标记显示正常。

未完成（用户同一条消息里提出）：
- OrbitEnd "太透明了，只有黑色是透明"：星空卡 UnlitAlpha 的 u_alphaFade=1，按官方公式 alpha=0；用户说游戏里星星可见、只有黑底透明 → 像是加色。试过颜色目标 (ONE,1−srcA)：遇境雾卡变灰片、OrbitEnd 整片红，所以没用。需要逆向 Blended 绘制列表的混合状态（u_cloudInput.txt Blended 段 v309 状态结构，IDA 现在连不上）。
- 用户截图：某室内（柜子格子）右侧一块面板纯黑、格子内部太亮（缺 AO）——烘焙/AO/阴影还没做；纯黑面板可能是逐顶点光照数量对不上或多 part 只取了第一个。

---

# 2026-11-17 01:00 u_alphaFade 完全按官方 + 半透明逐实例排序

- **u_alphaFade 一律按作者值**（着色器 alpha×(1−fade)），去掉所有"≥0.999 当运行时淡入"的特殊处理：OrbitEndMegaConstellationStarField2（UnlitAlpha，fade=1.0）在游戏里就是透明的，我强行显示后成了黑色硬边大卡片（用户："黑色部分是透明"）。遇境灯光锥是 Anni4_Lamplight 本体（Anni4Light，fade=0.98、selfLit.y=9.39），按官方算出来是淡的辉光。
- 试过半透明层颜色目标用 (ONE, 1−srcA) 加色累加 → 雾卡变灰片、OrbitEnd 整片红，错误，已撤回；着色器输出是非预乘颜色（UnlitAlphaColor.frag _272 未乘 alpha），两张目标都用普通 alpha 混合。
- 半透明物件改为**按实例**从远到近排序绘制（之前按整批的中心排序，一批里相距很远的实例会顺序错误，"后面的显示在前面"）：preview.rs 半透明段收集 (距离, 批, 实例)，official_models 回调多一个 Option<u32>，models.rs `only_instance`；官方画不了的批次仍用预览整批画一次。
- models.rs 不再跳过任何 AlphaTest 着色器（与朋友一致）。

---

# 2026-11-17 00:40 OrbitEnd"不动"的真正原因

- 朋友版的 BIN 动态代码与我们逐字节相同（motion.rs 两份、tgcl/preview animate 一致）；OrbitEnd 的 22 条 MoveObjectAlongRail 都是 autoStart=0，两边都不绑定。视频里"动"的是 **OrbitEndTilingFlameCard 等 UnlitAlphaTest 卡片**：u_uvScroll=(−0.02,0.02)，官方 DirectionalLighting.vert 用 u_time 滚动 UV。
- 我在 21:00 为了红叶黑块让 models.rs 跳过所有 AlphaTest 着色器 → 这些卡片退回预览着色（不滚动）→ 静止。现在**完全去掉这个跳过**（与朋友一致）；红叶黑块的真正原因是预览路径，已由朋友的 MeshFoliage 预览修正解决，官方路径下叶子正常（$TEMP/cdp/out/nest1.png）。
- 验证：OrbitEnd 4 秒内画面变化 1.0–1.5%（Chrome 后台标签帧率很低，实际更多）。

---

# 2026-11-17 00:20 修正 u_alphaFade

- 00:00 那版把所有 u_alphaFade 强制设 0 是错的：OrbitEnd 的 OrbitEndAdditiveCloud（UnlitAlphaColor，Blended）材质 u_alphaFade=0.8，表示 80% 透明；强制 0 让星云卡片变成不透明，出现"红色硬边方块 + 黑色楔形"（用户截图）。
- 现在：按作者值 alpha×(1−fade)；**只有 fade ≥ 0.999**（完全淡出，例如遇境 LightShaft_02 #4920）才当成运行时淡入、按 0 处理（models.rs、preview.rs 一致）。
- 用户自己开着 exe 时，我的调试 exe 无法启动（exit 101），Chrome 后台标签又是 0 fps，这次没法可靠截图验证，需要用户确认。

---

# 2026-11-17 00:00 官方半透明层（rtAlpha → FogUpsample u_alphaTex0/1）

- 用户反馈：遇境灯的光柱、彩虹、天上的绿色极光"只有后面有物体才显示，空气里看不到"。原因：我们把 Blended 组直接画进场景颜色，随后官方雾合成在没有几何的像素（深度 0）上用天空/雾颜色覆盖了它们。
- 引擎做法（看转译后的着色器得出）：Blended 着色器有两个输出——o_frag0 = (颜色, alpha)，o_frag1 = (log(20/w)·20.2989 距离编码, 0, 0, alpha)（例：LitAlphaColorSoft.frag 末尾）；FogUpsample 读 u_alphaTex1 解出距离（pow(300000, |x/256|)·0.05），u_alphaTex0.rgb / alpha，做雾后合成在云和天空之上（FogUpsample.frag 约 1173、2075 行）。
- 实现：clouds.rs `AlphaLayer` + `OfficialClouds::begin_alpha_layer`（全分辨率两张 RGBA16F，深度附件用场景深度只做测试，每帧清零）；preview.draw 新增 `opaque_ready` 回调（不透明画完后）：复制深度给软粒子（target.capture_depth / opaque_depth → models 的 u_opaqueDepth），并开始半透明层；viewport 的 om 闭包里官方 Blended 模型绑定半透明层、混合 blend_func_separate(SRC_ALPHA, 1−SRC_ALPHA, ONE, 1−SRC_ALPHA)、写 alpha；FogUpsample 的 u_alphaTex0/1 绑定它（之前是全 0）。回退到预览着色的半透明物件仍画进场景。
- **u_alphaFade**：LightShaft_02（#4920）材质里 u_alphaFade=1 → 着色器 alpha×(1−1)=0 完全不可见。引擎运行时会改这个值（效果淡入淡出），未逆向；现在官方和预览路径都按 0（完全显示）处理。
- 遇境时间滑条（朋友的 set_time：夜 BstNode_405405778 / 白天 …781 / 黄昏 …780，0-12 夜→昼，12-18 昼→黄昏，18-24 黄昏→夜）已接入，界面顶部居中悬浮。注意 00:00 仍偏亮（自动曝光把夜晚拉亮），未处理。
- 验证：遇境出生点，两道彩虹和灯的光锥在天空背景上都可见（$TEMP/cdp/out/cs0c_crop.png）。彩虹偏白偏亮，待与游戏对比。

---

# 2026-11-16 23:20 OrbitEnd 发灰排查（用户选择：坚持官方，只修曝光）

- 新增调试开关 URL `?ae=0`（OfficialClouds.auto_exposure=false，u_averageLum 固定 1.0）。OrbitEnd 开/关自动曝光画面几乎一样灰 → **灰色不是自动曝光造成的**，而是官方雾合成本身输出的雾色（环境：基础 tint≈0.001、fogDensity 50；相机所在 EnvNode #722 fogDensity 100、sunInt 5）。下一步需要游戏内 OrbitEnd 截图对照，判断游戏里这里是否本来就有雾，再查 FogUpsample 的雾色来源（u_atmosphereTex / ambience 的 sunInt 缩放）。

---

# 2026-11-16 23:10 融合朋友第三版 sky-editor.zip

- 朋友第三版相对第二版只改了少量文件。**BIN 动态（sky-formats/motion.rs、sky-render/motion.rs）与我们完全相同（cmp 一致）**。OrbitEnd 的 22 个 MoveObjectAlongRail 都是 autoStart=0（由剧情触发），朋友版和我们一样绑定 0 个（加载日志 "(N with BIN motion)" 已加到 app.rs）。他视频里 OrbitEnd 的"动"是官方着色器随时间滚动的星空/云（朋友版 4 秒内画面变化 6.4%，我们 0%，因为我们的画面被灰色雾层盖住）。
- 已接入：预览着色器 MeshFoliage* 叶子（颜色取 u_diffuse2Tex，镂空 = diffuse1.r × diffuse2.a，阈值 0.4，修红叶黑块）、u_selfLit 自发光、u_alphaFade；models.rs u_averageProbeColor 带 alpha=1、u_*Scale 用 set_material_param；clouds.rs mesh_light_samples 换成朋友的 RGBM 感知平均（仅作逐顶点光照对不上时的后备）。
- **未接入（违反"只用官方着色器/逐条移植"的铁律，等用户决定）**：fog.rs（手写雾着色器）、sky.rs AtmosphereBackdrop + atmosphere::preview_sky（CPU 手调 night_gain/tint_scale 的天空背景）、fill_frame 里按 tintMidTop×0.12 抬环境光并用 CPU 估算覆盖 u_averageLum、tonemap 里再乘一次 exposure。
- OrbitEnd 发灰原因：太空环境 tint≈0.001、fogDensity 50~100，我们的官方雾合成 + 自动曝光把接近全黑的画面放大成灰色。朋友版没有官方雾合成，用手调背景直接画深蓝。

---

# 2026-11-16 22:40 模型逐顶点烘焙光（官方数据）

- **LOD0 网格烘焙光格式已对上**（`sky-tools meshlight <dir> <关卡>`，N=条数）：每条 {name, guid(bstGuid), parts, shared, parts×{verts, faceBytes, 光照, face}}。
  - `faceBytes` = .mesh LOD0 **三角形数**（索引/3），每个三角形 1 字节，含义未知（多为 0，偶尔 1），先跳过。
  - `verts` = .mesh LOD0 中按 **(位置 + 法线) 完全相同焊接后的顶点数**（Dawn 前 30 条 29 条完全相等；Cube 24、Butterfly 54、MigrationBoat 1067……）。
  - 顺序：按**顶点顺序首次出现**编号（三角形边上的光照差值是"按索引顺序"的一半，所有条目都如此）。
  - 每个焊接顶点 12 字节 = a_light0、a_light1、a_light2（各 RGBA8，与地形相同）。shared=true 时整个网格一条 12 字节。
- 实现：sky-formats clouds.rs `mesh_light_vertices`（guid → 焊接光照）；worker → payload.mesh_light_vertex（物件编号 → 字节）；preview.rs GpuMesh 加 `weld`（顶点→焊接编号，add_mesh 时按 位置12B+法线3B 计算）和 `welded`；models.rs 每个实例懒创建展开后的光照缓冲（12B/顶点），绘制前把 a_light0..2 指向它；数量不符时退回朋友的平均值常量。
- 只用了第 1 个 part；多 part 的含义未查。
- 验证：DawnCave 出口门之前官方路径下是纯黑，现在是有上下明暗渐变的灰色（$TEMP/cdp/out/grid6.png 上图）。预览着色（AlphaTest 叶子等回退的模型）仍然没有烘焙光。

---

# 2026-11-16 22:10 "烘焙光"排查第一步

- MainStreet 的"大块黑石头/黑狗"= **CharOreoAAnim**（LevelMesh BstNode_344525623，enabled=false，位置 (-15058, 8331, 14009)，缩放 1653，MeshSl，BasicGeoAtlas1×Gray）——巨型过场生物，不是烘焙光问题。新增伪活动 `level::CUTSCENE_CHARS = "@cutscene"`（`is_cutscene_char`：资源名以 Char 开头且不是 CharSkyKid*，并且 enabled=false），worker 归类，app 加载关卡时默认加入 hidden_events（UI 名"过场生物（默认关闭的巨型角色）"，在活动列表里可打开）。验证：遇境俯瞰不再有黑色巨物。
- **真正的模型烘焙光现状**：预览着色器根本没有烘焙光（只有 贴图×颜色×(0.6+0.4·N·L)）；官方模型路径用的是朋友的近似——每个物件 LOD0 烘焙光样本的**平均值**当常量 a_light0..2（clouds.rs mesh_light_samples）。正确做法：LOD0 每个网格 parts×{verts, 12B/顶点光照, face 重映射}，要把 face 重映射对到 .mesh 的顶点/索引上，生成逐顶点 a_light0..2 缓冲。这一步还没做（需要逆 face_bytes 的格式）。

---

# 2026-11-16 21:50 用户截图问题排查（朋友版截图，我们版对照）

对照（exe + CDP 9223，`$TEMP/cdp/cap_exe.mjs`）：
- **红叶子带黑块**（Nest_Night_GO_Town 的 AP24FoliageTree_02，着色器 MeshFoliageAlphaTest，u_diffuseColor=(0.54,0.36,0.36)）：我们版也有。已让 models.rs 跳过 AlphaTest 组（引擎靠 MSAA alpha-to-coverage，我们的目标是单采样），但黑块仍在 → 问题在**预览着色**：预览用 tex1.a < 0.5 discard，说明这张叶子贴图的镂空不在 tex1 的 alpha 里（可能在另一张贴图/通道，或贴图格式没有 alpha）。下一步：查该物件 shaderParams 里的贴图名（sky-tools obj … 646 的 shaderParams 后半段），看 KTX 格式和通道。
- **Dawn_TrialsEarth 白色过曝 + 黑天**：环境数据里所有 EnvNode tintTop=(0,0,0)、exposure=2 → 天空本来就黑；地面过白。试过把自动曝光下限设为 0.05：试炼图没变化，夜晚图（Nest）反而全黑 → 已撤回。原因未明。
- **MainStreet 大块黑石头/黑狗雕像**：关掉官方模型（?om=0）也一样黑 → 是预览着色/烘焙光问题，不是新接的官方模型。
- **Prairie_Island 水面盖住地形**：只在朋友版出现（他用最大 Water 盒子的高度当海面）；我们版海面在 y=0，正常。
- 光柱（橙色圆柱、蓝色圆锥）在预览里按 0.85 不透明度画，应该是加色发光；雾、自发光、镜面反射、AO：未做。

---

# 2026-11-16 21:30 环境随位置变化：改用朋友版的混合规则

- official.rs `Environment::set_camera`（每帧由 viewport 调用）改成朋友 `update_position` 的规则：EnvNode 盒子在局部空间内（半边长常量 `HALF`，目前 0.5 = 盒子尺寸等于 transform 缩放；朋友用的是 1.0，两个值都测过，都不是出生点偏暗的原因，所以保留 0.5）**内部权重 1，外部在 falloff 世界单位内线性衰减到 0**（之前是只在盒子内部、从边界往里渐变）；按 layer 从低到高叠加；sunAngleXZ 走最短角度插值。所有体积权重都为 0（俯瞰视角）时，仍然用最近的体积兜底。
- base 补上 SetEnvDefault 注册表里的默认 tint（tintTop…tintBot），缺字段时不会变黑。
- worker 环境字段排除 bstGuid/layer/transform/pos/quat/scale/falloff，并丢掉非有限值。EnvNode 仍只取 enabled=true 的（disabled 的由事件打开，如日夜）。
- 大气贴图、海面天空探针按 tint 变化重建（clouds.rs 已有）。
- 验证（exe + CDP 9223）：晨岛出生点是粉色黄昏天空，神庙区 cam=150,100,-250 是灰紫色调，两处环境不同。注意：普通 Chrome 后台标签截图 0 fps，亮度不可信，要用 exe 测。
- 朋友版的遇境（CandleSpace）三段时间（夜/白天/黄昏 EnvNode 按小时插值，set_time）未接入。

---

# 2026-11-16 21:10 用户确认：水已经完整做好

- 用户反馈水面已完整完成，浅水透明等水面待办全部关闭，不再改水。剩余待办：神殿圆形垫子材质（晨岛）、场景 AO/阴影（衣柜内部应更暗）、确认 BIN 动态物件确实在动。

---

# 2026-11-16 21:00 融合朋友源码（动态 BIN + 官方模型材质）

- 朋友的 zip（微信 SkyEditor-源码.zip，基于 b4612a3）与我们差异很大，整体三方合并约 170 处冲突，所以**只挑了两项功能**手工接入；他的 water.rs / bloom.rs / edit.rs（BIN 编辑）/ 环境体积 / CandleSpace 时间段**没有接入**（我们已有自己的海面、环境体积实现）。合并前我们的修改备份在 dist/premerge-backup-2025/src.tar。
- **动态 BIN**：sky-formats/src/motion.rs（新）`motion::bind`：自启动的 RotateObject（x/y/z 度/秒 × rateMult，跳过 useRotRange/shake）和 MoveObjectAlongRail（Rail.dataPoints Catmull-Rom 采样，speed/time、looped、startOnClosestPoint、startOffset、setX/Y/ZPos、orientationUpdate），沿 Clump.data 与 Parent.children 传到子物件；level.rs `MeshInstance.motion: Vec<BinMotion>`；worker 在 beamo_instances 之后调用。sky-render/src/motion.rs（新）把轨迹换成矩阵；preview.rs `LevelGpu::animate(gl, time)` 每帧改实例缓冲（步长 80）并重算批次包围盒；viewport 每帧在绘制前调用。
- **官方模型材质**：sky-render/src/models.rs（新）`OfficialModels::draw`：批次的着色器输入（a_position/a_color/a_normal/a_uv/a_uv1/a_light0..2、只有 PerFrame/PerPass/PerObject 三个 UBO、采样器都能解析）都满足时，用官方程序画（包括半透明层），否则退回预览着色。a_light0..2 用 LOD0 每个物件烘焙光的平均值（sky-formats clouds.rs `mesh_light_samples`，payload.mesh_light，按 bstGuid 对应）。我加了 color_mask alpha=false（场景 alpha 必须保持 0）。official.rs 新增 GlProgram.sampler_kinds、UboData::set_material_param、ProgramUniforms（一个缓冲按对齐分片绑定所有 UBO）。app.rs：加载时把实例的着色器和贴图参数一起加载（含 UpNormal），切图时释放 official_models。
- 调试开关：URL `?om=0` 关闭官方模型，`?om=o` 只画不透明/贴花，`?om=t` 只画半透明（viewport.rs OM_MODE）。
- 验证：Dawn→MainStreet→Dawn 切图正常，Dawn 加载了约 60 个模型着色器；om=0 与 om=a 截图亮度接近（127.9 vs 129.2）。未单独验证物件确实在转/沿轨道动（需要在有 RotateObject 的地图里看）。

---

# 2026-11-16 20:25 切图问题排查

- 用户反馈：切图后模型变粗糙、过曝、模型消失。DeepSeek 已发现两处原因并修了一半：①`?cam=` 深链在会话内切图时反复把相机钉住（app.rs 加 CAM_APPLIED 一次性标记）；②切图后偶发 "Failed to fetch"（dev.py 或 WebView2 自定义协议在高并发下丢请求），失败的模型被永久记进 mesh_failures → 模型消失。pool.rs 新增了 `request_retry`，但当时没人调用。
- 本次：app.rs 加载循环里的 LoadMesh / LoadTexture 改用 `pool.request_retry(…, 3)`（失败自动重试 2 次）。
- 验证（CDP，网页版 + exe 用 WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9223）：Prairie_Village→Prairie_Island→Prairie_Village、MainStreet→Dawn→MainStreet，切回后的截图与首次加载几乎一致（亮度 131.3 vs 131.2，场景差异 3.7% 来自云动画）；快速连切 4 张图再回 MainStreet，绘制数/三角形/贴图量与首次加载完全一致。脚本 $TEMP/cdp/cycle_exe.mjs、rapid_exe.mjs。
- 现在无法复现过曝。若用户仍遇到，需要具体的切图顺序。

---

# 2026-11-16 19:50 水：绘制列表映射已对上

- **sub_140B51690（group → 绘制列表编号）已逐分支对上**（嵌套 if，else 从里往外对应）：Cloud=21，LensFlare=35，HudLowRes=37，Hud=36，MotionTwoFace=34，Motion=33，FogVolume=31，FlowerShadows=18，Flowers=22，Sprites=30，PuddleSim=32，**Decal=17，Skybox=16**，DepthPrepass=20，Flames=19，Trails=29，BlendedBackfacesNoDepth=28，BlendedWithBackfacesForeground=27，BlendedWithBackfaces=23，BlendedBackground=24，BlendedDepth=26，Blended=25，OpaqueDepthEqual=15，AlphaTestOpaque=14，AlphaTestDepth=13，Ghostly=12，**OceanModel=11**，其余（Pano…PreCompute）见伪代码。不在列表里的名字（包括 "Ocean"）走报错分支。
- **更正 19:30 的猜测**：Opaque 段末尾的 16、17 是 Skybox、Decal，不是海面。OceanModel(11) 不在 Opaque（3,13,4,5,6,8,7,22,18,14,15,9,16,17）也不在 Blended（20,26,21,28,23…）提交列表里。
- 结论：大海（Ocean 组）不走普通绘制列表，由海洋系统自己提交：sub_140DE6E90（每帧海面更新）→ sub_140DEDF60（构造"简化扇区"四边形，设 u_sectorSimple）→ `sub_1407B0A50(a1+14704, …)`（a1+1904 与 a1+14704 是两个材质/绘制对象）。**下一步**：反编译 sub_1407B0A50 和调用 a1+14704 对象绘制的地方，找出海面画进哪个渲染目标、深度/混合状态，以及与 FogUpsample 的浅水/水下处理（u_oceanOffsetHeight、u_causticAttrib）怎么配合。

---

# 2026-11-16 19:40

- **光效不算活动**：用户反馈很多半透明光束被我放进了活动道具。`level::is_light_effect`（模型名含 light/shaft/glow/ray/aurora/beam/flare）→ 和各地图的门一样归 `@conditional`（UI 行"进度物件 / 光效（门、光束，默认关闭）"，默认显示、不受活动总开关控制）。注意 "ray" 也会匹配到 CharSkyRay（蝠鲼），可能需要细化。exe 已打（2,430,976 B）。
- **group → 绘制列表编号映射** = `sub_140B51690`（伪代码 C:/Users/guqig/.local/re/grp/OceanModel.txt，嵌套 strcmp，每个分支 return 编号）。比较顺序：PreCompute, VisbilityMesh, VisbilityQuery, TerrainDepth, Opaque, OpaqueTwoFace, TerrainMats, ObjectDecal, ObjectSkirt, Pano, OceanModel, Ghostly, AlphaTestDepth, AlphaTestOpaque, OpaqueDepthEqual, Blended, BlendedDepth, BlendedBackground, BlendedWithBackfaces, BlendedBackfacesNoDepth, Trails, Flames, DepthPrepass, Skybox, Decal, PuddleSim, Sprites, Flowers, FlowerShadows, FogVolume, Motion, Hud, Cloud；return 值依次出现 35,37,36,34,33,31,18,22,30,32,17,16,20,19,29,28,27,23,24,26,25,15,14,13,12,11,9,8,7,6,5,4,3,2,1,0（嵌套结构，需要逐分支对应，"Ocean" 不在 strcmp 列表里，可能是默认分支）。对出来后查 Opaque 段的 16、17 号列表及其状态 v270（第 689-866 行），判断海面是否写深度/写哪个目标。
- 神殿圆形垫子：用户无法点选，需要我自己定位（Dawn 神殿区域的 Beamo/LevelMesh，看 shaderParams 的贴图与 u_diffuse1TexScale）。

---

# 2026-11-16 19:10 用户新反馈（待办）

1. ✅（19:20 已做）晨岛绿色面具 = **AP18BoarMask**（#311，enabled=true、无事件）。新增 `level::is_season_asset`：资源名 "AP"+数字开头（季节通行证资源，如 AP18*）的物件只要不在事件里，一律归 `@props` 活动道具（worker.rs）。原文：**晨岛（Dawn）有个纯绿色的面具状物件**应归入"活动"（用户截图：岩壁旁一个亮绿色、无贴图的三叉形物件）。纯绿说明是预览着色器画的、没有贴图（可能是季节/活动道具或面具类 Prop）。用 `sky-tools find <dir> mask Dawn` / `disabled` 查它的模型名和归类。
2. （未做；需要用户在视口里点一下那个圆盘，把属性面板的模型名/着色器/材质参数发来）**神殿里的圆形"垫子"材质不对**（用户截图：圆盘上贴图像是被错误平铺/采样了别的贴图——碎岩石块图案）。查该模型的 shader 与 shaderParams（u_diffuse1Tex、u_diffuse1TexScale、u_diffuse2Tex…），预览着色器可能用错了贴图或 UV 缩放；最终应改用官方模型着色器（MeshSh 等）。
3. **继续水**——19:30 线索：渲染图（cloud1/u_cloudInput.txt 第 689-866 行 "Opaque" 段）按顺序提交绘制列表 sub_14009F410(…, N)：3, 13, 4, 5, 6, 8, 7, 22, 18, 14, 15, 9, 16, 17，然后才是 "Cloud (Compute)"。最后的 16、17 用单独的状态（*(_WORD*)v270 = 260，v270[9] = v86），**很可能就是 Ocean / OceanModel 组**。下一步：找"绘制列表编号 → ShaderDefs group"的对应表（引擎里 group 字符串表的顺序，用 xref_decompile 搜 "OceanModel"/"TerrainMats" 等 group 名），并解出 v270 状态结构（混合/深度写/颜色写掩码）——若海面不写深度或写到单独目标，就能解释浅水透明。（见 19:00 段：浅水透明、焦散 causticAttrib、Ocean 组的绘制目标/混合状态、Water 局部水体）。

---

# 2026-11-16 19:00 活动道具归类 + 海平面传给合成

- **活动道具**：用户截图确认 遇境 的玫瑰花丛、九色鹿石碑、月亮灯笼、乐谱牌、海上先祖雕像、小提琴/背包、奖杯 等都应算"活动"。这些都是 enabled=false 且不在任何事件图里的物件。改法：worker 给它们打新伪活动 `level::ACTIVITY_PROPS = "@props"`（UI "活动道具（季节 / 先祖 / 节日）"，受活动总开关控制）；只有 `level::is_progress_piece`（资源名以 LevelGates 开头的各地图门）仍归 `@conditional`，UI 行改名"进度物件（各地图的门，默认关闭）"，独立开关、默认显示。季节逻辑根（SEASON_ROOTS）保留。
- **海平面**：clouds.rs `ocean_level`，有海时 u_oceanOffsetHeight.w = 0（FogUpsample 用它对水面以下的地面加焦散 u_causticAttrib、水下衰减），否则 −1e6。
- **浅水透明仍未完成**。FogUpsample 第 1278-1480 行：像素世界坐标 y < 海面−0.1 → 水下系数 _4369 = clamp(1−exp2(−2·水深))·max(1−clamp((水深−10)·0.1), 0.75)，再加焦散（需要 u_causticAttrib：SetOceanRender.causticAttrib = (1,1,0,0)，在 FogUpsample 的 PerObject 里，现在是 0 → 焦散关闭）。这说明引擎里浅水下的地面在不透明颜色里是直接可见的、海面不会整片盖住它。**下一步**：在 u_cloudInput.txt 渲染图里找 Ocean 组（group Ocean）的绘制 pass、渲染目标和混合/深度状态（可能海面画到单独目标或 alpha 层，再由合成按水深混合），照做；并把 causticAttrib 填进 FogUpsample 的 PerObject。
- `sky-tools water <dir> <关卡>` 列出 Water 水体盒子（局部小水体，未画）。

---

# 2026-11-16 18:40 海面：反射已好，浅水透明还没做

- **天空探针**：新增 atmosphere::sky_probe + clouds.rs sky_probe_texture：用移植的 sky_radiance 逐方向生成 32² RGBA16F 立方体贴图（存 sqrt(颜色)，因为着色器读出后平方；alpha=1，着色器用 u_probeExposure/alpha）、生成 mip。海面用它代替灰色占位（引擎 ProbeCube 的填充方式 AmbienceRays 未逆，这是近似）。结果：海面蓝色、有天空反射和波光（截图 $TEMP/cdp/s3.png）。地形 RockFaceSh 的 u_probeCube 仍是灰色占位，可以改用同一张。
- **更正**：Ocean.frag 第 950-1030 行的循环是**屏幕空间反射**（沿反射方向步进，命中场景深度就取 u_opaqueColor，否则用探针），不是折射。Ocean.frag 输出 alpha 恒为 0，本身不透明。注意它比较的是 场景深度(=zNear/viewZ) 与 1/w(=1/viewZ)，即引擎 zNear 可能固定为 1；我们的 near 是 0.05~2 可变，反射命中判断会有偏差。
- **浅水透明（用户反馈：岸边的水不透明，应该能看到地面）**：着色器显示是在 **FogUpsample** 里做的：u_oceanOffsetHeight.w = 海面高度，像素世界坐标 y 低于它时按 exp2(−2·水深) 等做水下衰减；还有 _1417 = pow(exp2(−2·(不透明距离−云距离)), max(1, oceanBlendPow·(1−|cloudFog.w|)))。我们在 clouds.rs upload 里把 u_oceanOffsetHeight 设成 (0,0,0,−1e6)（无海）。**下一步**：有海时 u_oceanOffsetHeight.w = 海面高度（暂取 0）；并确认引擎里海面是先画进不透明颜色，还是走 rtAlpha 层/合成——可能需要让海面不写场景颜色而写单独目标，再由 FogUpsample 合成（查 Ocean 组在渲染图里画到哪个 RT：u_cloudInput.txt 里搜 "Ocean"/group 绘制顺序）。
- **Water 对象**（`sky-tools water <dir> <关卡>`）：遇境 1 个（#2615 中心(11.95,−0.69,−9.49)，约 13.7×1.8×13.4，maxDepth 3，renderSurface 1）、Prairie_Island 8 个（溪流/水池，含 waterType 2）。它们是局部水体（引擎海区盒 +0x1250 的来源），水面应该只在盒子范围内、高度=盒子顶面。目前我们只画了全图 y=0 的大海，这些小水体还没画。
- 九色鹿：仍需用户点选物件告诉名字（见 18:10 段）。

---

# 2026-11-16 18:10 官方海面已修好并开启

- **海面黑色的原因**：Ocean.frag 把颜色除以 `u_oceanBlendPow`（_2303 = x / blendPow，_2314 = 2000·spec / blendPow²），我们没设 → 0 → NaN；NaN 再传到自动曝光把整帧拉坏。引擎值：后处理对象 +0xB8 = 1.0（sub_141445490，特殊模式用 dword_141DCC778）。fill_frame 现在设 u_oceanBlendPow = 1。定位方法：调试时把 Ocean.frag 最后输出替换成"各中间量是否 NaN"再读像素（已撤掉）。
- 自动曝光对 NaN/inf 像素做了保护（按 1e-5 计）。
- viewport.rs `const OCEAN_ENABLED: bool = true;`（开关保留）。验证：$TEMP/cdp/w1.png（遇境，蓝紫海面带波纹）、w2.png（Prairie_Island，深蓝海面）。
- u_waterSimNorm 仍为黑（无水面模拟波纹/角色涟漪）；WaterSim pass 未做。u_opaqueQuarterDepth 在海面 pass 时为黑。
- **九色鹿**：把季节逻辑节点（IsInActiveSeason、SeasonQuestGiver、SeasonEndCompleted、OnSeasonPassPurchase、IfLevelBundleAvailable、VisitingVendor、ShowSeasonEnd）加成伪活动根（level.rs SEASON_ROOTS，名字 "@season:<Type>"，UI 显示"季节 · 当前季节"等），但在遇境里统计没有变化（63 条件 / 474 活动），说明九色鹿相关物件不是从这些节点连过来的、或者不是我们画的 LevelMesh/Beamo。**下一步需要用户在视口里点一下九色鹿物件，把属性面板显示的名字/模型名告诉我**，再用 `sky-tools find` 查引用链。
- sky-tools 新命令：`type <dir> <关卡> <类型>`（打印该类型所有对象字段）、`types <dir> <关卡>`（类型统计）、`disabled` 支持 SHOW_ENABLED=1。

---

# 2026-11-16 17:40 官方海面（Ocean）已实现但画成黑色——暂时关闭

- 遇境（CandleSpace #18）和 Prairie_Island 都有 SetOceanRender（autoStart=1, render=1）→ 水就是引擎的程序化海面（y≈0 地球球面）。
- 已实现：payload::OceanParams（worker 从 SetOceanRender 取 brightenOcean/useBlueTear/rippleSpeedScale/rippleAngle）；official::terrain_texture_images 在有海时加载 Ocean1_N；clouds.rs `draw_ocean` + `OceanGrid`（相机为中心 160×160、二次分布到 30km、贴地球曲面的网格，vec4 位置 + (0,1,0,0) 法线；PerObject vs: u_model=I、u_sectorSimple=0、u_waveUpdateTime=time；PerObject fs: specScale=1、brighten、blueTear、stopBlend=0、rippleAngle、rippleSpeed；采样 u_opaqueColor=场景颜色拷贝、u_opaqueDepth=深度拷贝、u_normalTex=Ocean1_N、u_probeCube=灰立方体，其余黑）。在 clouds.draw 里云之前画，画完重拷深度。required_shaders 加了 "Ocean"。
- **问题**：开启后海面整片黑色，并且自动曝光被拉坏（天空变黑、云过曝成白）——说明海面输出了极大值/异常值，或几何不对。**开关**：viewport.rs `const OCEAN_ENABLED: bool = false;` 改成 true 即可复现。
- 排查方向：①读 Ocean.frag 末尾 o_frag0 组成，看它是否输出压缩空间（1/(1+c/L)）或需要 alpha/特定混合；②u_waterSimNorm 绑黑可能导致法线异常——WaterSim pass（WaterSim/WaterSimReset，QuadFS）可以用官方着色器跑一个 rtWaterSimNorm；③u_opaqueQuarterDepth 现在是黑；④确认 u_sectorSimple 为 0 时 fs 第 805 行附近不会除零；⑤先关掉自动曝光测量（measure_luminance 跳过非有限/过大值）防止被单帧异常拉坏。
- 另一个待办：遇境里"活动物件"关掉后九色鹿等仍显示——这些物件可能既不在 ScheduledEvent 图里也不是 enabled=false（例如由 SeasonQuestGiver/季节系统按名字控制），需要用 `sky-tools find <dir> <名字> CandleSpace` 查九色鹿网格的引用链再决定归类。

---

# 2026-11-16 17:20 UI 悬浮磨砂 + F1

- 用户要求：UI 美化，F1 隐藏 UI，背景磨砂、边缘无线条、悬浮（不能拖动）、更直观。
- 已做：web/style.css 末尾"Floating glass layout"：3D 视口全屏（.editor > .viewport fixed inset 0），顶栏/左右面板/状态栏改为 fixed 悬浮卡片（rgba(16,18,22,0.52) + backdrop-filter blur(22px) saturate(150%)，圆角 14px，阴影，无边框）；视口角标/操作提示挪到左面板旁边并同样磨砂。viewport.rs keydown 增加 "F1" → 切换 #screen-editor 的 ui-hidden 类（带淡出位移动画）；操作提示加了"F1 隐藏界面"。截图 $TEMP/cdp/ui1.png、ui2.png。
- 待办（用户提出）：遇境（CandleSpace）也有水，去遇境找水（它的水可能是网格：WaterfallRipple_01 用 LitAlphaColorSoft，或 SetOceanRender/海面，见上面水面计划）；ui1 截图里遇境地面有一大片灰色半透明面片（可能是半透明预览物件，如 LightShaft/水面卡片，用预览着色画错了），待查；"更直观"的 UI 还可以继续：图层分组图标、当前地图大标题等。

---

# 2026-11-16 17:00 水面（官方 Ocean）逆向进行中

用户要求：先做官方水着色器（之前水一直不显示），再做场景 AO/阴影（例如衣柜里应该更暗）。
- 着色器：ShaderDefs.lua `Ocean`（group Ocean，Ocean.vert/.frag），`OceanMesh`（MODEL，group OceanModel）、`OceanNearSurfacePatch`、`OceanDark*`、`OceanFoamLine`（Blended）。`sky-tools spirv … 13f Ocean` 14 个变体全部转译通过。
- Ocean.vert 输入 a_position(vec4)、a_normal；PerObject u_model、u_waveUpdateTime；Ocean.frag 采样 u_probeCube、u_lightPRTex/CSTex、u_opaqueDepth、u_opaqueColor、u_opaqueQuarterDepth、u_waterSimNorm、u_normalTex（可能是 Ocean1_N.ktx），PerObject u_sectorSimple、u_useBlueTear、u_stopBlend、u_specScale、u_rippleSpeedScale、u_rippleAngle、u_brightenOcean。
- 关卡里没有海面网格：Prairie_Island 用 `SetOceanRender` 对象打开（autoStart=1, render=1, maxDepth=500, chopLimit=1.5, rippleSpeedScale=1, causticAttrib=(1,1,0,0)…；另一个 autoStart=0 的是事件用的）。海面网格由引擎程序化生成（按扇区，u_sectorSimple；绘制函数 sub_140DEDF60）。资源里只有 OceanNearSurfacePatch.mesh（贴近水面的补片）。
- 水面模拟对象（sub_140DE44A0 绑定）：+16 u_waterSimTerms、+32 u_waterSimTerms2、+48 u_waterSimTerms3、+64 u_oceanOffsetHeight（xyz 偏移，每帧按风速移动；w = 海面高度）、+636 u_underwater。高度（sub_140DE6E90 0x140DE7007）：`sub_140DE9D80(相机位置, &h)` 成功时 w = h + 相机.y，否则 w = 常量 dword_141E88C10。sub_140DE9D80 待逆（大概率按关卡数据查海面区域/高度）。
- **Ocean.vert 已读懂**：世界坐标 = u_model × a_position；近处（距相机 <40）加小波浪 sin((z·0.3 − x·0.4) + u_waveUpdateTime)·0.07；v_loc1 = normalize(世界坐标 − u_earthPosRad.xyz)（地球中心 (0,−640000,0)，半径 640000）→ **海平面 = 地球球面，y≈0**。PerObject(vs)：mat4 u_model、vec4 u_sectorSimple、float u_waveUpdateTime；PerObject(fs)：u_specScale、u_brightenOcean、u_useBlueTear、u_stopBlend、u_rippleAngle、u_rippleSpeedScale、u_sectorSimple（.x 是相机前方偏移距离，fs 第 805 行）。
- 引擎"简化海面"（sub_140DEDF60）：由相机视锥与海平面求交算出一个四边形 u_model（大小 dword_1421F4A24），u_sectorSimple = (x6, s·dword_141DDA004, dword_141DCC99C, 0)。没有完整逆完。
- 海面高度查询 sub_140DE9D80：遍历 +0x1250 起的若干有向盒（标志 +4759）作为海区，加 sub_140DEA140 波浪；无海区 → −10000（无海）。
- **实现计划（下一步直接照做）**：
  1. worker：关卡有 SetOceanRender 且 autoStart=1、render=1 → payload 带 ocean 参数（brightenOcean、useBlueTear、rippleSpeedScale、rippleAngle、chopLimit、maxDepth）。
  2. app：required_shaders 加 "Ocean"；ocean 开启时把 "Ocean1_N"（Images/Bin/BC/Ocean1_N.ktx）加入 terrain_texture_images 一起加载。
  3. clouds.rs draw 开头：拷深度 → 拷颜色到 Composite.opaque → 画海面（官方 Ocean 程序；CPU 生成以相机为中心、半径 ~20000、贴地球曲面 y=sqrt(R²−r²)−R 的网格，a_position=(x,y,z,1)，a_normal=(0,1,0,0)，u_model=单位阵，u_waveUpdateTime=time；采样 u_opaqueColor=opaque 拷贝、u_opaqueDepth=深度拷贝、u_normalTex=Ocean1_N、u_waterSimNorm=平坦/黑、u_probeCube=灰立方体；深度测试 GEQUAL 写深度，不写 alpha）→ 再拷一次深度 → 云 → 合成。
  4. viewport.rs 把 terrain_textures 传给 clouds.draw。
- 之后：用户要的"场景阴影/AO"（衣柜等室内应该更暗，现在全亮）——查官方着色器里 AO 来源：terrain 顶点 light0..2 烘焙光、MeshSh 的 u_lightShadowConsts/阴影图、可能的 SSAO pass。

---

# 2026-11-16 16:40 曝光 / 暗地图修复

- **原因**：很多地图（CandleSpace、Prairie_Island…）的环境数据本身很暗（夜晚/占位），游戏靠**自动曝光**提亮；另外编辑器总览镜头常在所有 EnvNode 体积之外，退回占位的 SetEnvDefault。
- **Environment::set_camera**：相机不在任何 enabled 体积里时，用最近的体积（最低 layer 优先，再按到盒子的距离）全权重替代默认环境。
- **曝光链路（已逆向，sub_141445490）**：u_postParams1.w = (1 − bloom)·0.25·曝光（qword_141DE64D0=0.25；曝光 = 后处理设置+0x24 × ambience+0x284，取 EnvNode exposure × 1）；u_postParams1.xyz = (bloomIntensity×amb+0x22C(初值0.2)×0.5 + amb+0x230)×曝光×(2.2,2.0,1.8)（泛光未做，置 0）。最终亮度 = 场景 × w / u_averageLum。u_averageLum = 后处理 +0x15C，从 +0x2C0DC 拷贝（LumFeedback 回读链路，SSBO，未逆完）。
- **自动曝光（近似，clouds.rs::measure_luminance）**：LumFeedback 用 SSBO，WebGL2 跑不了。改为：CompositeHDR 后把最终 HDR blit 到 64×64 RGBA16F，readPixels 回读，CPU 算对数平均亮度，换回场景单位（×averageLum/w），averageLum 每帧向它靠近 8%。**测量方式是近似**（引擎确切做法待逆）。算术平均会被亮云带偏（画面变暗），所以用对数平均。
- 验证：$TEMP/cdp/la2.png（Prairie_Island）、la3.png（CandleSpace）、la1.png（Dusk_PearlIsland）都正常明亮。

---

# 2026-11-16 16:15 云遮挡修正 / 天空条纹

- **场景 alpha 必须全部为 0（最终结论）**：FogUpsample 里 _1426 = mix(cloudFog, opaque, opaque.w·[云在不透明物前面])，最终 = mix(带雾不透明色, _1426, 云覆盖率)。opaque.w=1 的意思是"即使云在前面也显示这个表面"（给特殊物体用），普通地面/模型写 1 会让**云变透明、能看到后面的岛**（用户截图）。所以：清屏 alpha=0；整个场景绘制 color_mask 关 alpha（preview.rs 第 1 步开始关，第 5 步合成前恢复；official.rs 地形叠加也关）。16:00 那版"地形按权重写 alpha"是错的，已撤销。
- **地形云材质（80）**：材质表写的着色器是 `CloudSh`，但 ShaderDefs.lua 只有 `CloudShMesh`（Terrain.vert/.frag + CLOUD UNDULATE MESH，顶点输入与地形相同，外加 a_color）。**实验**：official::shader_for_material 把 CloudSh 映射为 CloudShMesh，a_color 用常量白（vertex_attrib4f）。结果岛底不再发黑、和体积云衔接自然。引擎实际映射未确认。
- 地形深度预通道排除只含材质 80 权重的三角形（official.rs build）。
- 半透明预览物件改到合成之前画；体积云生效后默认隐藏"天空"图层（游戏没有天空盒，天空颜色来自大气）。
- 验证截图：$TEMP/cdp/k1.png、k2.png（Prairie_Village，云正确遮挡岛屿，岛底被云包住）。

---

# 2026-11-16 15:40 环境体积 + 雾密度换算

1. **环境随相机变化（EnvNode 体积）**：关卡的 SetEnvDefault 往往只是占位值（Prairie_Village 是纯蓝/黄/红渐变、grassTint 纯黄）。真正的环境来自 **enabled=true 的 EnvNode**（其余 EnvNode 默认关闭，由活动/昼夜循环切换）。例：Prairie_Village #2752 layer 0 覆盖全图（sunY 60、sunInt 1.5、exposure 1.15、fogDensity 30、fogHeight 1、drawDistance 15000、atmosphereDensity 0.25），#1076/#1951/#4658/#8875 是 layer 2 的室内小体积。
   - 实现：worker 把 enabled EnvNode 的 transform/falloff/layer/全部 float 字段放进 `LevelPayload.env_volumes`（`payload::EnvVolumeData`）；`official::Environment::set_camera(cam)`：从 SetEnvDefault 开始，按 layer 从低到高，相机在盒子里（transform 把 −0.5..0.5 单位立方体映射到世界）时按 w = clamp(盒内到最近面的世界距离 / falloff, 0, 1) 插值所有字段。viewport 每帧调用；字段变了会清 ambience 缓存，AtmosphereTex 也会按新 tints 重建。
   - **注意：混合公式是从数据推断的，引擎的确切函数还没逆**（用户的朋友已经做了这个功能但只发来了编译后的 wasm，没源码；他的 wasm 里有 payload::EnvironmentVolume、sky_render::water/bloom/motion、sky_formats::motion，等他给源码再合并）。
   - `sky-tools env <游戏目录> <关卡>` 列出所有环境对象（ENV_FULL=1 打印全部字段）。
2. **雾密度换算（已逆向确认，sub_141937560 0x14193774B 起）**：ambience+0x204 = **fogDensity × 0.01**（dword_141DCC5CC），+0x208 = fogHeight（0 → 0.001，dword_141DCC750），+0x20C = drawDistance；+0xC0 = atmosphereDensity 原值。之前没乘 0.01，雾浓 100 倍。atmosphere.rs 的 CPU 积分用同一换算后的值。
3. 结果：Prairie_Village 草地亮绿、云海白、远处淡蓝大气，接近游戏（截图 $TEMP/cdp/ev3.png、ev4.png）。

**下一步**：岛屿背光面偏黑（阴影/环境光，查 MeshSh/RockFaceSh 的 u_probeCube、u_averageProbeColor 来源）；SkyboxCloud 预览层还画在场景里（顶部条纹），确认游戏是否画它；逆向 EnvNode 混合的确切函数；半透明层；自动曝光/bloom。

---

# 2026-11-16 15:30 雾合成链已接入

源码先按用户要求还原到 11:34 的 zip（另一个 AI 改坏的版本备份在 dist/broken-backup-20261116-1500/），然后做了：

1. **AtmosphereTex 完整移植**：`atmosphere.rs::atmosphere_texture`。第 y 行 = 第 y−1 行的 3 抽头模糊：v = 0.2·prev[x] + 0.4·(prev[|x−off−1|] + prev[右])，off = y>>2，右 = x+off+1（x+off ≥ 63 时 = 125−off−x，镜像）。权重 dword_141DCE714=0.2、dword_141DD9FA0=0.4，Sky.exe 0x141938D64。上传为 64×64 R11F_G11F_B10F（clouds.rs::atmosphere_texture）。
2. **修正 exp→exp2**：FogUpsampleHalf 里同一光学深度公式用 exp2，证明 `sub_141D9E9B0` = exp2f（`sub_141D9EC20` 才是 expf，用于渐变高斯）。atmosphere.rs 的 optical_depth / average_skybox / sky_radiance 已改 exp2。Prairie_Village 新值：sky (0.028,0.126,0.581) occl 0.970。
3. **官方雾合成链**（clouds.rs，模块注释有完整说明）：CloudFluffy 改画到 ½ 分辨率 rtCloudColor(RGBA16F)+dtCloudDepth(DEPTH32F，深度测试 ALWAYS)；然后
   FogUpsampleHalf（MRT：o0→motion，o1→cache[cur]，u_cloudCache=cache[prev] 乒乓）→ CloudBlur（u_fogTex=motion → blurred = u_cloudFog）→ 拷贝场景颜色 → FogUpsample（u_opaqueColor/Depth、u_cloudDepth、u_cloudFog、u_fogTex=清 0、u_alphaTex0/1=全 0、u_atmosphereTex）→ rtFullLdr → Fxaa → rtResolve → **CompositeHDR**（u_texFull=resolve，bloom/motionBlur=0）写回场景颜色 → 原官方 tonemap。
   - 关键发现：FogUpsample 输出是压缩空间 y = 1/(1 + c/averageLum)；解码在 **CompositeHDR**：HDR = (1/y − 1)·u_postParams1.w + bloom·u_postParams1.xyz。引擎后处理对象（sub_141432790）初始 averageLum = 1.0（+0x15C）；所以设 u_averageLum=1、u_postParams1=(0,0,0,1)。自动曝光会改 averageLum，未移植。
   - 渲染图顺序（cloud1/u_cloudInput.txt）：… FogUpsample → MotionGen/MotionDilate → Fxaa 或 TemporalAa（写 rtResolve）→ DepthOfField → MotionDownsample/MotionBlur → Bloom（BloomDownOld…）→ CompositeHDR → Tonemap。
   - u_fogTex.x 是内散射乘子（1+x），清 0 即中性（没有 FogVolume 的 Fog Gen pass）。u_alphaTex1.w=0 时关闭半透明层。
   - **场景 alpha 必须是 0**：FogUpsample 用 opaque.w 决定"云在前时是否显示不透明物"（mix(cloudFog, opaque, opaque.w·[云在前])），最终 = mix(带雾的不透明色, 云层, 云覆盖率)，天空像素覆盖率=1（天空颜色来自雾/大气）。所以清屏 alpha=0，场景绘制时 color_mask(…, alpha=false)；云/合成 pass 内临时打开。
   - u_oceanOffsetHeight.w 设 −1e6（编辑器里没有海洋；否则 y<−0.1 会走水下分支）。
   - 缺任一合成程序时回退为旧行为（CloudFluffy 全分辨率直接画进场景）。
4. 结果（Prairie_Village，截图 $TEMP/cdp/fg4.png）：云海柔和、无噪点，岛屿带大气雾，接近游戏。

**剩余问题 / 下一步**：
- 画面上方有一块暗青色 + 黑边区域（某个云 bin 附近），待查：可能是 SkyboxCloud 天空被合成覆盖（天空像素现在只显示雾的大气色）、或历史缓存/云深度边缘。引擎里 Skybox 组可能画在半透明层（u_alphaTex0/1），需要查 "Blended" pass 把哪些组画进 rtAlphaA/B。
- 半透明预览模型现在在合成之前画（被雾覆盖）——引擎是画进 rtAlphaA/B 再由 FogUpsample 合成。
- 自动曝光（averageLum）、bloom、Fog Gen（FogVolume）、TemporalAa 都没做。

---

# 解析成果总表（接手必读，2026-11-16 12:30 汇总）

> 这一节把目前**已经解析/逆向确认**的东西集中写在一处；下面的"最新进度"是按时间的流水记录，细节和证据在那里。
> 文件格式的字节布局另见 `docs/FORMATS.md`；代码位置都写在每条后面。
> 逆向环境：IDA 9 无头（idalib），数据库 `C:/Users/guqig/.local/re/Sky.exe.i64`（Sky.exe 的副本），脚本同目录：
> `xref_decompile.py <db> <输出目录> <字符串...>`（找字符串→引用函数→伪代码）、`dump_func.py <db> <输出目录> <ea...>`、
> `field_writers.py <db> <输出目录> 名=位移`（找读写某结构偏移的函数）、`disasm.py <db> <函数ea> <关键字> <条数>`、
> `callers.py <db> <ea>`、`execonsts.py <va...>`（读 .rdata 常量为 float）。逆向产出在同目录 `out/ out2/ cloud1/ cloud2/ atmo*/`。
> 铁律：画面着色 100% 来自官方 `.spv` 机器转译（`crates/sky-spirv`），不手写近似着色器；CPU 侧数据生成按 Sky.exe 逐条移植；游戏目录只读；不联网。

## A. 资源与文件格式（全部已实现、已在全部关卡上验证）
| 内容 | 结论 | 代码 |
|---|---|---|
| `.mesh` v0x20 | 多 LOD，LZ4 块，位置 10-10-10 打包，UV 16 位，蒙皮，32 位索引；flag 在 0x94 | `sky-formats/src/mesh.rs` |
| `.win.ref` | 着色器反射（UBO 成员偏移、采样器、属性语义） | `shader_ref.rs` |
| `Objects.level.bin`（TGCL） | 类型表 + 对象，字段值 Ref/Refs/Str/Pod/Structs | `tgcl.rs` |
| `BstBaked.meshes`（LVL0 v60/61） | 段表 GEO0 / LOD0 / METR | `baked.rs` |
| GEO0 | 地形：meshopt 顶点编码，步长 36（pos、snorm 法线、4 个材质 id+权重、light0..2），u8 块内索引，56 字节块记录 | `baked.rs`、`meshopt.rs` |
| **LOD0**（新） | 一个 LZ4 块（引擎缓冲 12 MiB，解压长度不固定）。① u32 网格数，每个 {u32 len, name, u32 hash, u32 parts, u8 shared, parts×{u32 verts, u32 bytes, (shared?12:12·verts) 字节, bytes 字节}}（网格烘焙光）；② u32 has_clouds；③ 云网格：i32 min_bin[3]、u32 dims[3]、u32 count、i16 coords[count][3]、u32 size[4]、4 段 LZ4（dist: count·r³ B；amb01: count·a³·8 B；amb2: count·a³ B；sparse_dist: dims积·2 B half）、f32 density_scale、u32 dist_res(=4)、u32 amb_res(=2) | `sky-formats/src/clouds.rs`；`sky-tools lod0 <游戏目录> <关卡>` |
| `.vol`（VOLU） | 3D 体积；边长 N 在 0x10C，体素从 0x1000 开始 | `vol.rs` |
| `.ktx` | KTX 1.1，BC7/BC4 直传 | `ktx.rs`、`sky-render/texture.rs` |
| `*Defs.lua` | Mesh/Image 别名、Shader 的 group/vs/fs/defines | `luadefs.rs`、`sky-assets/index.rs` |

## B. 关卡对象语义
- **LevelMesh**：resourceName、shaderName、transform、shaderParams、material、render、isCloud…；`enabled=false` 表示默认关闭、由逻辑打开（不能用来判断"活动"）。
- **Beamo / BeamoDecal** = 关卡几何件（神庙、栈桥、台阶等之前漏画的都是它）：transform + meshName + materialBstGuid（u32，等于某个 LevelMaterial 的 `bstGuid`，着色器/贴图/颜色从该材质取）。`level.rs::beamo_instances`
- **LevelMaterial**：material（地形材质枚举）、shaderName、useCustomShader、baseColor、shaderParams、bstGuid。
- **活动 / 季节**：从每个 `ScheduledEvent`（name = global_bloom、season_28、treasure_day_village、day_boat、mainstreet_cycle_*、quest_* …）沿所有 Ref/Refs 字段 BFS（不穿过别的 ScheduledEvent），到达的对象 = 该活动控制的物件。`level.rs::event_membership`。`enabled=false` 且不在任何活动图里的物件 = 伪活动 `@conditional`（任务/剧情/进度打开，其中也有常驻物件如遇境的门），UI 上是独立开关。
- **SetEnvDefault / EnvNode 字段偏移**（SetEnvDefault 注册表，`out/SetEnvDefault.txt`）：sunAngleY 48、sunAngleXZ 52、sunColor 64、grassTint 80、sunSize 96、sunInt 100、sunToMoon 104、moonPhase 108、sunEclipseSize 112、tintTop 128、tintMidTop 144、tintMidMid 160、tintMidBot 176、tintBot 192、atmosphereDensity 208、cheapFogEnabled 212、cheapFogNear 216、cheapFogFar 220、cheapFogLumReduction 224、cheapFogHeight 228、cheapFogHeightDensity 232、cheapFogTint* 240-304、fogDensity 320、fogHeight 324、(fog 距离默认 15000) 328、bloomIntensity 332、bloomOverbright 336、underwater* 352-392、exposure 396、PointLights 400、pointIntensity 416、undulationScale 420、fogVolumeIntensity 424。tint 默认值：Top (0.0707,0.2505,1)、MidTop (0.0707,0.6549,1)、MidMid (1,1,0.0707)、MidBot (1,0.3876,0.0707)、Bot (1,0.0707,0.0707)。
- 官方着色器分组（ShaderDefs.lua `group`）：Opaque、OpaqueTwoFace、OpaqueDepthEqual、AlphaTestOpaque、AlphaTestDepth、Motion、MotionTwoFace、Blended、BlendedWithBackfaces(Foreground)、BlendedBackfacesNoDepth、BlendedDepth、BlendedBackground、Decal、ObjectDecal、ObjectSkirt、Cloud、FogVolume、Ocean/OceanModel、Flowers、FlowerShadows、LensFlare、Flames、Sprites、Trails、Ghostly、Skybox、Pano、TerrainMats、PreCompute、DepthPrepass、Hud。

## C. 着色器转译与渲染约定（必须遵守，否则官方着色器结果不对）
- 变体用 `13f`；SPIR-V → GLSL ES 3.00 由自写的结构化反编译器完成（`sky-spirv`），UBO 绑定槽 = stage·8 + binding，名字取自 .ref。回归：`sky-tools spirv <游戏目录> 13f [过滤]`，现在 385/404 通过（19 个用 SSBO，WebGL2 不支持）。
- 裁剪 z 修正：顶点着色器末尾 `gl_Position.z = 2z − w`（Vulkan 0..1 → GL）。图像按 Vulkan 朝向渲染（第 0 行在上），最后呈现时翻转。
- `OpImageGather` 的 ConstOffset/Offset 必须保留（`spvGather(s, uv, c, ivec2 off)`），否则 CloudDepth 错。
- **深度 = 反向 Z + 无限远平面**（近处 1、无穷远 0）：CloudFluffy 用 `zNear/depth` 线性化、写 `gl_FragDepth = zNear/距离`。投影 `Mat4::perspective_infinite_reverse_rh` + y 翻转；清深度 0；深度测试 GREATER/GEQUAL；贴花 polygon_offset(+1,+4)；场景深度为 DEPTH_COMPONENT32F 纹理。`camera.rs::proj_vulkan_reverse`
- **u_sunDir = 光线行进方向**（= −指向太阳的向量；引擎 ambience+0x69430 = −dir(太阳角)）。所有官方着色器都用 `dot(N, −u_sunDir)`。指向太阳：`normalize(sin(xz)·cos(y), sin(y), cos(xz)·cos(y))`（角度来自 EnvNode sunAngleXZ / sunAngleY）。
- 全屏 pass（QuadFS.vert）：视线 = `u_projPlaneOrigin + U·uv.x + V·uv.y`，是"眼睛→视空间 z=−1 平面"的世界向量；uv(0,0)=左上：origin = R·(−tanX, tanY, −1)，U = R·(2tanX,0,0)，V = R·(0,−2tanY,0)（R = 相机旋转）。PerPass `u_viewportSize` 必须绑定真实缓冲。
- 色调映射：官方 `Tonemap_rec709_sRGB`，`u_lensLUT` 用 1×1 白（恒等），`u_lensDistortion.x=1`。`tonemap.rs`

## D. 地形
- 地形材质表 `sub_140F65D00`：每个材质枚举 → 着色器 + 贴图 + HSV 颜色，HSV→RGB 用 `sub_1400523F0`（色相单位弧度）再 pow 2.2。已全部导出到 `data/semantics.json → terrain.materials`（37 项，verified）。材质 80 = CloudSh，颜色 0.45626 灰。

## E. 天空
- 天空 = 关卡里的 **SkyboxCloud** 网格实例（SkyDomeFade 在 exe 里引用次数 0，弃用）。`sky.rs`
- `u_cloudNoise3D` = 运行时由 `CloudFluffy.vol` 生成（`sub_141492020`）：f=b/255·2−1；g=f·0.5+0.5；按 min/max 归一化；trunc(clamp·255.99)；x↔z 转置；64³ R8；范围≤1e-5 时全 255。`vol.rs::cloud_noise_3d`
- `u_cloudWindScrollSpace` += moveNoise.xyz，无风默认 moveNoise = (10,0,0)·dt·0.4，w = max(2.5, 0.001)。

## F. 体积云（CloudFluffy，已接入并验证）
- 数据：LOD0 云网格（见 A）。展开（`sub_141493390` + 辅助 `sub_14148EDA0/ED80/ED40/ED00`）：
  - 图集边长 A = ceil(sqrt(count+1))，tile 0 留空；bin i 的 tile = ((i+1)%A, (i+1)/A)。
  - `u_cloudSparse`：RG8 UNORM，尺寸 dims，存 tile 坐标（着色器 ×255）；**采样必须 NEAREST**。
  - `u_cloudSparseDist`：R16F（half），尺寸 dims（blob3）。
  - `u_cloudDist`：**R8_SNORM**（引擎格式 3；格式 2 才是 R8_UNORM），尺寸 (A·(r+1))²×(r+1)（blob0）。值饱和在 127(+1 外)/128(−1 内)，按 UNORM 读会出现空洞——这是之前空洞的原因。
  - `u_cloudAmb0/Amb1`：RGBA8，`u_cloudAmb2`：R8 UNORM，尺寸 (A·(a+1))²×(a+1)（blob1 每体素 8 字节拆成两张、blob2）。
  - 每个 tile 多存一圈边界体素：邻 bin 被占用则取邻 bin 的体素，否则夹到本 bin 边缘（为了三线性插值）。源体素下标 = lx + r·(ly + r·(lz + r·bin))；目标 = 图集 x=ax·(r+1)+lx, y=ay·(r+1)+ly, z=lz。
- uniform（`sub_141493390`、`sub_141492DC0`）：bin 边长 16（qword_141E54E40）；`u_cloudVoxelScales` = (16/r, 16/a, 1/(r+1), 1/(a+1))；`u_cloudBinMinWorld` = min_bin·16 + 0.5·16/r；`u_cloudBinRangeWorld` = dims·16 + 0.5·16/r；`u_cloudPackedBinDimInv` = 1/A；`u_cloudMat` = (材质 80 颜色, density_scale)；`u_cloudUndulationScale` = 1·[+0x413AC]（很可能来自 EnvNode undulationScale，未确认，现用 0）。
- 渲染图（"Cloud (Compute)" 设置函数，`cloud1/u_cloudInput.txt` 1150-1480 行）：① CloudDepth（DepthDownsample TO_QUARTER，5 次 gather 取 min）→ ¼ 分辨率；② CloudFluffySuperCoarse[Undulate] → ⅛；③ CloudFluffyCoarse[Undulate]（u_cloudInput=②）→ ¼；④ CloudFluffy[Undulate/InfiniteScroll]（u_cloudInput=③）→ 引擎是 ½ 分辨率 rtCloudColor + dtCloudDepth，全局绑定为 u_cloudColorMotion / u_cloudDepth；⑤ Half Composite：FogUpsampleHalf（u_fogTex、u_cloudCache=上一帧、u_atmosphereTex）→ rtMotionBlurred + rtCloudCache；⑥ CloudBlur；⑦ Composite：FogUpsample（u_opaqueColor/Depth、u_alphaTex0/1、u_cloudFog…）。
  - 我们的实现（`sky-render/src/clouds.rs`）：①-③ 一样；④ 全分辨率直接画进场景 FBO（输出 rgb + 0/1 命中，写深度，深度测试 GREATER）；⑤-⑦ 还没做。
- 云网格本身（烘焙云海 = 地形 extra 块，材质 80）在体积云生效后默认隐藏。

## G. 大气 / 环境光（ambience，已移植到 `sky-render/src/atmosphere.rs`）
- ambience 对象（`sub_141935860` 绑定 uniform，`sub_141937560` 每帧更新）：+0x20 = u_sunColor（u_atmosphereSunColor 是它的拷贝，所以两者相等）；+0x40/+0x44 太阳角；+0x48 = u_sunSizeIntMoonPhase(sunSize, sunInt, sunToMoon, moonPhase)；+0x70/+0x80/+0x90/+0xA0/+0xB0 = tintTop/MidTop/MidMid/MidBot/Bot（与 SetEnvDefault 默认值逐位一致，已确认）；+0xC0 = u_atmosphereDensity；+0x120 = 模式标志；+0x204 = u_fogDensityHeightDist（初值 1.0, 0.1, 15000）；+0x69430 = u_sunDir；+0x69980 = u_averageSkyboxColor；+0x69990 = u_averageSkyColor；+0x699A0 = u_averageSkyOcclusion；+0x69A30 = u_atmosphereSunColor；+0x69A40 = u_atmosphereSample；+0x69A50 = 64 项渐变表；+0x79A50 = AtmosphereTex 纹理对象；+0x79BC0 = 地球 (0,−640000,0, 半径 640000)（xmmword_141F6AC40）。
- **AtmosphereTex**：64×64 **R11G11B10F**（`sub_1400F4F80` 打包）。第 0 行：t=i/63（标志模式 t=sqrt），权重 w(c)=exp(−10·(c−t)²)，颜色 = ((w(1)+w(1.25))·tintTop + w(.75)·MidTop + w(.5)·MidMid + w(.25)·MidBot + (w(−.25)+w(0))·tintBot)/Σw，alpha 1。第 1..63 行是第 0 行的模糊（disasm 0x141938D64 起，未移植）。
- **256 方向表**（`sub_140099930`）：Hammersley，z = 2·radinv₂(i) − 1，φ = (2i+1)/256·π，x = r·cos φ，y = r·sin φ，归一化后 y=|y|。
- **u_averageSkyboxColor**（每帧、随相机位置）：对每个方向 d：h0 = max(15000, sqrt(max(0,|cam−C|²−R²)))；海拔 alt = |(cam−C)+d·h0| − R；p = cam + d·25000 但 y 换成 alt；v = p − cam；k = (0.000901684, 0.000901684/fogHeight)；光学深度 od = (atmosphereDensity, fogDensity)·(exp(−cam.y·k) − exp(−alt·k))·(|v|·0.000832548/带符号max(|v.y|,0.01))/k，NaN→64000，min 64000；相位 = ((d·指向太阳)·0.5+0.5)²·(−0.7) − 0.3；s = exp(相位·atmosphereSample·od.x)；在渐变表上 clamp(s,0,1)·64 线性插值；256 个平均。
- **u_averageSkyColor / Occlusion** = 256 方向 `sub_14193F9C0` 的平均（完整公式和常量见 `atmosphere.rs::sky_radiance` 注释）：Rayleigh 相位 0.4+0.4μ+0.2μ²、exp(−5·od.x)、exp(−20·od.y)、Mie m = 1/(sunToMoon·2000+200)、太阳项 (max(μ³−sunToMoon,0) + 3·skyboxAvg)·sunColor 等。
- **u_atmosphereSample** = (1 − n.y)⁵，n = normalize(1, max(0.05, 太阳高度 sin))。
- 预设覆盖：+0x79C00（默认 1.0）由逻辑节点 `sub_14081D290` 或按关卡名/剧情进度的曲线 `sub_14081A850` 写，触发时 tint 向硬编码 HSV 预设插值（常量列在下面流水记录里）；普通情况就是 EnvNode 的 tint。
- 实测 Prairie_Village：averageSky (0.022,0.110,0.523)、skybox (0.040,0.202,0.960)、occlusion 0.984。

## H. 还没解析 / 待办（按优先级）
1. 雾合成链 ⑤-⑦（FogUpsampleHalf → CloudBlur → FogUpsample）：需要 AtmosphereTex 纹理（含 1..63 行模糊）、u_averageLum（后处理 `sub_141432790` +348，自动曝光）、u_fogTex（Fog Gen = FogVolume 绘制）、u_alphaTex0/1（半透明层）、u_cloudFog。做完后云的抖动/远处雾/太阳方向过曝都会好。
2. CloudFluffy 变体选择（Undulate / InfiniteScroll，byte_14226A16C、+0x413AC）和风（sub_14122C700）。
3. 草叶 GrassBlade（非 SSBO 版需逆 CPU 生成）、FlowerPatch（179 个）、NPC 外观。
4. 遇境等地图里"默认关闭的物件"中哪些是常驻的（如门）——目前无法从数据区分，需要找打开它们的逻辑。

---

# 最新进度 — 2026-11-16（Claude 本轮，优先读这一节；下面的旧快照是上一轮的）

## 本轮结论：天空 = 关卡里的 SkyboxCloud，SkyDomeFade 弃用（已从 Sky.exe 判定）

证据（工具在 `C:/Users/guqig/.local/re/`，IDA 库 `Sky.exe.i64`；常用：`xref_decompile.py <db> <out> <字符串...>`、`ctx.py <db> <前> <后> <ea...>`、`dump_func.py`、`field_writers.py <db> <out> 名=位移`、`disasm.py <db> <函数ea> <关键字> <条数>`、`execonsts.py <va...>`、`vtable.py <db> <表地址> <项数>`）：
- SkyDomeFade 专属 uniform `u_skyColor/u_horizonColor/u_skyFadeOut/u_highCloudSpeed` 和名字本身在 Sky.exe 里出现 **0 次**；176 关卡 0 实例 → 引擎不画它。
- SkyboxCloud 的 `u_alphaMult/u_uvScroll` 在 exe 里；`u_cloudNoise3D` 是**引擎全局纹理**：`sub_141493390` 里 `sub_1400688D0(.., "u_cloudNoise3D", R14+262872)` 注册（同组 u_cloudDist、u_cloudAmb0..2、u_sineLUT、u_cloudVoxelScales）。

## 3D 噪声（上一轮"没有 3D 纹理"是错的：只查了 .ktx）
- `initial/Data/Tex3D/*.vol`：magic `VOLU`，v4，`0x10C` = 边长 N，u8 体素从 `0x1000` 开始。CloudNoise 128³、CloudFluffy 64³、PerlinNoise 32³。
- 引擎体积加载器 `sub_140E5F170`：名表 `off_141EEF6E0`（20 项；只有槽 0=PerlinNoise、槽 17=CloudFluffy 真读文件），数据指针存 loader+8·槽+96；`sub_140E5F530` 转换 `f = b/255·2 − 1`（常量 255.0/2.0/−1.0 已读出）。
- `u_cloudNoise3D` = 运行时 `CloudNoise3D`，CloudBarn 系统 Initialize `sub_141492020` 生成：源 = `*(loader+232)` = 槽 17 **CloudFluffy.vol**；`g = f·0.5+0.5`；求 min/max；range ≤ 1e-5 → 全 255；否则 `byte = trunc(clamp((g−min)/range,0,1)·255.99)`；**x↔z 转置**写入（dst[col·4096 + row·64 + slice]）；64³ R8。已实现：`crates/sky-formats/src/vol.rs`（`Volume::parse`、`cloud_noise_3d`）。
- `u_cloudWindScrollSpace`：`sub_141492DC0` 每帧 `+= velocity·dt·0.4`（`dword_14226A170 = 0.4`），CloudBarn 默认 noiseScrollVelocity = (10,0,0) → fill_frame 填 `(4t,0,0,0)`（inferred）。
- SkyboxCloud FS：噪声坐标 `(worldPos − u_cloudWindScrollSpace)·5e-5/64·6`；alpha = 顶点a × u_alphaMult × noise²×1.6 → SRC_ALPHA 混合。VS 读 u_sunColor、u_averageSkyColor、u_time、u_viewProj、u_model、u_uvScroll。

## 本轮代码改动（wasm 已编译通过；exe 还没打）
- `crates/sky-formats/src/vol.rs` 新增，`lib.rs` 加 `pub mod vol;`
- `protocol.rs`：`RequestBody::BuildCloudNoise{path}` → `ResponseBody::Volume{size,voxels}`；`worker.rs` 已实现。
- `crates/sky-render/src/sky.rs` **整个重写**：`SKY_SHADER = "SkyboxCloud"`；`OfficialSky::build(gl, prog, &[(MeshInstance, MeshData)], textures, noise_size, noise)`；每实例 mesh（pos stride16 + a_color u8@12 + a_uv half2）、u_model = transform、u_uvScroll/u_brightness/u_alphaMult/u_texture 来自 shaderParams；3D 纹理 R8 REPEAT LINEAR；远到近；无深度；SRC_ALPHA 混合。辅助：`sky_instances()`、`sky_textures()`。
- `app.rs` `load_official_terrain`：旧 SkyDomeFade 块换成 SkyboxCloud：请求实例 mesh（`idx.mesh_path`）、u_texture 贴图、`BuildCloudNoise{idx.volumes["cloudfluffy"]}`，再 build。
- `viewport.rs`：`s.draw(..., white)`；`preview.rs`：官方天空用独立相机 near=1 far=1e6。
- `official.rs` `fill_frame`：开头加 `u_cloudWindScrollSpace`。
- `data/semantics.json` 的 `sky` 段已重写为 SkyboxCloud（证据 + confidence + openIssues）。
- 补丁脚本 scratchpad 里的 `patch_skybox.py` 已执行过，**别重复跑**。

## 已验证（2026-11-16 10:20）
- wasm 编译通过，`dist/SkyEditor.exe` 已重打（2,222,080 B）并发给用户。
- 浏览器实测 Prairie_Village：控制台 `official sky: SkyboxCloud × 2`、`official terrain: 8 material draws`、`official tonemap`；画面里云穹已由官方 SkyboxCloud 画出，地形草地呈绿色（引擎材质表颜色生效）。云穹偏白 —— 主要因为 `u_averageSkyColor` 还是猜的（见下一步 3）。



## 下一轮从这里开始：移植 u_averageSkyColor（天空环境光）
函数 `sub_141937560`（伪代码已 dump：`C:/Users/guqig/.local/re/out/func_141937560.c`，约 2060–2290 行是这段）。结构：
- 一次性生成静态方向表 `unk_14295B350`（标志 `byte_14295C354`；前面那个 `_RAX += 32 … != 4096` 循环），256 个方向 × 16 B。
- 主循环 `_R14 += 16 … != 4096`（256 次）：每个方向做大气路径长度（sqrt(|p|²) − 半径）、`sub_141D9E9B0`（= expf）消光、Rayleigh 相函数 `(1+cos²)` 乘常量，按 0..63 插值索引查 64 项表 `_RSI = R14 + 432720 (+0x69A50)`，两路累加 → ×(1/256)（`dword_141EBDC70`）→ 写 `+0x69980`（u_averageSkyboxColor）和 `+0x69990`（u_averageSkyColor）。
- 依赖的渲染器字段（都要用 `field_writers.py` 追到写入者，最终应能映射到 EnvNode/SetEnvDefault 字段）：
  - `+0x79BC0`(vec3) / `+0x79BCC`(f32)：疑似地球中心 + 半径（u_earthPosRad = (0,−6360000,0,6360000)）
  - `+0xC0`、`+0x204`、`+0x208`：疑似大气标高/密度
  - `+0x69430`：u_sunDir（取反使用）
  - `+0x69A40`：强度（存到 var_1138，参与 Rayleigh 项）
  - `+0x69A50`：64 项颜色表（谁填的？大概率是太阳穿过大气的透射色 LUT）
  - 常量：`dword_141F6AC2C/30/34/38`、`dword_141DCC600`、`dword_141E3BE88`、`dword_141E68B70`、`dword_141DDA6E0`、`dword_141DCC5CC`、`dword_141EBDC70` —— 用 `execonsts.py` 读。
- 移植放在 Rust 侧（CPU 计算，属于数据生成不是着色器），结果写进 fill_frame 的 `u_averageSkyColor/u_averageSkyboxColor`，semantics.json 标 verified。

## 2026-11-16 10:30 追加：模型补全 + 镜头操作
- **漏画的模型 = Beamo / BeamoDecal**（关卡几何件：transform + meshName + materialBstGuid）。Prairie_Village 有 314 + 19 个。`materialBstGuid` 按整数读 = 某个 LevelMaterial 的 `bstGuid`（如 1006 = BstNode_1006 CLIFF），着色器/贴图/颜色从该材质取。
  - 代码：`sky-formats/src/level.rs` 新增 `LevelMaterial.bst_guid`、`beamo_instances(t, mats)`；`worker.rs` 的 instances = mesh_instances + beamo_instances。
  - 实测：Prairie_Village 实例 698 → 1031，不透明 546 → 860，贴花 4 → 23，0 失败；exe 截图里神庙、栈桥、立石、台阶都出来了。
  - 还没画的对象类（同一扫描得出）：FlowerPatch（179，程序化花丛）、VotableFlowerThresholdData（花头 mesh）、Npc.body（角色外观）、OpenInstrumentMenu.outfitName。
- **滚轮**：沿镜头朝向推拉（`viewport.rs` `on_wheel` 用 `cam.forward()`）。
- **右键转向**：按下时 `requestPointerLock()`（鼠标固定隐藏），松开 `exitPointerLock()`；`pointerlockchange` 丢锁时停止转向。
- exe 已重打（2,228,224 B）。

## 2026-11-16 10:40 追加：材质分类 + 活动物件显示/隐藏
- **活动归属**：`level.rs` `event_membership(t)` —— 从每个 `ScheduledEvent`（name = global_bloom / season_28 / treasure_day_village / day_boat / mainstreet_cycle_* / quest_* …）出发，沿所有 Ref/Refs 字段 BFS（不穿过别的 ScheduledEvent），到达的对象就是该活动控制的物件。`MeshInstance.events: Vec<u16>` 索引 `LevelPayload.events`（活动名表）。`enabled` 字段不可用（大量常驻物件也是 false），所以只用逻辑图。
- **渲染过滤**：`preview.rs` `Batch` 新增 `group`（ShaderDefs.lua 的官方 group）和 `events`；`PreviewRenderer` 新增 `hidden_groups`、`show_events`、`hidden_events`（按活动名存，切图后保留）；`batch_filter(level) -> BatchFilter`，绘制和 `pick()` 都走它。对象属于多个活动时，任一被隐藏即隐藏。
- **UI**（`app.rs` `render_layers`）：图层下面加「材质分类 · N」（可折叠，按实例数排序，中文名 · 官方 group 名）、「活动物件（季节 / 节日）」总开关、「活动列表 · N」（可折叠，每个活动一行，带中文提示前缀）。`#layers` 最高 46vh 可滚动。
- 实测 Prairie_Village：5 个材质组（Opaque 884 / Blended 106 / Decal 23 / BlendedWithBackfaces 11 / OpaqueTwoFace 5），18 个活动、428 个活动物件；关总开关绘制 62→54，单关 global_bloom（310）只隐藏花期装饰。
- exe 已重打（2,283,520 B）。

## 2026-11-16 11:30 体积云逆向（进行中，用户要求优先）
用户反馈：①「活动物件」关掉后遇境的门等常驻物件也没了 → 原因是我把 `enabled=false 且不属于任何 ScheduledEvent` 的物件归成伪活动 `@conditional`（`level::CONDITIONAL_EVENT`，worker.rs 打标签）。**用户要求先做云，再修这个**。修法待定：不要用 enabled 判定常驻；考虑去掉 @conditional 或改成默认不受总开关控制的独立行。
②用户发来 CloudNoise.vol / PerlinNoise.vol / CloudFluffy.vol（与游戏目录 MD5 相同）要求把云做好。

**云数据位置（已逆向+已验证）**：`BstBaked.meshes` 的 `LOD0` 段（一个 LZ4 块，引擎缓冲 12 MiB），格式见 `crates/sky-formats/src/clouds.rs` 头注释（sub_141011440 读取）。展开成 6 张 3D 纹理的逻辑（sub_141493390 + 辅助 sub_14148EDA0/ED80/ED40/ED00）已移植为 `CloudGrid::from_baked` / `build()`：
- u_cloudSparse RG8 dims（图集 tile 坐标，(i+1)%A, (i+1)/A，A=ceil(sqrt(count+1))）
- u_cloudSparseDist R16F dims（blob3）
- u_cloudDist R8 (A·(r+1))²×(r+1)，r=dist_res=4（blob0）
- u_cloudAmb0/Amb1 RGBA8、u_cloudAmb2 R8，(A·(a+1))²×(a+1)，a=amb_res=2（blob1 每体素 8B 拆两张，blob2）
- 边界体素：邻 bin 被占用则取邻 bin，否则 clamp 到自身边缘。
- 验证：`sky-tools lod0 <dir> <Level>`，Prairie_Village/CandleSpace/Dawn 三张图 4 段 LZ4 解压长度与公式完全一致。
**uniform（sub_141493390 / sub_141492DC0）**：
- u_cloudVoxelScales = (16/r, 16/a, 1/(r+1), 1/(a+1))；bin 边长 16（qword_141E54E40=16.0）
- u_cloudBinMinWorld = min_bin·16 + 0.5·(16/r)；u_cloudBinRangeWorld = dims·16 + 0.5·(16/r)
- u_cloudPackedBinDimInv = 1/A
- u_cloudMat = 地形材质表 sub_140F65AD0(…, 80)+0x50 的颜色（材质 80），w = density_scale（LOD0 尾部 f32，取反如果 a1+13 标志）
- u_cloudUndulationScale = 1.0 × [+0x413AC]（来源未查）；u_cloudWindMoveNoise = (风向量+…)·dt·0.4，w = max(2.5, 0.001)；u_cloudWindScrollSpace 累加 moveNoise.xyz
**渲染链（sub_14xxxx “Cloud (Compute)” / u_cloudInput.txt 1150-1480 行）**：
1. Quarter Depth：CloudDepth(DepthDownsample TO_QUARTER) u_opaqueDepth → rtOpaqueQuarter(1/4)
2. CloudFluffySuperCoarse[Undulate] → rtCloudQuarter(1/8)
3. CloudFluffyCoarse[Undulate]，u_cloudInput=rtCloudQuarter → rtCloudHalf(1/4)
4. Cloud/Semi-opaque：CloudFluffy[Undulate/InfiniteScroll]，u_cloudInput=rtCloudHalf → rtCloudColor(1/2, fmt23) + dtCloudDepth(写 gl_FragDepth)；全局绑定为 u_cloudColorMotion / u_cloudDepth
5. Half Composite：FogUpsampleHalf(u_fogTex=rtFogHalf, u_cloudCache=上一帧) → o0 rtMotionBlurred, o1 rtCloudCache；Half Blur：CloudBlur；Composite：FogUpsample(u_fogTex, u_alphaTex0/1, u_cloudFog, u_opaqueColor/Depth, u_atmosphereTex) → 最终
- 以上着色器全部能被我们的转译器转成 GLSL ES 3.00 且校验通过（`sky-tools spirv <dir> 13f CloudFluffy|FogUpsample|CloudDepth`）。
- 现在画面上的大白团 = 云网格被当成普通模型画了；接入后应隐藏这些 isCloud 网格 / 烘焙云海。
**已完成（2026-11-16 11:00，exe 已发）**：
- `sky-render/src/clouds.rs` `OfficialClouds`：上传 6 张 3D 纹理 + CloudNoise3D；每帧：拷贝场景深度 → CloudDepth(¼) → SuperCoarse(⅛) → Coarse(¼, u_cloudInput) → CloudFluffy 直接画进场景 FBO（深度测试 GREATER，写 gl_FragDepth）。引擎是半分辨率+上采样，这里全分辨率，同一着色器。
- worker `BuildClouds{path}` → `ResponseBody::Clouds(Option<Box<CloudTextures>>)`；app.rs 在 load_official_terrain 末尾构建；viewport.rs 把 `official_clouds` 闭包传给 `PreviewRenderer::draw`（第 6 个参数，在贴花之后、半透明之前调用）。
- **整个渲染器改成引擎的反向 Z + 无限远**（CloudFluffy 用 `zNear/depth` 线性化，写 `gl_FragDepth = zNear/dist`）：`Camera::proj_vulkan_reverse/view_proj_reverse_gl`，`official::proj_vulkan` 同步；清深度 0；深度测试 GREATER/GEQUAL；贴花 polygon_offset(+1,+4)；场景深度改为 DEPTH_COMPONENT32F 纹理（`SceneTarget.depth`）。
- `fill_frame` 新增 `u_projPlaneOrigin/U/V(+Old)`：QuadFS.vert 用 origin+U·uv.x+V·uv.y 作视线（视空间 z=-1 平面上的眼相对向量，uv(0,0)=左上）。
- 转译器修复：`OpImageGather` 的 ConstOffset/Offset 之前被丢掉（CloudDepth 5 次 gather 变成同一个 2×2）；现在 `spvGather(s, uv, c, ivec2 off)`。回归 385/404（19 个是 SSBO，WebGL2 不支持，原本就失败）。
- u_cloudInput 目标用 RGBA32F + LINEAR（有 OES_texture_float_linear 时），引擎对它是带过滤采样。
- 体积云生效后默认隐藏「云海（烘焙）」预览层（仍可手动打开）。
- 活动开关修正：`@conditional` 改成独立一行「默认关闭的物件（任务 / 剧情 / 进度）」，默认显示，**不受活动总开关控制**（`preview::batch_filter` 与 `render_layers`）；活动总开关只管 ScheduledEvent 图里的物件。
- 实测：Prairie_Village / CandleSpace / Dawn 体积云都正确出现在原云网格位置，CandleSpace 带蓝调、Dawn 暖色。

**大气 / 雾逆向（进行中，2026-11-16 11:20）**：体积云去噪必须走引擎的 FogUpsampleHalf（时间累积 u_cloudCache + 重投影 u_viewProjOld）→ CloudBlur → FogUpsample，而它们依赖大气系统：
- `sub_141935860`（Ambience 系统，与 u_averageSkyColor 同一对象）绑定：u_averageSkyColor +0x69990、u_averageSkyboxColor +0x69980、u_atmosphereSunColor +0x69A30、u_atmosphereSample +0x69A40、u_atmosphereTex = `AtmosphereTex` 64×64（fmt 20，+0x79A50 处的纹理对象）、u_averageSkyOcclusion +0x699A0、u_probeSh* 等。任务：AmbienceInit sub_14193CF90 / AmbienceRays sub_14193E270 / AmbienceDone sub_14193E560。
- AtmosphereTex 由 `sub_141937560` 第 1699-1960 行生成（参数块 +0x60..+0x130 共 208 字节变化时才重算）：第 0 行 64 项，t=i/63（+0x120 标志=1 时 t=sqrt(i/63)），7 个高斯权重 w=exp(-10·(c−t)²)，c = -0.25, 0, 0.25, 0.5, 0.75, 1.0, 1.25；颜色 = ((w(1)+w(1.25))·C[+0x70] + w(.75)·C[+0x80] + w(.5)·C[+0x90] + w(.25)·C[+0xA0] + (w(-.25)+w(0))·C[+0xB0]) / Σw，alpha=1；同时存到 +0x69A50 的 float4 表；标志模式用 C[+0xD0..+0x110]。第 1..63 行是第 0 行的模糊（disasm 0x141938D64 起，宽度与行号有关，未译完）。FogUpsampleHalf 只采样第 0 行（uv=(exp2(..),0)）。
- 5 个渐变色 C[+0x70..+0xB0] 是**引擎硬编码 HSV 预设**（sub_1400523F0 = HSV→RGB，色相单位是弧度），每帧向目标 lerp（因子 = min(rate,1) 或 clamp([+0x79C00],0,1)），func_141937560.c 第 990-1200 行。普通模式第一组：B0=HSV(6.2832,0.628,0.265)、A0=HSV(5.8499,0.414,0.272)、90=HSV(6.2832,0.593,0.563)、80=HSV(5.8499,0.103,0.476)、70=HSV(6.2832,0.400,0.435)；条件满足（xmm10>1）时再向第二组 lerp（因子 clamp(xmm9)）：B0=(6.2832,0.531,0.735)、A0=(6.2832,0.538,0.612)、90=(6.1099,0.321,0.728)、80=(6.0665,0.241,0.290)、70=(6.2832,0.421,0.688)。标志模式(+0x120==1) 在第 700-930 行，另一套常量（dword_141F6ABA0.. 等）。**待查**：+0x79C00、xmm9/xmm10、+0x120 标志分别是什么（时间/天气/关卡状态），以及 sub_1400F5460 写纹理的格式。

- 补充（11:40）：AtmosphereTex 像素格式 = **R11G11B10F**（sub_1400F5460→sub_1400F4F80 是 float→11/11/10 位浮点打包）；第 0 行 64 texel，每 texel 4 字节。
- `+0x79C00`（预设混合因子，默认 1.0）由逻辑节点 sub_14081D290（node+0x28 浮点）和按关卡名/剧情进度的曲线 sub_14081A850 写；+498684 标志=节点触发。预设分支（第 680-1260 行）都是"触发时覆盖"；**普通情况下渐变色来自哪里尚未确认**，最可能是 EnvNode 的 5 个 tint（EnvNode 字段偏移：sunAngleY 48、sunAngleXZ 52、sunColor 64、grassTint 80、sunSize 96、sunInt 100、tintTop 128、tintMidTop 144、tintMidMid 160、tintMidBot 176、tintBot 192、atmosphereDensity 208、cheapFog* 212-304、fogDensity 320、fogHeight 324、bloom* 332/336、exposure 396、pointIntensity 416、undulationScale 420、fogVolumeIntensity 424）。假设：C[+0x70]=tintTop(t≈1) … C[+0xB0]=tintBot(t≈0)。注意 EnvNode 有 undulationScale → 可能就是 u_cloudUndulationScale 的来源（+0x413AC）。
- u_atmosphereSunColor = [ambience+0x20]（vec4，预设分支里向 HSV(dword_141F6AB64..6C) lerp；普通来源未确认）。
- u_atmosphereSample = (1 − n.y)^5，n = normalize(1, max(dword_141DD9F44, dir.y))，dir = sub_140D72820(ambience+0x40·π/180, +0x44·π/180)（太阳角度）；同处还写 +0x69430 = −dir、+0x699A8。
- u_averageLum 来自后处理 sub_141432790（+348），自动曝光平均亮度。

- **已确认（11:50）**：ambience +0x70/+0x80/+0x90/+0xA0/+0xB0 = EnvNode tintTop/MidTop/MidMid/MidBot/Bot（引擎初始默认值 xmmword_141F19490.. 与 SetEnvDefault 的 Tool_DefaultValue 逐位一致）。所以 **AtmosphereTex 第 0 行 = 关卡 5 个 tint 的高斯垂直渐变（t=0 tintBot → t=1 tintTop）**。ambience +0x20 绑定为 u_sunColor，且 u_atmosphereSunColor = +0x20 的拷贝 → **u_atmosphereSunColor = u_sunColor**；+0xC0 = u_atmosphereDensity；+0x204 = u_fogDensityHeightDist（3 个 float）；+0x48 = u_sunSizeIntMoonPhase；+0x69430 = u_sunDir。
- CloudFluffy 用了 8 次 u_averageSkyColor（云的环境光）→ 现在是猜值，云偏白和它有关；FogUpsample/Half 用 atmosphereDensity/Sample/SunColor、averageSkyboxColor、averageLum、cheapFog、fogDensityHeightDist、sunSizeIntMoonPhase。
- 平均天空色（func_141937560.c 2040-2300 行）：256 个方向（静态表 unk_14295B350，第 ~2000-2079 行生成，32B 步长，含 normalize；v840 标志时 y 取 |y|），相机位置 cam=sub_140039F80(a4)。
  - 天空盒平均（→ +0x69980 u_averageSkyboxColor）：地心 C=[+0x79BC0]、半径 R=[+0x79BCC]；h0=max(dword_141DDA6E0, sqrt(max(0,|cam−C|²−R²)))；对每个 d：far=cam+d·C2C(dword_141F6AC2C)，其 y 换成 |(cam−C)+d·h0|−R（海拔）；v=far−cam；k=(C30, C30/[+0x208])（dword_141F6AC30）；opt=(exp(−cam.y·k)−exp(−alt·k))·([+0xC0],[+0x204])·(|v|·C34/max(|v.y|,0.01) 带符号)/k，min C38，NaN→C38；phase=((dot(d,−sunDir)·0.5+0.5)²·E68B70+E3BE88)·atmosphereSample；s=exp(phase·opt.x)（sub_141D9E9B0），clamp(DCC620,1)·63 → 在 +0x69A50 表线性插值（alpha=1）；累加 ×EBDC70(1/256)。
  - 天空色平均（→ +0x69990 u_averageSkyColor，w → +0x699A0 u_averageSkyOcclusion）= Σ sub_14193F9C0(...) 的输出 ×1/256（**还没反编译 sub_14193F9C0**）。

- **已移植（12:10，exe 已发）** `sky-render/src/atmosphere.rs`：ramp（AtmosphereTex 第 0 行）、256 方向 Hammersley 表（sub_140099930：z=2·radinv₂(i)−1，φ=(2i+1)/256·π，x=r·cos，y=r·sin，再 y=|y|）、average_skybox、sky_radiance（sub_14193F9C0 全部常量见代码注释）、atmosphere_sample；地球 = (0,−640000,0,640000)（xmmword_141F6AC40）。`Environment::ambience(cam)` 按相机位置缓存；fill_frame 现在写 u_averageSkyColor/Skybox/Occlusion、u_atmosphereSample/SunColor/Density、u_fogDensityHeightDist=(fogDensity, fogHeight, 15000)、u_sunSizeIntMoonPhase=(sunSize, sunInt, sunToMoon, moonPhase)、u_earthPosRad。
- **修了一个大 bug**：引擎 u_sunDir = 光线行进方向（−指向太阳），所有官方着色器用 dot(N, −u_sunDir)；之前传的是指向太阳 → 光照反了。现在 fill_frame 写 −env.sun_dir()。
- Prairie_Village 实测：averageSky (0.022,0.110,0.523)、skybox (0.040,0.202,0.960)、occlusion 0.984、sample 0.004（旧猜值 (0.17,0.25,0.33)）。云的阴影面变成蓝色天光。
- 未完成：AtmosphereTex 第 1..63 行（模糊）未移植，纹理本身还没上传（FogUpsample 链需要时再建，格式 R11F_G11F_B10F）。

- **12:20 修复云空洞的主因（已编译，exe 正在打包验证中）**：用户截图显示近处云大片硬边白块+空洞。查明：`u_cloudDist`（CloudPackedDistGrid）引擎格式 3 = **R8_SNORM**（格式 2 = R8_UNORM，用于 1×1 回退）。数据直方图：值集中在 127（93 万）和 128（82 万）= SNORM 的 +1/−1 饱和两端（外部/内部）；之前按 UNORM 上传，两者都≈0.5，内外分不清 → 空洞/硬块。改法：`clouds.rs` 里 dist 用 `R8_SNORM, RED, BYTE` + `js_sys::Int8Array`（bytemuck::cast_slice u8→i8）上传；`sky-tools lod0` 增加了 dist 直方图输出。其余格式核对：sparse=RG8 UNORM（着色器 ×255）、sparseDist=R16F（回退值 0x5640=100.0）、amb0/1=RGBA8、amb2=R8 UNORM。
- 已核对 SuperCoarse 着色器逻辑与数据布局一致：sparse uv = (floor((p−binMin)/16)+0.5)·16/binRange（sparse 必须 NEAREST）；图集 uv = (sparse.xy·255 + frac·(1−vs.z) + 0.5·vs.z)·packedInv；空 bin 判定 x+y==0，用 sparseDist·0.8 跳步，命中阈值 |t|·像素锥角 + moveNoise.w·1.4。
- **✅ 已验证（12:25，exe 2,351,616 B 已发）**：改成 R8_SNORM 后 Prairie_Village 近景云海平滑连续、无空洞、无硬边白块，岛屿从云里露出，和游戏观感一致（截图 $TEMP/cdp/sn2.png）。抖动噪点也基本看不出来了。下一步：FogUpsampleHalf/CloudBlur/FogUpsample 雾合成（远处云的大气雾、太阳方向过曝）；AtmosphereTex 1..63 行模糊。
- （旧）验证方法：打开 exe → Prairie_Village → 看总览和钻进云里是否还有空洞（截图对比 cs4/sn1/sn2）。若仍有空洞，检查：u_cloudInput 是否应 NEAREST（引擎 sub_14009BF00 第 4 参数=1 含义未知）、scrollSpace.w（=2.5+sub_141494E50 输出 v86，未逆）。

**体积云剩余问题 / 下一步**：
1. 抖动噪点和近距离空洞：引擎靠 Half Composite（FogUpsampleHalf：u_cloudColorMotion=rtCloudColor、u_cloudDepth、u_cloudCache 上一帧、u_fogTex）+ CloudBlur + Composite（FogUpsample）消掉。要按引擎改成：CloudFluffy 画到半分辨率 rtCloudColor+dtCloudDepth，再走这三步。FogUpsample 还需要 u_atmosphereTex（PreCompute 组生成）、u_alphaTex0/1（半透明层）、u_cloudFog。
2. 太阳方向过曝：缺雾/大气合成 + u_averageSkyColor 仍是猜的（sub_141937560 待移植）。
3. Undulate/InfiniteScroll 变体选择条件（byte_14226A16C、+0x413AC 来源）未逆。
4. u_cloudWindMoveNoise 用的是无风默认值。

## 下一步
1. （已完成）
2. （已完成）
3. 天空剩余：`u_averageSkyColor` 仍是猜的。引擎在 `sub_141937560` 对 256 方向做大气散射积分（写 `+0x69990` 天空均值、`+0x69980` skybox 均值；64 项表 + exp + Rayleigh 相函数 (1+cos²)）→ 移植这段 CPU 代码即可得确定值。
4. 草叶：官方 `GrassBlade`（非 SSBO 版）需逆 CPU 草叶生成。

---

# 进度快照 — 2026-11-16 00:45

> 给下次接着干的自己（和用户）看。按「已完成 → 当前卡点 → 下一步」排，不写流水账。
> 上一个会话（Claude）的历史在 `docs/ARCHITECTURE.md` 和 `docs/FORMATS.md` 里；本文件只覆盖最近这一轮。

---

## 一句话现状

官方 `.spv` 驱动的链路已经全部打通：**地形 + 程序化天空 + 色调映射**三段都是机器转译的官方着色器在跑，画面已经有了游戏那种色调层次。剩下的偏差几乎全部集中在**天空颜色还没校准**，以及**草叶层还没画**这两件事上。

---

## 这一轮做完的（按时间）

### 1. 环境节点改用 `SetEnvDefault`

`crates/sky-editor/src/worker.rs:227` 原来取"体积最大的 EnvNode"，结果 Prairie_Village 选中了一个 `sunAngleY=11°、sunInt=0.5` 的傍晚氛围节点。现在优先取 `SetEnvDefault`（找不到才回退到体积最大的 EnvNode）。

Prairie_Village 的 `SetEnvDefault`（`BstNode_5270`）真实值：

```
sunAngleXZ=-100.0  sunAngleY=65.0  sunInt=1.0  sunSize=1.0
exposure=1.0  atmosphereDensity=1.0  fogDensity=1.0  bloomIntensity=0.1
tintTop=(0, 0.0707, 1)      tintMidTop=(0, 0.4563, 1)
tintMidMid=(1, 1, 0)        tintMidBot=(1, 0.2176, 0)   tintBot=(1, 0, 0)
sunColor=(1,1,1)  pointColor=(0,0,0)  grassTint=(1,1,0)
```

同一关卡的 `DayEnd` / `DayHubCave` 用的是**完全相同**的 tint 色带 —— 说明 tint 是"美术调色带"，不是逐关卡手调的最终天空色。

> **踩过的坑**：`EnvNode`/`SetEnvDefault` 的 Pod 字段要用 `struct.unpack('<4f', raw[:16])` 解。用 `tgcl.pod_as()` 拿到的是字节，会读出一堆假的整数（曾误报 `sunAngleY=65` 是十六进制误读，实际上它就是 65.0 —— 但同一批数据里别的字段确实被读错了）。

### 2. 官方 `SkyDomeFade` 程序化天空接上了

新文件 `crates/sky-render/src/sky.rs`（244 行）。关键事实（都是从转译产物里读出来的，不是猜）：

- **frag 完全不读 varying**。`grep -n "v_loc" SkyDomeFade.frag` 只有 8 行声明，函数体一次都没用。天空完全由 `gl_FragCoord + u_viewProjInv + u_eyePos` 算出 → 本来可以用全屏三角形画。
- 但 **vs 要用 `u_model` + `u_viewProj` 变换 `a_position`**，所以实际做法是：一个半径 `cam.far/2`、圆心在相机位置的球，24×48 段。
- frag 输出 **两个 attachment**（MRT）：`o_frag0` = 天空颜色（a = `1 - u_skyFadeOut`），`o_frag1` = `vec4(max(log(20.0/gl_FragCoord.w)*20.298872, 0.0), 0, 0, a)`。
- 天空渐变公式（frag 4293-4301 原文）：`mix(u_horizonColor, u_skyColor, vec3(pow(clamp(dir.y,0,1), 1.0/max(1.6*(1+u_horizonFalloff),0.05))))`。
- 太阳：`u_useEnvSun>0.5` 时用 `u_sunAngles`（**角度制**）重建 `normalize(vec3(sin(rad(xz))*cos(rad(y)), sin(rad(y)), cos(rad(xz))*cos(rad(y))))`；否则 `normalize(-u_sunDir)`。

`crates/sky-render/src/official.rs` 的 `Environment` 相应扩展：`sun_dir()` 改成上面那条官方公式（旧的 `y.cos()*xz.cos()` 是错的），新增 `sun_angles()/sun_size()/sun_intensity()/exposure()/tint(name)`。

> **踩过的坑**：模型矩阵写成 `scale * translate` 会把球心推到几十公里外，天空完全不可见（截图里开关天空的像素差只有 826/1271928）。正确顺序是 `translate * scale`。

### 3. 官方 `Tonemap_rec709_sRGB` 接上了

新文件 `crates/sky-render/src/tonemap.rs`（232 行）。`crates/sky-render/src/target.rs` 加了 LDR 目标（RGBA8）+ `BLIT_FS` 纯拷贝，`present()` 多一个 `tonemapped: bool`。

**这是让画面看起来"对"的关键**：之前只做 clamp + sRGB，HDR 亮部直接被截平，所以天空是一片死白。

> **踩过的最贵的坑**：tonemap 一开始全黑，`draw_arrays` 返回 `1282 = GL_INVALID_OPERATION`。逐个排除（采样器绑定、UBO 绑定、图元类型、FBO 完整性都试过）后定位到：**官方 vert 读 `PerPassUniforms.u_viewportSize`，而这个块从来没绑过 buffer。GL 规定程序里被静态使用的 uniform block 若没有有效 buffer，draw 直接拒。** 修法是给 `OfficialTonemap` 加 `pass_buf`/`pass_data`，写 `u_viewportSize=[w,h,1/w,1/h]` 并在绑定循环里处理 `"PerPassUniforms"`。
>
> 另外两个坑：`u_lensDistortion.x` 缩放的是 lens LUT 前的 y 偏移，设 0 会把所有行塌成一条扫描线（保持 1）；`u_lensLUT` 是**恒等**查找表，黑色 LUT 会把每个像素拉到 HDR 图正中心，必须给白色 1×1（`App.white`）。

这三条已经写进 `tonemap.rs` 的文件头注释，防止以后重犯。

### 4. `data/semantics.json` 新增 `sky` 和 `tonemap` 两段

顶层 keys 现在是 `_doc, shaderVariant, terrain, frame, sky, tonemap`。每一项都带 `confidence: verified | inferred | guess`，非 verified 的尽量写 `_why`。

---

## 当前卡点（明天从这里开始）

### A. 天空颜色未校准 —— 最影响观感

`data/semantics.json` 里 `sky.u_skyColor` / `u_horizonColor` 现在还是 `weight: 0.0`，语义是"从白色混向 tint 色带 0%"，也就是**纯白**。两个极端都试过，都不对：

- `weight: 1.0`（直接用 `tintTop` = `(0, 0.0707, 1)`）→ 天空是**饱和青 (0,180,255)**
- `weight: 0.0`（纯白）→ 天空**一片死白**

结论：tint 是美术调色带（还要再过一遍曝光和 tonemap），当绝对颜色用必然出错。**必须给字面线性 RGB**，并且要按官方 tonemap 曲线反解，不能直接拿参考帧的 sRGB 值填。

已经有可用的工具（`/tmp/tm.py`，实现了完整的 tonemap 数值模型，包含 shoulder 曲线、黑位、指数压缩、sRGB 编码）。已知反解结果（`u_tonemapParams.x = 1.0`，即 `_1510 = 1`）：

| 参考帧目标 sRGB | 需要的线性 HDR 值 |
|---|---|
| `(100,180,235)` 深蓝 | `(0.133, 0.610, 1.780)` |
| `(140,205,246)` 天顶 | `(0.304, 0.944, 2.554)` |
| `(190,245,253)` 淡青 | `(0.724, 2.450, 4.070)` |
| `(200,245,253)` 地平线 | `(0.862, 2.450, 4.070)` |

参考帧的逐行像素采样（`/tmp/ref_frames/f_030.png`，Morning，1920×1080，取每行中位数）：

```
y=5    (215,217,229)   ← 顶部云带
y=85   (190,245,253)   ← 天顶-上部清澈区
y=145  (104,180,234)   ← 蓝
y=205  (131,210,247)   ← 主天空
y=285  (119,196,242)
y=305  (113,176,183)   ← 接近地平线/海面
```

### B. 关于"这个游戏好像没有天空" —— 待澄清但已有强证据

用户提出游戏可能没有程序化天空。核查结果：

- `SkyDomeFade` 在 `Sky.exe` 字符串表里 **count = 0**；全 176 个关卡里 **没有任何 `SkyDomeFade` 网格实例**；只有 `resource.manifest` + `ShaderDefs.lua` 提到它（`group = "Blended"`，`toolExport = true`）。
- 关卡里真正的天空盒是 `SkyboxCloud`（`group = "Skybox"`），Prairie_Village 里只有 2 个实例：
  - `BstNode_803` / `CloudSkyDome_03` / scale `(3.1, 2.1, 3.1)` / pos `(346, 327, -399)`
  - `BstNode_840695925` / `DistantClouds_02` / scale `(1,1,1)` / pos `(-5253, 13997, 1431)`
- 全 176 关卡也只用了 17 次 `SkyboxCloud`（Storm / StormEnd / StormStart 各 4，DayEnd、Prairie_Village、RainShelter、Dawn_TrialsEarth 各 1~2）。
- `SkyboxCloud.frag` 需要 `sampler3D u_cloudNoise3D`。**但全 716 个 `.ktx` 里 3D 纹理数量为 0** —— 没有可用的 3D 噪声体积纹理。

**结论**：更可能的解释是 —— 光遇的"天空"主要是 `SkyboxCloud` 那两层**大尺度云穹网格**（远景云海 + 近景云穹），程序化渐变只作为背景色/远景兜底。`SkyDomeFade` 可能只用于特定场景或干脆已废弃。

**明天要做的判定**：把 `SkyDomeFade` 换成/补充成 `SkyboxCloud`，直接用关卡里那两个实例的真实变换和 `shaderParams`（`u_uvScroll=[0,0,0.01,0]`、`u_alphaMult=[1,0,0,0]`、`u_brightness=[1,0,0,0]`、`u_texture=CloudFarTex`）。这条路线**完全是关卡数据驱动**，不需要猜任何天空色。3D 噪声缺失的问题要先解决（见下）。

### C. 草叶层没画

官方 `GrassBladeNew` 用 SSBO，WebGL2 跑不了；`GrassBlade`（`defines="GRASS"`，不用 SSBO）能转译，但需要 CPU 生成草叶顶点。游戏里草地那片明亮的黄绿色**主要来自草叶**，不是地面色块。这也是颜色"不对"的一大原因。

需要从 `Sky.exe` 逆出来：草长在哪（`GrassMask` 遮罩 + 地形草地材质权重）、密度、高度、朝向、`a_color` 和烘焙光照怎么填。

---

## 明天开工的推荐顺序

1. **先确认"有没有天空"这个判定**（半天内能出结论）。如果结论是 `SkyboxCloud` 为主，就把 `sky.rs` 的 `SkyDomeFade` 换成用关卡实例数据驱动，天空色的问题自动消失一大半。
2. 3D 噪声纹理：查 `SkyboxCloud.frag` 的 `u_cloudNoise3D` 到底采样什么 —— 可能引擎是运行时从 2D 纹理合成的 3D（`Noise3Ch.ktx` 512×512 是 2D，但 3 通道），也可能 `u_cloudNoise3D` 在 WebGL2 里可以用 2D 数组纹理近似。这条要读 `Sky.exe`。
3. 天空色校准（如果还要保留 `SkyDomeFade`）：按上表填字面线性 RGB，标 `confidence: "calibrated"`。
4. 草叶 `GrassBlade`（工作量大，但绿色主要来源）。
5. 每次改完都 `bash scripts/build_exe.sh` 重新打 exe 给用户。

---

## 环境与命令

```bash
export PATH="$HOME/.cargo/bin:$PATH"    # cargo 不在默认 PATH

bash scripts/build.sh                   # wasm（sky_editor_bg.wasm ≈ 1.2 MB）
bash scripts/build_exe.sh               # → dist/SkyEditor.exe ≈ 2.2 MB

# 开发服务器（改了 wasm 必须重启才会加载新的）
nohup D:/Apps/Python/python.exe scripts/dev.py \
  --assets "D:/Steam/steamapps/common/Sky Children of the Light" --port 8137 &

# 无头 Chrome CDP 截图（9222 端口已开）
node /tmp/cdp/cap.mjs /tmp/shot.png 7000
# 图片路径给 read_image 时用 C:/Users/guqig/AppData/Local/Temp/...
```

URL：`http://localhost:8137/?dev=1&level=Prairie_Village` 直接进关卡。

## 关键文件

| 文件 | 作用 |
|---|---|
| `crates/sky-render/src/official.rs` (552 行) | `GlProgram` / `UboData` / `Environment` / `fill_frame` / `OfficialTerrain` |
| `crates/sky-render/src/sky.rs` (244 行) | 官方 `SkyDomeFade` 运行时 |
| `crates/sky-render/src/tonemap.rs` (232 行) | 官方 `Tonemap_rec709_sRGB` 运行时 |
| `crates/sky-render/src/target.rs` (156 行) | HDR 目标 + LDR 目标 + present blit |
| `crates/sky-render/src/preview.rs` | 场景绘制顺序；官方天空/地形的挂点在 `draw()` 的两个闭包参数 |
| `crates/sky-editor/src/app.rs` | `load_official_terrain()` 一起翻译 sky/tonemap 程序并构建 |
| `crates/sky-editor/src/viewport.rs` | 每帧：`target.bind` → `renderer.draw` → `bind_ldr` + tonemap → `present` |
| `data/semantics.json` | 全部引擎侧数值 + confidence 标注，新版本只改这里 |

## 逆向工具（可复用）

- `C:\Users\guqig\.local\re\` 下：
  - `execonsts.py 0xVA...` — 不需要 IDA，直接读 `Sky.exe` 里的 f32 常量（解析 PE 节表做 RVA→偏移）
  - `finddisp.py <disp...>` — 在 `.text` 里搜结构体位移立即数，找"某偏移被谁读写"最有效
  - `dump_func.py <db> <outDir> <ea...>` — 全量 dump 伪代码（退出码 1 但文件会写出）
- IDA 数据库：`C:\Users\guqig\.local\re\Sky.exe.i64`（403 MB，67,725 函数，分析已完成）
- `Sky.pdb` **不可用**（`C:\Users\guqig\AppData\Local\Temp\ida\Sky.pdb` 是目录，里面唯一文件 0 字节）
- `/tmp/skyx/tgcl.py` — TGCL（`Objects.level.bin`）→ Python 解析器，`parse(path) -> (tdefs, objs)`
- `/tmp/tm.py` — 官方 tonemap 的数值模型 + sRGB 反解（校色时用）

## 已知未修

- 状态栏偶尔出现「N 项未能加载」，之前一直 0。未查明（可能是并发竞态）。
- `crates/sky-scene` 是空 crate，`Cargo.toml` 里 `unused_workspace_dependencies` 警告。
- 桌面 exe 没有命令行调试端口参数（`crates/sky-desktop/src/main.rs` 里没处理 `--remote-debugging-port`），验证只能靠人工开窗。

## Git

仓库目前**没有任何 commit**，全部文件 untracked。本轮开始前已把源码快照打包到 `dist/snapshots/sky-editor-src-20261116-0043.zip`（174 KB，69 个文件，不含 `target/`、`web/pkg`、`Sky Tools/`、`dist/`）。
