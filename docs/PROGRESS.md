# 开发日志

## 2026-11-26 衣柜 Rust 重做：第一阶段（数据层）

用户要求：衣柜用 Rust 在我们自己的渲染器里重做，光崽要和原版一样（官方着色器、原版光影，欧若拉之翼等透明服装正确）；动作栏照原版三栏（站姿 / 叫声（不做）/ 动作），显示原版图标，1–4 级长按升级；可播放 / 暂停 / 循环；环绕默认关；天空盒（不要体积云，太卡）；抗锯齿；灯只能在光崽周围球面拖动；有粒子则显示。

### 已完成（均用真实 Steam 文件测试）
- **PC 动作包尖刺根因**：PC 版 animpack 骨骼记录里的逆绑定矩阵全是单位矩阵，真实逆绑定在网格自带骨架里（127 骨，名字一致，数值与手机包一致）。PC 包另多 `M_root`、`L_aux`。JS 衣柜已按此修好（`animState.ibm`）。
- `sky-formats/src/animpack.rs`：animpack v10/11 解析与 LZ4 关键帧解码（两趟，缺帧按前→后→基础姿态补齐），`parse_list` 解析 `Meshes/Bin/AnimationList.dat`（pack → 动作名 + 全局起止帧）；`emote_parts` 识别 6 种表情等级写法（`_2`、`Lv1`、`EnterLv2`、`EndLv1`=Exit、`lvl`=1、`lv2`、`Emote_4`），跳过 NPC/Silent。9 个表情包共 402 段。地面状态包 136 个动作（`...HIGH` 少数结束帧比数据多 1，`pose()` 夹取）。
- `sky-formats/src/actionbar.rs`：`UIPackedAtlas.lua` 的 `ImageRegion`（图标 → `UIPackedAtlasN` + uv），按命名配对：`UiEmoteAP07Gratitude` ↔ `gratitudeEmote*`，`UiEmoteStanceX` ↔ `idleStandX`（含别名表）。结果：站姿 13/15、动作 90 个（161 个等级）。叫声（UiEmoteCall*）不收。待补：挥手/鞠躬/指向等经典动作的别名。
- 图标 ↔ 动作的官方对照表在 exe 里由代码构建（sub_141114430 只是 UI 图标注册，323 KB，不可反编译），所以用命名配对。
- **官方 Avatar 着色器输入**（`Shaders/Bin/Avatar-13f.win.*`）：顶点只有 a_position/a_normal/a_uv0/a_uv1/a_color + `u_model`（**不吃骨骼**，引擎先蒙皮再画，正好接 `skinning.rs` GPU 蒙皮）；贴图 u_attribTex、u_diffuse1Tex、u_diffuse2Tex、u_normTex、u_lightCSTex、u_lightPRTex、u_probeCube；材质 u_diffuseColor、u_subsurfaceColor、u_outfitColor0、染色（u_primaryDyeApply 等）、u_emissionScale、u_tintColor…；PerFrame 与关卡模型同一套。OutfitDefs.json 1663 项，着色器多为 Avatar(1195)/AvatarCham/AvatarHairClipped/AvatarClipped/AvatarAlpha 等，Alpha 类走 Blended 组（透明）。

### 第二阶段：光崽官方着色渲染（已出图，2026-11-26）
- `?avatar=1`：`app.rs load_level` 在 `build_level` 前请求 `RequestBody::LoadAvatar`（worker `avatar.rs`：读 OutfitDefs.json 选默认套装 → MeshInstance{resource=mesh, shader=OutfitDefs.shader, params u_diffuse1Tex/u_attribTex/u_normTex, object ≥ u32::MAX-63}，解 CharKidAnimGroundState + AnimationList 取 idleStandNeutral 起始帧），部件并入 payload.instances，于是官方程序 Avatar/AvatarCham/AvatarHairClipped、贴图、网格都走关卡正常加载流程。放在关卡出生点，缩放 0.085（网格约 14 单位高）。
- 渲染：`LevelGpu.avatar: Option<AvatarPose>`，`animate()` 中 `pose_avatar` 用动作包世界矩阵 × 网格骨架逆绑定生成调色板（按骨骼名，去 `Rig:` 前缀），GPU 蒙皮写回网格缓冲。
- 关键修复：服装网格（StripAnim）的骨架块只有骨骼表（0x55 头 + 127×132 = 16849 字节），没有静止姿态和 clip，`mesh::parse_skeleton` 原来读到末尾报错被 `.ok()` 吞掉 → 骨架丢失、T 字姿势。现在遇到即返回仅骨骼的骨架。worker `load_mesh` 改为凡有蒙皮权重就保留骨架。
- 遇境出生点实测：4 个部件（Body_ClassicPants / Hair_SideBraid / Mask_BasicA / Wing_Classic）官方着色、站姿正确，斗篷包裹、面具、头发与场景同一套光照。

### 第三阶段：衣柜模式界面（2026-11-26）
- 衣架按钮进入衣柜模式（`web/wardrobe-mode.js`，旧 iframe 衣柜不再挂载）：隐藏编辑器面板，`avatar_outfit` 把光崽加进当前地图（出生点），镜头对准正面（网格朝局部 −Z）。
- Rust 导出（avatar.rs，经 boot.js 挂到 `window.skyAvatar`）：outfit / play / setPlaying / setLooping / state / focus / actionBar / dataDir。换装 `PreviewRenderer::set_avatar_parts` 增量替换（旧批次清空不删，保持批次下标），随后 `load_missing` 补译官方程序、补载网格与贴图。动作：`ensure_pack` 按需解码动作包；`tick` 每帧推进（Enter→Loop→Exit，循环时停在 Loop 段）。光崽部件不进步行碰撞。
- 动作栏原版图标：UIPackedAtlasN.ktx 是 **BC4/RGTC1 单通道蒙版**（0x8DBB），页面用独立 WebGL2 解码后按 uv 裁切，白色 + alpha。dev 服务器资源路径带 `data/assets/` 前缀（页面用 GET 探测）。
- 实测：站姿 13 个、动作栏原版图标与等级点显示正常；点 Deep Breath 1 级播放正确；换舞者裤增量生效。

### 第四阶段：天空盒、拖灯、问题修复（2026-11-26）
- 天空盒：`avatar_set_backdrop`（进入衣柜时）隐藏地形/云海/关卡模型/蜡烛/植被，只留光崽与官方天空、海面；`Batch.avatar` + `PreviewRenderer.avatar_only` 由 BatchFilter 过滤；退出恢复原开关。背景模式下**冻结自动曝光**（不然大面积海面把光崽过曝成纯白）。
- 拖灯：`AvatarState.light`（EditorLight）随 placed_lights 进 light_tiles，官方 Avatar 着色器采样 u_lightCSTex/u_lightPRTex 被照亮。页面灯球：鼠标射线（`avatar_ray`）与以胸口为心、半径 1.4 m 的球求交，未交取最近点，y ≥ −0.15；拖动时显示投影球轮廓。强度 2.5、范围 4.5 m。
- 修复「换多件衣服后只有头饰在动」：自带 clip 的部件（头饰等）在 animate 的 skin_batches 循环里被自身 clip 覆盖；光崽批次现在跳过该循环，只跟动作包。
- 修复部分斗篷无材质：AvatarCham 有 `u_capeIntegrity` 磨损裁剪（默认 0 → 整片 discard），设 1；`color_override` 时 `base_hsv`[H,S,V] → `u_diffuseColor`。
- 眼睛发光：Avatar.frag 自发光 = attrib.z × u_emissionScale，叠加在受光颜色上（× diffuse，`u_avatarSpirit`=0 时）；把 u_emissionScale 调到 12 眼睛仍暗、斗篷过曝 → 原版眼光不是这个通道，**待逆向**（exe/资源中 EyeGlowSphere 无引用，骨架无眼睛骨骼）。
- 待做：动作里的道具与粒子（需逆向表情 → 道具/特效对照）；眼睛发光；透明服装验证。

### 水印
- `sky-editor/src/watermark.rs`：场景正中 10% 不透明度白字“SRE编辑器，认准GUQI”（宽度为视图 42%），在 `target.present` 之后画进 WebGL 画布本身，所以窗口画面、录制视频（captureStream）和逐帧导出（VideoFrame）都带水印，隐藏界面也去不掉。web-sys 新增 CanvasRenderingContext2d、TextMetrics 特性。

### 下一步
1. 在编辑器官方渲染器里加入“光崽”实体：OutfitDefs 选件 → 网格（LOD0）+ Avatar 系着色器 + 材质参数，GPU 蒙皮由 animpack 驱动（逆绑定取网格骨架）。
2. Blended 组（AvatarAlpha 等）进半透明层，确保欧若拉之翼等透明。
3. 衣柜场景：天空盒、抗锯齿、球面拖动灯；卡片 UI：服装、站姿 / 动作栏（原版图标从 UIPackedAtlas 裁切）、播放/暂停/循环；粒子最后。

## 2026-11-25 晚：空气墙崩溃修复、官方 LOD 参数、光崽衣柜

### 空气墙 / 应用遗漏（SkyEditor-WallFix.exe）
- 空气墙原先额外注册 `SkyRust_Native_…` 别名指向同一 Cube.fbx 且 registerCollision=true（同一碰撞源注册两次，原版从无此写法），推断为崩溃原因；崩溃时日志已被后一次正常启动覆盖，**未实机确认**。现改为：目标关卡 Resources.lua 有完全相同的 `Cube` 注册时直接用 `Cube`（同原版隐形墙），否则才退回别名。Steam 真资源测试已断言遇境不再生成别名。
- 灯光本就不写入游戏（列入遗漏），不会导致崩溃。
- `placeable_binding`：shader≠MeshSlNoShadows、多义、法线被剥离时返回 None 继续走其他已验证路径，不再直接报错。`portable_shader`：去掉 BAKED 后 defines 按集合比较（原来要求顺序一致），其他字段仍须完全相同。
- 新增只读诊断测试 `placement_diagnostics::survey_native_mesh_bindings`（全素材遍历，较慢）。

### 官方 LOD 参数（已接入渲染器，2026-11-25 23:00）
- IDA 已可用（用户激活后 idat 无头可跑；完整分析约 4 分钟，数据库 C:/Users/guqig/.local/re/Sky.exe.i64，411 MB）。脚本：find_refs.py（.pdata+RIP 相对引用快速定位）、quick_decomp.py、xref_dump.py、near_lod.py。
- 字段注册 sub_141046060（LevelMesh）/ sub_1416A5E80（Beamo）：lodDists +0x50 默认 "(-1, -1, -1)"，lodPercents +0x60 默认 "(15, 8, 1.5)"，lodEnables +0x70 默认 "(1, 1, 1)"。
- **运行时读取这些值的比较代码尚未找到**（按偏移扫描噪声大）。渲染器现按：第 i 级启用时，dists[i]≥0 则按距离，否则按“包围球直径占视口高度百分比 < percents[i]”切换，逐级检查，不满足即停（models.rs `official_lod`）。百分比的确切度量是推断。
- `MeshInstance.lod: LodParams`（level.rs）从 LevelMesh / Beamo 读取，其他构造用官方默认。.mesh 自带的 switch distance 不再使用。

### 官方 LOD 参数（旧记录）
- 每个 `LevelMesh` / `Beamo` 对象自带 `lodEnables`、`lodPercents`、`lodDists`（各 Pod16 = 4×f32）。原版典型值：lodEnables=[1,1,1,0]，lodPercents=[15,8,1.5,0]，lodDists=[-1,-1,-1,0]。
- 即官方按**屏幕占比百分比**切 LOD（15%/8%/1.5%），距离切换未启用（-1）。当前渲染器按 .mesh 的 switch distance 切，**与官方不符，待改**。“百分比”的确切定义（包围球直径占屏幕高度？是否乘 lodBias / 画质）需 IDA 核对；exe 中另有 `lodBias`、`u_lodScale` 字符串。
- IDA 9.5 已装于 D:/IDA-pro，但 `idat` 报 “Cannot continue without a valid license”，需用户在 GUI 中激活。工作副本：C:/Users/guqig/.local/re/Sky.exe（+ autoexit.idc），尚无 .i64。
- sky-tools 新增 `field <assets> <level> <fieldName>`：列出含该字段的对象类型及字段表。

### 光崽衣柜 v3：动作切换、法线、天空体积云
- **动作**：`Meshes/Bin/AnimationList.dat` 是动作清单：每个 pack 名后跟“长度前缀名字 + u32 起始帧 + u32 结束帧”（全局时间轴，相等为静态姿势）。animpack 里解码出的 “sets” 只是关键帧数据块，不是 clip（勿再按 set 切）。衣柜读 CharKidAnimGroundState 的 133 个动作（79 段动画 + 54 个姿势），工具栏下拉选择、播放/暂停，帧号 = 全局帧 − minFrame。仍用打包的手机版动作包（PC 版 127 骨 vs 手机 124 骨，mesh.js 解码 PC 包后蒙皮出尖刺，未修）。
- **面数**：衣柜读的就是 LOD0（例：AP04CozyPants LOD0 2759 三角/LOD1 2034/LOD2 1286），游戏本身就是这个面数。“很低”的观感来自 StripNorm 网格法线被剥离、`computeVertexNormals` 在 UV 缝处不平滑；改为按位置焊接累加面法线（sky-core.js `weldedNormals`）。sky-tools 新增 `meshinfo <file>`。
- **场景**：去掉平台，仅保留 ShadowMaterial 透明地面接投影；阴影 4096、PCFSoft、radius 6、bias。天空着色器：分时段配色（白天蔚蓝）、太阳盘+光晕、积云体积云光线步进（64 步，6 步自阴影，多次散射近似，云底暗云顶亮，前向散射银边，随时间飘动）。

- **性能**：衣柜关闭时完全暂停渲染（`__wardrobePaused`，由 wardrobe-panel.js 设置），打开时限 60 fps。此前关闭后隐藏 iframe 仍在无垂直同步下全速画体积云，占用很高。构建 EXE 改为低优先级 `-j 8`。

### 光崽衣柜 v2：读游戏目录 + 平台场景 + 磨砂 UI；关闭垂直同步
- 桌面版 WebView2 附加参数 `--disable-gpu-vsync --disable-frame-rate-limit`（保留 wry 默认 `--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection`），main.rs `with_additional_browser_args`。会出现画面撕裂、显卡占用升高。
- 衣柜不再打包模型/贴图：`wardrobe.js` 读 `/__assets/__list.json` 建“小写文件名→路径”索引（优先 initial 包与 Images/Bin/BC），模型、贴图从当前游戏目录加载；状态卡显示“游戏资源 已连接/未找到”。web/wardrobe 85 MB → 17 MB（剩 outfitdefs + 图标 + 待机动画）。
- PC 贴图是 BC7（0x8E8D）等，新增 `compressedKtx` 直接以 CompressedTexture 上传（BPTC / S3TC，全部 mip），原 ETC2/ASTC 软解保留。
- 待机姿势仍用打包的手机版 CharKidAnimGroundState.animpack：PC 版动画包 mesh.js 解码后蒙皮出错（尖刺），PC 网格本身 T-pose 正确；按骨骼名匹配，所以手机动画套 PC 网格正常。
- 场景：圆形石台（顶面 y=0）+ 内嵌光环 + 渐变天空穹顶（随环境预设变色），阴影落在台面。UI：3D 全屏，标题卡（左上）、服装面板（右侧）、工具栏（底部中央）均为磨砂卡片，emoji 按钮换线条 SVG；`web/wardrobe/frost.css`。外层弹层铺满窗口，左上角返回按钮。

### 光崽衣柜（服装查看器）
- 用户提供的 `Sky Tools/SKY衣柜源码.zip`（three.js 静态站：1029 模型、1252 图标、96 贴图）放入 `web/wardrobe/`（约 85 MB，随 EXE 嵌入，EXE 约 90+ MB）。
- “编辑”按钮左侧新增衣架 SVG 按钮 `#wardrobe-toggle`，点开为磨砂全屏弹层 iframe（首次打开才加载），Esc / 关闭按钮 / 点遮罩关闭。`web/wardrobe-panel.js`、title.css 末尾样式。
- 光崽模型逆向与衣柜系统本身：用户要求暂缓。

## 2026-11-25 性能优化（CPU / LOD / 剔除）与界面磨砂统一

### 发布
- 依次构建 SkyEditor-WallLight / Frosted / Perf / Perf2 / Perf3 / Perf4.exe（均为普通 release，未加固、未做桌面启动冒烟；旧 EXE 保留）。最新 [SkyEditor-Perf4.exe](../dist/SkyEditor-Perf4.exe)，SHA-256 `BFDC8B2AFE543E50A14D8F5404E89B663E70C3583B822C8CF8D4B4B1D3D225F2`。204 项标准测试通过。
- 用户机器上的实际 fps 尚未实测；本机内置浏览器窗格常被隐藏（帧率被节流到 1–30），帧率数字不可信，以下均以 WebGL 调用计数 / 绘制数为准。

### 界面
- 编辑工作区与除“项目管理器”外所有界面统一为无描边、无高光的磨砂样式（title.css 末尾 `--frost*` 变量块）；模糊 18px。
- `body.perf-low`（自适应分辨率生效时）及触屏设备关闭 backdrop-filter，改用更不透明底色。
- 素材卡片入场动画已移除：点任意素材会重建整个网格，动画会每次重播闪烁。

### CPU 瓶颈结论
- 原因不是计算量，而是每帧冗余 WebGL 状态调用：云野村庄同机位每帧 26,183 次调用 / ~1000 次绘制。
- models.rs：带逐顶点烘焙光的物体每物体一个 VAO（原来每次绘制重设 3 个属性）；批内贴图槽相同则不重绑；贴图名查找与 VAO 查找不再分配字符串（新增 `ShaderParam::texture_ref`）。
- gl.rs 新增状态缓存：`use_program`、`bind_ubo_range`、`bind_ubo_base` 跳过重复绑定，按 WebGL 上下文区分（缩略图渲染器另有上下文）。**所有着色器切换和 UBO 绑定必须走这几个包装函数**，否则缓存失准。贴图绑定（85 处，含上传用途）未纳入全局缓存，风险过高。
- 自动曝光读回 64×64 → 32×32。
- 地图标记镜头不动时不写 DOM，去掉单个标记的 backdrop 模糊。
- 动态模糊只在运镜回放（timeline）和录制/导出时生效，平时导航不再多子帧渲染。
- 自适应分辨率（viewport.rs `auto_step`）：每 0.5 s，fps<42 且 CPU 占帧时<60% 才降 10%（最低 50%）；降后 3 个窗口内 fps 未提升 10% 视为帧率上限（非 GPU），恢复并 30 s 内不再降；连续 4 个窗口 >56 fps 升回。录制/导出固定全分辨率。状态栏显示“自适应 xx%”。
- 结果：调用 26,183 → 11,994（Perf3）。

### 逐物体剔除 + LOD（Perf4）
- 原来只按整批包围盒剔除，批里一个可见则整批全画。现在 models.rs `InstanceCull`：包围球（半径 ×1.5 余量）视锥外或屏幕半径 <1.5 px 不画；翅膀光晕与单物体高亮不剔除。
- LOD：worker 原先只保留 LOD0。现在保留静态网格的 LOD1+（`payload::LodData`，`#[serde(default)]` 兼容旧缓存），GPU 端 `GpuLod`，绘制时按距离选级。
- **LOD 的官方程度**：网格和切换距离是官方数据（.mesh 每级 LOD 头部 `f32 switch distance`）。**切换规则是自定的近似**：用相机到包围球中心的直线距离与该值比较；引擎是否按缩放修正、是否受画质影响、是否有切换滞回，均未逆向。远 LOD 顶点与 LOD0 逐顶点烘焙光不对应，改用该物体逐顶点光的平均值——近似，非原版处理。待办：IDA 找引擎选 LOD 的代码核对。
- 调试开关：URL `?lod=0` / `?cull=0` 关闭对应功能（editor 通过 `sky_render::models::set_debug_flags` 传入）。
- 实测（同机位，全关 → 全开）：云野村庄俯瞰 绘制 1,018 → 588，三角形 658k → 497k，调用 11,890 → 9,790；遇境近景 绘制 72 → 70。两处截图对比无可见差异。

### 后续可选
- 实例化合批（同模型同材质一次绘制）：需给官方着色器加逐实例变换，改动最大，手机版最需要。先等用户实测 Perf4 再定。
- 剩余每帧约 2,200 次 UBO 绑定、2,200 对贴图绑定。

## 2026-11-25 接续：空气墙／点光编辑器接线完成（未发布 EXE、未进游戏验收）

- 工作区编译通过：`cargo check --workspace --all-targets`；标准测试 199 项全过（新增 sRGB↔线性颜色往返测试）。
- Steam 真资源 `native_steam_barrier_and_light_policy_round_trip` 现已通过（SKY_TEST_STEAM_ASSETS=`D:/Steam/steamapps/common/Sky Children of the Light/data/assets`）。原失败是测试自身问题：`barrier_binding` 会把 resourceName 改成短别名，测试却拿改名后的值再跑 donor 校验；已在测试里还原为 `Cube` 再校验，导出逻辑未改。
- Portal 13 门预算（portal.rs/objects.rs）代码与单测已在，逻辑复核无误；**仍未做控制数量的实机启动验证**，活动地图未改动。
- 编辑器接线：
  - `PrimitiveKind::Barrier`（橙色棱边轮廓）/`Light`（黄色小球），缩略图缓存扩到 9；BUILTINS 加“空气墙”“点光源”（基础分类）。
  - 修复：场景里存在 Barrier/Light 时 `refresh` 会 `primitive_kind(..).unwrap()` panic。
  - 空气墙：放置时朝向相机、默认 4×3×0.25；进入碰撞（rebuild_collision + collision_nodes_changed）；仅编辑模式绘制，浏览/行走模式隐藏。
  - 点光：`Placement::lights()` 每帧传给 `light_tiles.update_with_lights` 与 `imported_assets.set_lights`（无灯时传空，删除即清除）；放置时抬高 1.5 m。
  - 新 [placement_light.rs](../crates/sky-editor/src/placement_light.rs)：检查器“点光源”面板，颜色（sRGB 取色→线性存储）/强度 0–100/范围 0.1–100 m，change 事件一次一步撤销。
- 浏览器实测（CandleSpace，dev 服务器）：两种素材缩略图正常；放置后存档 V9；红色强度 40 的点光把周围场景明显染红；退出编辑后轮廓和灯标隐藏、光照保留；撤销逐字段回退。测试节点已撤销清空。
- 注意：本机 bash 里 `python` 是 Windows 商店占位程序，会静默不执行脚本，需用 `py`。
- 已构建 [SkyEditor-WallLight.exe](../dist/SkyEditor-WallLight.exe)（普通 release 构建，11,201,536 字节，SHA-256 `BDDA61E50D9C1B92C12B99B0584275CC7526B962E55C68CA33CDFD87DC8565E5`），未经 build_hardened.ps1 加固，未做桌面启动冒烟；旧 EXE 均保留。
- 未做：空气墙行走碰撞人工验收、复制/重载回归、独立命名 EXE 构建发布、对象池 13 门实机验证。

## 2026-11-24 19:02 暂停交接（用户额度不足）

**本轮暂停，不再启动构建或游戏测试。没有发布空气墙／打光或对象池修复版。当前工作区是未完成、未编译验收的开发状态，不要把上一轮 StairsFix 的测试成绩用于本轮。**

### 新崩溃：当前证据与现场

- 已读取这次真正新鲜的 Steam `Sky.log`：最后写入 2026-11-24 18:47:00，日志 273 加载 CandleSpace，275 报 `[E] m_count < kCapacity, ObjectPool exceeded maximum capacity: 13`。没有发现新的 Mesh 注册失败。这次和昨天 CShrineCivilian_01 缺 Mesh 定义不是同一报错。
- 活动 CandleSpace 备份最后写入 18:46:21：`%LOCALAPPDATA%/SkyEditor/steam-patch-map-a9dbe38e336d0d868d678b3b0b6cbe9a691a6ef4c73d0f763b0f227b8b3b1b2b.zip`。清单为 34 个新增对象、827 个 clayStamps、106 个 terrainStamps、0 动画；4 个原有材质/骨骼不支持项被列入遗漏。新内容是用户重新应用的地图，不应回滚到昨晚或 18:08 的测试快照。
- `wall-light-export` 使用原生解析器只读比较此 ZIP 的 `backup/` 和 `patch/` 对象，确认完整 EOF：LevelMesh 696→725（+29），Portal 10→15（+5），其他 type 计数未变。新增传送门使总数 15，与日志中的 13 上限强相关，是当前最强嫌疑；**尚未以控制数量的游戏启动试验证明 13 的准确含义/边界，不声称已完成根因实机验收。**
- 当前原始崩溃补丁完整复制到 [active-before-repair.zip](../target/crash-pool-20261124/active-before-repair.zip)，原始启动日志仅本地保存（含私人游戏信息），[manifest.json](../target/crash-pool-20261124/manifest.json) 可读。本轮没有改写 Steam 安装或活动地图，仍保留用户刚应用的补丁；所以当前崩溃不会因为源码已修改就自动消失。
- root 的辅助 Python 脚本 [inspect_pool.py](../target/inspect_pool.py) 最初错误使用 ZIP 的 original/ 前缀（实际是 backup/）；改正后仍因 TGCL 解码错位抛 UnicodeDecodeError，未输出可信对象差异报告。不要使用该脚本作为验证依据；接续应使用项目 Rust Tgcl 解析器/已有代理结果。该诊断过程没有写游戏文件，后台任务均已结束。

### 对象池拦截：已落盘但未验收

- [portal.rs](../crates/sky-desktop/src/steam_patch/portal.rs) 增加 `STEAM_PORTAL_BUDGET=13` 与 `check_budget(platform,current)`；这是此次日志和计数提出的**待验证保守预算**，不是已逆向确认的全版本引擎常量。仅 Steam 生效，不把它假定为 Android 上限。
- [objects.rs](../crates/sky-desktop/src/steam_patch/objects.rs) 增加 `portal_count=tgcl.objects_of("Portal").count()`，包含禁用原版门（对象分配发生在启用判断前）；每次 Portal 绑定前校验，成功 append 后递增。达到预算的额外门进入已有明确 omission/确认流程，不移除编辑器节点，其他可用编辑保留。
- 当前这份原版 10 门 + 新增 5 门在此候选策略下应保留最多 3 个新增门、另外 2 门提示不写；**还没有跑新测试、编译或实际生成并应用这个候选修复补丁**。需要添加 exact-count/多门累计/禁用原门计数测试，确保不是每次只检查原版数。
- 下一步若现场验证：先闭游戏、核对当前活动备份 SHA；以当前用户补丁为基线，只减超量 Portal，保留 29 个新网格和 827/106 笔地形编辑及资源脚本；安全事务写入并检查新日志，必要时恢复本轮 active-before-repair 快照。不能盲删所有门或重置用户地图。若 13 总门仍失败，需要继续查池类型与真实容量，不能把猜测写成已修复。

### 空气墙／打光：两位代理已交付，root 接线未完成

- core 已落盘 V9、PropKind::Barrier / Light、PropNode.light 和 PointLight（linear RGB、intensity 0–100、radius 0.1–100m、默认 white/1/8m，最多 64 编辑灯），并加往返/原子拒绝/预算测试。**未执行新测试，编辑器 enum 匹配与 UI 仍未补齐。**
- task-15 / `placed-light-preview` 已完成且停止写，仅 [light_tiles.rs](../crates/sky-render/src/light_tiles.rs) 和 [import_assets.rs](../crates/sky-editor/src/import_assets.rs)：`EditorLight { position,color,intensity,radius }`；`LightTiles::update_with_lights(gl,cam,flames,&lights)` 保留旧 update，native PR/CS falloff 和参数缓存，蜡烛/点光共用每 tile 最近 16 灯；`ImportedAssets::set_lights(&lights)` 每个模型中心取最近 8 灯，上传 uniform，叠加真实 GGX 漫反射/镜面 BRDF，ghost 不受影响。root 尚未逐帧调用这些接口（删除灯也需传 []），没有新增阴影。代理添加 pure tests，但按分工未运行 cargo/GPU 验证。
- task-16 / `wall-light-export` 已完成且停止写，仅 objects.rs 和新 [wall_light.rs](../crates/sky-desktop/src/steam_patch/wall_light.rs)、[wall_light_tests.rs](../crates/sky-desktop/src/steam_patch/wall_light_tests.rs)：Barrier 复用原版启用的隐藏碰撞 Cube #5296/#7314，验证 registerCollision、9 项处理字段和 Steam 原资源 SHA、完整短 Mesh alias、底部中心 Y=0..1 规范化；保留 render=false/collision=true/enabled=true/passthrough=false/baked=false，不新增安装清单文件，不影响精确 stairs 的碰撞条件。
- Light 原生导出明确 omission。代理扫 Steam、Android 各 176 份 TGCL，各 105 份出现 PointLight，全部唯一 schema 为 transform:Pod64，没有可直接映射的 color/intensity/radius；其他带颜色 Light 类型有任务/收集/跟随 Ref 语义，不能冒充普通灯。仅编辑器打光已实现 renderer 草稿，**不能宣称游戏内可调灯光导出完成**。
- 原生代理交付 3 pure + Steam/Android 各 1 readonly fixture，尚未运行。Steam exact filter `native_steam_barrier_and_light_policy_round_trip` 使用 SKY_TEST_STEAM_ASSETS；Android exact filter 使用 SKY_TEST_ANDROID_NATIVE_ASSETS（归一化 initial/Data 资源树）。不要 broad --include-ignored 把旧诊断或设备测试一起跑。
- root 尚未完成：placement builtins/新类型匹配、Barrier 碰撞重建与普通模式隐藏、可选择轮廓/光标和缩略图、点光颜色/强度/范围滑块与存档/撤销/复制、viewport 调用 renderer API、完整 WebGL/行走/导出回归。此前只读代码查看的目标点为 placement.rs primitive_kind/refresh/rebuild_collision/collision_nodes_changed/place_node/node_center/BUILTINS；edit_primitives.rs KINDS/draw/geometry；edit_thumbnails.rs builtin 与固定长度缓存；viewport.rs light_tiles.update。这些接口仍需同步。

### 后续顺序

1. 用户说继续后先读本节。当前优先处理 18:47 对象池崩溃及候选 13 门预算，保存本轮快照、添加测试，现场验证必须注明新日志时间和只改 Portal。
2. 完成空气墙／点光 UI 与 renderer/root 接线，验证 V9 与旧 V8 默认、碰撞/隐藏、G/R/S、删除/撤销/复制/重载、真实光照。没有证据的原生灯光继续明确限制。
3. 完整构建与测试通过后独立命名发布，保留所有旧 EXE。当前唯一最近已发布、已测的是 StairsFix，不是本轮修复版。原项目和大量历史 dirty 改动均需保留。

## 2026-11-24 18:47 空气墙、点光源进度与新崩溃待查

### 已发布及现场状态

- 上一轮发布 [SkyEditor-StairsFix.exe](../dist/SkyEditor-StairsFix.exe)，62,406,144 字节，SHA-256 `A3B009133B6AC26C68A277417E43B2369BF3712B19675D72C05F05D8C5FB39CC`。包含 CShrineCivilian_01 裸 Mesh 注册修复、旧 stairs 字段兼容及精确原生碰撞 donor 校验。189 项标准测试、5 项真实原资源回归通过，Steam 18:08:56 的新日志确认进入 CandleSpace 并收到 EnterGame；人工走楼梯及动态碰撞未验收。
- 18:08 测试是在用户现有地图上追加一件楼梯，之后已经哈希事务恢复测试前用户补丁。原始安装清单、网格、贴图没有改写。保留 [测试前补丁快照](../target/crash-shrine/stairs-runtime-20261124.zip)，临时安装写入测试代码和 hook 已删除。原始游戏日志有账户/服务器信息，不作为公开交付文件。
- 用户 18:47 再次报告当前崩溃。本节写入时尚未读取这次最新日志，因此不能判断是否同一 Mesh 注册问题、碰撞、地形、其他资源或退出 Renderer 错误。下一步检查日志新鲜度、活动 ZIP 清单和实际安装文件，再决定修复；不盲目回滚用户重新应用的地图。

### 空气墙 / 点光源：未发布、进行中

- 用户要求放置空气墙和打光。预期空气墙在编辑模式可见轮廓、可选和 G/R/S 变换，普通浏览/行走模式不可见，但参与碰撞；点光源需可调颜色、强度、范围并真正照到支持的材质，而不只是图标。
- [core 场景数据](../crates/sky-core/src/scene_edits.rs) 已落盘：新增 PropKind::Barrier / Light、PropNode.light、PointLight（线性 RGB、intensity 0–100、radius 0.1–100 米、默认白色/1/8 米）；新增内容升级 V9，旧场景保持原默认；最多 64 个编辑灯。错误数据的原子拒绝与存档往返测试已添加，但本轮尚未执行。一次更新脚本匹配到两个验证函数，assert 提前中止且未写源码；改为精确 PropNode 函数后成功。
- 编辑器/UI/碰撞/选择/缩略图/普通模式隐藏逻辑尚未接完；新增 enum 的全链路匹配还未完成。当前工作区不能当作已经编译通过的新版，更不能用上一轮测试结果冒充这轮结果。尚未发布任何空气墙或打光 EXE，也未将这些新对象写入游戏。
- `placed-light-preview` 仅负责 [light_tiles.rs](../crates/sky-render/src/light_tiles.rs) 与 [import_assets.rs](../crates/sky-editor/src/import_assets.rs)，共享任务 task-15：复用 candle 的原版 tile 灯光纹理，计划 update_with_lights 与 imported_assets.set_lights；缓存包含点光数据、保留 tile 光数量预算；导入模型 PBR 也接灯光。文件修改/测试尚未集成完成。
- `wall-light-export` 仅负责 [objects.rs](../crates/sky-desktop/src/steam_patch/objects.rs) 与新导出子模块/测试，共享任务 task-16，不写编辑器或渲染器，也不运行 Cargo/改游戏。已读到 CandleSpace 原始 Cube #5296/#7314：enabled=true、render=false、collision=true、passthrough=false、无 refs，可作为隐藏碰撞 donor 候选；待验证和实现原几何到编辑器底部 Y=0..1 的尺寸规范化。
- 原始 CandleSpace PointLight 目前只观察到 transform:Pod64，没有可直接填写的颜色/强度/半径字段；不能把原对象 scale 20/3/1/.5 擅自当半径或强度。完整打光目前按编辑器预览实现；原生灯光参数映射若没有证据，必须明确不支持/列入遗漏，而不生造字段或声称游戏里可调。
- 两个代理修改范围互不重叠；主代理负责 core、placement、viewport、edit_primitives、UI、测试和发布。已有大量未提交历史改动必须保留。所有正式写入仍须经过现有备份/hash/闭游戏门槛。

### 接续顺序及验证门槛

1. 先查用户刚报告的新崩溃，保存当前补丁/日志证据，确认日志时间和具体断言；若需改写活动地图，先做可恢复快照，避免覆盖新编辑。
2. 再完成空气墙碰撞和编辑可视化、点光控制和渲染接线，跑新 V9/撤销/复制/重载、实际 WebGL 光照及空气墙行走碰撞测试。
3. 原生输出只允许经过原始 schema/donor/清单验证的空气墙，灯光映射未知继续明确限制。任何现场启动测试结束后恢复测试前用户地图、移除写入诊断 hook。
4. 最终重新运行标准/真实资源测试、构建和独立命名发布，更新本节；当前只有上一轮 StairsFix 已验证，新空气墙/打光仍未完成。

## 2026-11-24 接续：遇境启动修复与 stairs

### 昨晚已完成（2026-11-23）

- 新鲜 `Sky.log:275–276` 报 `Unable to find resource definition for Mesh "CShrineCivilian_01"`，随后遇境 `Resources.lua` 加载失败。活动补丁有 4 个对象和 36 笔粘土；并非这次平滑地形算法断言。
- 修复导出器最终 Steam 资源脚本：没有本地完整 Mesh 定义的裸 `resourceref`，必须从原始 MeshDefs 找到唯一定义并验证安装清单中的文件大小/SHA-1，然后输出完整定义。保留合法原名及 source/processing；未知/冲突定义拒绝，跨地图短别名仍保留。
- 使用现有哈希校验及备份事务，仅修复活动遇境 `Resources.lua`；对象 BIN 和 BstBaked 地形字节原样保留。修复前完整活动备份保存到 `target/crash-shrine/pre-repair-backup.zip`，原始崩溃日志保存到 `target/crash-shrine/startup-before.log`。首次诊断测试因 Cargo 工作目录导致快照路径错误而失败，未写游戏；改为工作区绝对路径后成功。
- Steam 正式入口再次启动：新日志 `273` 加载 CandleSpace、`298` local init、`607–608` 连接并收到 EnterGame，证明用户当前地图可以加载入场。退出 `Game::Terminate()` 后仍有 Renderer 内存清理错误（日志 `707–709`），不声称完整生命周期无错误。
- 实际 stairs 键为 `meshes/data/meshes/bin/ap24houseinterior_stairs.mesh`，被跳过理由是 `different LevelMesh schema`。donor 缺目标的 `frustrumCulling`、`lodPercents`；新增已知字段的类型校验及原版默认投影，shaderParams 仍按字段名/类型投影，其他未知差异不放开。
- 原生楼梯网格与 WoodBase / WoodBaseSh / PropRampAntiqueTint 材质保留，不生成新 Steam 网格或贴图。真实只读 stairs + CShrine + Cube 回读测试通过，默认桌面 47 项测试通过；未发布包含此修复的新 EXE。
- 临时写入诊断模块的 install hook 昨晚已移除，`crash_resource_test.rs` 文件于 2026-11-24 接续时删除。启动确认后未再次改写游戏文件。

### 今天完成（2026-11-24）

- 精确 stairs 绑定现在选用 Night_ValleyHouse #1705 的原生碰撞 donor；验证原 MeshDefs 的 registerCollision=true、9 项处理字段显式 false、法线保留、对象静态启用且无外部 collider 引用。仅 Steam 的这个精确资产保留 collision=true，输出 baked=false；其他资产和 Android 不泛开碰撞。
- 真正的 stairs + CShrine + Cube 回读通过，保留原始几何与材质，并验证错误 donor、关闭注册、剥离法线或增加未知 Ref 会拒绝。原版源文件未变。此前已有 boat / door / table / image 的四项真实资源回归也通过。
- 全工作区 189 项标准测试通过；删除临时诊断 hook 后再跑桌面 47 项通过，35 项需专用资源或设备的测试默认跳过。
- 在测试前用户地图上追加一件 native stairs（不新增网格／贴图文件），通过 Steam 正式入口于 18:08:56 启动。新日志 273 加载 CandleSpace、298 local init、609–610 连接并收到 EnterGame；没有启动阶段错误。此项验证加载和碰撞数据不阻断启动，不冒充人工踩楼梯或动态动画碰撞验收。
- 测试前用户补丁快照为 [stairs-runtime-20261124.zip](../target/crash-shrine/stairs-runtime-20261124.zip)。验证后经哈希事务恢复原用户地图，测试楼梯已移除；临时 stairs_runtime_test.rs 与 install hook 均已删除。原始安装清单、网格与贴图不改写。
- 已构建发布 [SkyEditor-StairsFix.exe](../dist/SkyEditor-StairsFix.exe)，保留之前的 EXE。昨天的 Mesh 注册崩溃修复与本次 stairs 支持均已包含。

### 仍未验证

- 游戏内人工行走楼梯、逐件材质外观、动态动画碰撞尚未验收。退出 Renderer 内存清理错误独立保留为待查项。

## 2026-11-23 地面形态与平滑

- 地面添加支持圆丘、台地、山脊和沙丘四种几何预设；半径、高度、距离仍独立控制，沿用当前地图的原版地面材质。沙丘是形状预设，不会凭空载入其他地图的沙地材质。
- 地形模式增加「平滑」，使用力度控制，对原版网格相邻顶点的高度进行局部平滑，按已保存笔触顺序重放。不会增加原版网格密度，也不是抹平到同一高度。新增粘土地面暂不受这个原地形平滑笔刷影响。
- 存档升级为 V8，旧存档缺少形态和平滑字段时仍采用圆丘、无平滑。预览和原生导出复用同一几何计算。
- 原版地表不是独立可直接放置的“地面类”：LVL0 网格顶点带材质索引／混合权重，地图 Lua 提供对应材质。已读取地图含 Sand、Grass、GrassMoss、Cliff、Snow、Glacier 等；索引值有地图差异，不能把一个数字当全局材质。

## 2026-11-23 区域面板与地面笔刷

- 普通模式的「区域」和渲染状态共用纵向布局。编辑模式复用同一个区域面板，放在磨砂检查器内，保留当前显示和展开状态。新增悬浮控件应复用无边框磨砂样式和现有布局，避免用独立坐标叠放。
- 新增传送门在编辑器里自动使用发亮的门框和半透明门面。原生导出使用已有的 PortalWhite 材质绑定。
- 地面笔刷独立调节半径和高度／深度。半径最低 0.25 米，抬高、压低及粘土笔触的幅度为 0.1–8 米，抹平仍使用力度。地形雕刻的细节受原网格密度影响。

## 2026-11-21 原版编辑导入与 Steam 补丁扩展

- 原版模型编辑复用静态碰撞网格，仅重建存在覆盖的模型碰撞。编辑器和渲染器共 80 项测试通过。浏览器验证了原版覆盖存档导入、撤销和原版编辑单独导出。
- 补丁支持原版静态模型变换与隐藏，以及原版地形变换、删除和复制。用本机只读数据验证了模型记录和地形回读。Steam 客户端新增组件不显示的原因仍未确认。
- Windows EXE 已构建，输出 dist/SkyEditor-OriginalMapPatch.exe。

## 2026-11-21 组件材质与地图补丁

- 保存了组件的场景打开时自动查找素材材质。识别 CopyFrameDelay 模型后缀并恢复 ChamAlpha 神龛符号的原版红色。松树使用同系列树冠的叶片图集，神龛顶部用石材近似，平民神龛仍缺少确切材质。
- 编辑器视口用两份遇境存档共 9 种模型回归。WebGL 记录确认 7 种绑定有效贴图，神龛符号绑定原版红色，平民神龛仍为默认灰色。资产、编辑器、桌面共 42 项测试通过。
- 最新遇境补丁离线导出 82/83 个非云对象、51 个云节点、121 个粘土笔触。补丁保留帐篷和冥想台的贴图参数，并附带地图资源注册。晨岛门因跨资源包被跳过，旧存档的三盏神龛灯也仍有该限制。隔离副本应用三份补丁文件后可逐字节还原，Steam 游戏内画面尚未验证。
- 发布 dist/SkyEditor-ComponentMaterials.exe，保留导入运行时。

## 2026-11-21 原版选择、场景编辑与背景音乐

- 修复编辑选择工具提前吞掉原组件点击：统一比较新增节点、原模型精确 LOD0 三角形与原地形三角形的最近交点，拾取不依赖异步遮挡缓存；原模型包围盒空白处可穿透选择。骨骼姿态、着色器位移及纹理逐像素透明尚未参与 CPU 拾取。
- 项目 V4 以稳定原实例/地形区块索引保存非破坏覆盖，支持原组件移动/旋转/缩放/删除与地形移动/缩放/删除、原地形雕刻；撤销、重载、模型/地形渲染和碰撞同步。地形块拆分共享顶点、保护材质/烘焙信息，草花跟随支撑地形；植被支撑使用 2 米稀疏空间索引避免删除地形卡死。
- 修复变换输入 step 与三位小数不一致导致合法数值无法提交。原版覆盖当前保存于编辑器项目，不支持写入 Steam 补丁，导出时明确拒绝，避免静默遗漏；游戏安装资源未修改。
- Windows Steam 地图接入本机游戏 FMOD bank 背景音乐，支持暂停、静音、音量、偏好保存、切图和退出释放；不分发游戏音频/DLL。遇境使用游戏内 nincandlespace 原版变体，非完整剧情音乐触发模拟，浏览器/旧移动包尚未接入。
- 验证：core 9、render 52、editor 25、desktop 12 测试通过，默认另 8 项资源测试跳过；单独运行真实 Steam 音频测试通过，遇境输出峰值 0.17063329、静音/暂停 0、雨林 0.036441736；音乐控件 3 项测试通过。
- 最终 WASM 构建通过。真实鼠标原组件/地形选择、数值移动、删除/撤销、保存重载与原地形雕刻回归通过；编辑光影、地形/云/草花连续放置、重载行走和墙后遮挡回归通过，无着色器错误。墙后剔除正面仍为 1718→1070 次绘制，未就绪结果保持完整绘制。
- 发布产物：dist/SkyEditor-SourceEditMusic.exe，保留内置导入运行时。

## 2026-11-21 原地形覆盖渲染

- source_edits 按原 TerrainData chunk 索引提供非破坏移动、旋转、缩放、删除和双面精确三角形射线选择；每 chunk 私有化顶点，删除移除索引，保护跨块共享边界。源字节和原 ID 保留，撤销后重新从源生成。
- 精确保留原 material.indices 三角形归属，独立变换每材质法线，保留法线 w、材料及烘焙通道。先应用块世界变换，再应用世界坐标雕刻；官方深度、材质及云绘制统一上传最终拓扑。
- 原草花根部从源三角形匹配并在最终地形上进行重心插值，删除对应根部并重建 tile 边界；花朵法线跟随最终地形，烘焙照明字节保留。原版 GrassBlade 着色器保持草叶竖直。
- renderer CPU 回归覆盖共享顶点隔离、移动后拾取、删除/恢复、碰撞索引、材质分区、非均匀缩放法线以及移动后雕刻和植被跟随。cargo test -p sky-render --lib 共 51 项通过（含新增 3 项）；实际行走碰撞和 GPU 浏览器验证由集成验证补充。

## 2026-11-21 墙后遮挡剔除

- 新增 WebGL2 ANY_SAMPLES_PASSED_CONSERVATIVE 异步深度查询；包围盒只测试、不写颜色或深度，使用实际不透明表面作为遮挡源。静态不透明批次近到远提交，在目标自身绘制前查询；每帧最多发起 64 个查询，不同步等待 GPU。
- 查询结果兼容 WebGL 布尔与数值 0/1。精确相机矩阵、画布大小、图层过滤、资源及地形编辑变化使缓存失效；未知或未完成结果正常绘制，近裁剪面相交/无效边界保守保留。编辑放置期间每帧失效，防止预览地形造成旧遮挡。
- 隐藏静态批次停止模型绘制和材质提交；刚体运动保留便宜的 CPU 轨迹/边界计算以检测重新露出，隐藏时跳过矩阵 GPU 上传。骨骼、朝向相机及无法证明变形范围的特效仍保守更新；碰撞、传送与其他场景逻辑不因遮挡停止。未实现所有地形分块或骨骼角色的墙后暂停。
- 同视角强制全部可见/真实查询对照：MainStreet 正面 HUD 1718→1070 次绘制（约减少 38%），矩阵 bufferSubData 1→0 次/帧；右侧 41→39，其余两个方向保持不变。四方向裁去 UI 后像素 MAE 小于 0.001/255，差值大于 8 的像素比例为 0；没有人工目视检查。GPU 结果未就绪测试确认不读取结果且恢复完整绘制，无着色器/运行错误。
- 本机带统计 profiler 对照：出生点 HUD 72→126 FPS，CPU 11.7→7.7 ms；帧中位数 9.54→9.495 ms、P95 19.085→14.275 ms，HUD 波动较大，不保证用户机器达到相同帧率。
- 验证：render 46、editor 25 单元测试通过；最终 WASM 构建、遮挡/转向/未就绪回退、编辑光影、地形/云连续放置、保存/撤销/重载/行走回归通过。rustfmt 未安装，未自动格式化既有源码。记录 target/occlusion-final/report.json、target/mainstreet-occlusion-after.json；产物 dist/SkyEditor-WallOcclusion.exe，保留内置导入运行时，Steam 资源未修改。

## 2026-11-21 云巢原场景整帧性能

- 对未编辑 MainStreet 原场景做 1440×1000 同相机对照，定位主要瓶颈为 CPU/驱动提交：旧版每帧约 1,801 次 bufferData；静态模型按 shader/instance 缓存对象常量后约 116 次，变换、材质或 halo 朝向变化仍实时失效。材质成员长度只在创建时计算，场景释放时清理缓存。
- 官方地形深度及材质通道增加连续 256 三角形块的视锥筛选，合并相邻索引范围；节省不足 20% 或碎片超过 8 段时整批提交，避免剔除反而增加调用。地形编辑同步刷新边界；CloudShMesh 顶点位移保守保留完整绘制。静态透明物体逐实例剔除，动画、骨骼和相机相关特效保守保留。未实现墙后遮挡剔除。
- 静止相机与蜡烛数据复用两张光照 tile 纹理；删除植被和火焰通道中已知 GL 状态的同步查询。自动曝光保持 64×64 测量和原适应曲线，每四帧非阻塞检查并回读一次，减少 GPU/CPU 同步。
- 本机带统计与 CPU profiler 的浏览器对照：旧版出生点 42 FPS、帧时间中位数 23.80 ms；优化版两次 HUD 读数 95/71 FPS，中位数分别 9.525/9.570 ms（约下降 60%，HUD 与系统负载存在波动）。反向视角 39→32 次绘制、222,526→22,864 三角形。未承诺用户机器必达特定 FPS；出生点仍有约 1,700 次绘制和 WebGL 曝光回读成本。
- 验证：core 8、render 44、editor 25、desktop 10 项测试通过（另 7 项桌面资源测试跳过）；最终编辑光影、地形拖刷、云、草花、保存冲突、撤销、重载、行走回归通过。地形上传测试由写死旧资源顶点数改为识别实际 36 字节布局的地形 VBO。五方向固定时间像素差异与旧版重复采集控制组一致，未发现大面积漏绘；未进行人工截图目视验证。资源日志只有预期可选 __imports.json 与 favicon 404，无运行异常或着色器错误。
- 产物：dist/SkyEditor-CloudNestOptimized.exe，保留编辑光影和内置导入运行时；原版 Steam 资源未修改。性能记录：target/mainstreet-before.json、target/mainstreet-after.json、target/mainstreet-final.json；五方向像素对照：target/mainstreet-image-comparison-final.json。

## 2026-11-21 编辑光影与连续放置性能

- 编辑模式恢复场景原有光影，按用户设置启用阴影、AO、烘焙光照、材质、雾和后处理；绘制时仍禁用多采样运动模糊，避免交互帧重复渲染。
- 地形鼠标预览按场景版本及笔触参数缓存 CPU 网格，GPU 缓冲和 VAO 按网格身份复用；笔刷缩略图的草地来源只在场景切换时扫描。
- 地形增量缓存保留未变化的独立连通块，新增远处笔触只提取新块；缓存键包含烘焙光照和材质输入，切割、回填、合并、拆分和原始输入变化均核对与完整重建结果一致。32 个独立旧块追加 1 块的测试确认仅提取 1 块、复用 32 块。
- 云按规范化笔触键复用已有体积纹理，以包围盒扫描线分组替代稀疏场景的全量两两搜索；最终全分辨率步进限制在屏幕投影范围，近裁剪面相交时保守回退。
- 碰撞按实际参与碰撞的方块和地形副本变化失效；仅新增、移动云或植被时不再重建所有地形副本碰撞。地形雕刻和粘土变化仍更新地表版本与相应碰撞层。
- 验证：core 8、render 34、editor 25、desktop 10 项单元测试通过（desktop 另有 7 项资源测试忽略）；最终 WASM 和 Windows release 构建通过。浏览器完整编辑工作流、保存、撤销、重载及行走回归通过，编辑光影开关与原设置一致，无着色器错误；静止预览新增 GPU 缓冲/VAO 均为 0，静止云体积纹理不重复上传。
- 产物：`dist/SkyEditor-LitEditOptimized.exe`，保留内置导入运行时。未取得用户原场景同视角前后 FPS 对照；大量互相重叠笔触的单一连通块仍需重提取，云分组最坏情况仍可能两两相交。

## 2026-11-21 保存反馈与原版笔刷预览

- 编辑操作显示保存中、已保存或失败提示；实际写入本地存档成功后才提示已保存。保存冲突和容量等错误保留提示，不覆盖其他窗口的新存档。
- Steam 补丁导出、应用、更新和还原显示实际工作阶段，完成或失败后解除按钮锁定；未知总量使用不定进度，不模拟百分比。
- 编辑模式的云、圆形草地、草丛、花朵改为四张预览卡。云缩略图和鼠标预览读取原版体积云数据，使用 CloudFluffy 实际渲染。圆形草地复用地图 GEO0 草地材质、纹理和烘焙输入，通过 TerrainDepth/GrassSh 绘制；新笔触为低矮圆形草地，支持连续拖刷、雕刻、撤销和保存。缺少可用原版材质时明确提示。旧粘土存档保留原有外观。
- 真实 Steam 资源浏览器回归通过四类缩略图、保存成功及冲突、不定进度、圆形草地、云、草花、取消、撤销、重载和传送；core/render 共 35 项测试通过，桌面 10 项通过、7 项本地资源测试默认跳过。WASM 与 Windows release 构建通过。本轮未修改 Steam 安装目录，未进行游戏内视觉验证。
- 新圆形草地的实际浏览器存档通过原生 BIN 烘焙回读：7 笔新增 40 个地形区块、6,440 顶点、9,996 三角形，材质区域及原版附加数据检查通过，仅在内存中生成，未写入 Steam。
- 发布：`dist/SkyEditor-BrushFeedbackPreview.exe`。截图：`target/brush-feedback-workspace.png`、`target/brush-feedback-workspace-cloud.png`、`target/brush-feedback-workspace-clay.png`。

## 2026-11-21 同地图 Steam 补丁直接更新

- 同一地图再次点击「应用到 Steam」可直接更新，无需手动先还原。始终从首次原版备份重新生成，清除新版场景中已删除的旧修改；清空场景后应用可清除旧补丁内容。其他地图的补丁保持独立。
- 覆盖前校验当前文件和备份，先提交包含原件、上版哈希及新版哈希的备份，再替换关卡文件。写入失败自动恢复原版；中途退出后仍可识别更新前后文件并还原。外部修改或 Steam 更新导致哈希不匹配时拒绝覆盖。
- 隔离文件回归覆盖连续三次更新、删除旧地形修改、保留首次原件、外部修改拦截及中断后恢复。桌面测试 9 项通过，7 项资源测试默认跳过。本轮未改动实际 Steam 关卡。

## 2026-11-21 多地图 Steam 补丁共存

- 云巢、遇境等不同地图可分别应用，按地图路径保存独立备份。「还原当前地图」只恢复正在打开的地图，其他地图的补丁继续生效；同一地图更新前仍需先还原该地图。
- 兼容旧版 `steam-patch-active.zip`，无需先还原旧云巢补丁才能应用遇境。编辑器从各地图备份读取原版文件及文件大小，避免项目重复叠加和资源库指纹变化。
- 隔离文件回归通过：旧版云巢备份和新版遇境备份共存、大小写路径识别、同时读取两张地图原版数据、独立还原并逐字节核对。桌面测试 8 项通过，7 项本地资源测试默认跳过。本轮未修改实际 Steam 关卡文件，也未新增游戏内画面验证。

## 2026-11-21 云巢地形导出与笔刷上限

- Steam 补丁导出按 LVL0 区段表读取偏移，支持云巢的非对齐布局，并原样保留 GEO0 的版本化附加记录。云巢原版资源通过高度、粘土和体积云的导出回读，保留 108,028 字节附加数据。遇境原项目的补丁和还原回归通过。
- 移除高度与粘土笔刷各 256 笔的固定上限。存档往返和渲染回放验证到第 257 笔，保留项目存档容量和网格分块预算。

## 2026-11-21 Steam 自助应用和还原

- 桌面版的场景编辑底部可导出 ZIP，或确认后直接应用到已安装的 Steam 光遇。退出游戏后点击「还原 Steam 文件」即可恢复原件。备份保存在编辑器本地数据目录，应用和还原均核对哈希。补丁生效时，编辑器继续从备份读取原版关卡，项目存档继续叠加在原版上。
- 当前遇境项目的合并补丁回读通过，包含 121 笔粘土、51 个云节点、48 处草、24 处花、2 个方块和 4 个树冠。5 件缺少兼容绑定或需要单独烘焙的摆件会在报告中列出。云层导出需要目标地图已有可用的体积云网格。
- 当前遇境项目通过隔离安装测试。使用与桌面应用相同的文件写入和还原函数，把两个补丁文件写入原版资源副本，逐字节核对补丁，随后还原并逐字节核对原件。
- 打包版在隔离配置中打开当前遇境项目，导出的场景 JSON 保留 134 个节点和 121 笔粘土。点击「还原 Steam 文件」后，桌面回调正确报告当前没有待还原的补丁。
- 合并补丁实机试装期间，Steam 光遇日志记录 `Level load: CandleSpace` 和 `Recvd EnterGame`，窗口到第 131 秒仍有响应。退出后两份原版文件均恢复并通过 SHA-256 校验。日志见 `target/current-project-steam-candidate-104734/Sky.log`。窗口截图未捕获，游戏内画面和碰撞仍待验证。

## 2026-11-21 连续体积云与粘土地形

- 邻近的云朵笔触共用一个体积密度场。编辑器将密度写入原版稀疏体积格式，由本地 CloudFluffy 和细节纹理渲染。在遇境测试中，相邻的两笔共用一套渲染通道，远处第三笔单独绘制。

- 遇境的本地 `BstBaked.meshes` 是分块烘焙的三角网格，GEO0 顶点记录含材质索引、混合权重和烘焙光照。地形笔刷生成新的连续网格，复用地图现有的材质及烘焙输入，通过原版地形通道渲染。
- 场景编辑 → 地面 → 新增地形 · 铺土。按住左键连续铺土，可从地面延伸或用放置距离在空中起笔。雕刻新增地形 · 挖土可削掉已铺的体积，之后可重新铺上。松手保存并生成碰撞，Esc 取消，支持撤销和地图重置。
- 原版遇境资源的浏览器回归验证了连续补点、挖土命中新增地形、重载与撤销。粘土保存在项目中。Steam 补丁导出会列出未导出的粘土笔触。

## 2026-11-21 原版体积云、地形区块与地图重置

- 云朵笔刷读取当前资源库的原版体积云数据，使用 `CloudFluffy` 渲染。当前地图缺少可用数据时，尝试读取同一资源库的暴风眼云数据。
- 「地面 → 新增地形」取样当前地图的游戏地形区块，保留原版网格、材质权重、法线和烘焙光照。放置后的区块使用同一套变换生成绘制和碰撞。旧圆盘节点停止绘制。新增区块目前保存在项目中。
- 「重置地图编辑」清除当前地图的地形笔触与自建节点，并恢复到加载时的地形。遇境浏览器回归对比了重置前后和撤销后的顶点数据。测试补丁曾作为 Steam 遇境的加载基线。恢复原件后，重新打开地图即可载入原版地形作为重置基线。

## 2026-11-21 独立地形与地图编辑重置

- 「地面 → 新增地形」按鼠标方向在镜头前创建独立的有碰撞地块，可以在没有原地表的位置放置。半径、放置距离和厚度可调，支持点击、拖放和选中后调整变换。地块保存到场景编辑存档，当前 Steam 补丁导出不包含这类独立地块。
- 工作区底部的「重置地图编辑」确认后清空当前项目、当前地图的自建节点与地形笔触。可在离开地图前撤销。

## 2026-11-21 地形与云朵笔刷

- 场景编辑 → 地面：按住左键拖动可连续抬高、压低或抹平。半径控制范围，力度控制抬降幅度或抹平比例，默认力度为 0.2。抹平以这一划的起点地表高度为基准。
- 地形工具切换到「选择并拖动」后，指向已刷过的区域可预览选中的笔触，按住左键可沿地面移动该笔触。拖动时实时预览，松开统一保存并更新碰撞，Esc 取消，Ctrl+Z 撤销上一划。旧笔触仍按原来的高度和坡度回放。
- 云朵笔刷拖动时沿同一深度补齐采样。相邻笔迹共用体积密度并融合，仍可单独擦除，原版关卡云走原有渲染路径。WebGL2 实测相邻云体连通、分离云体保留间隙、前景可遮挡。遇境工作区回归验证了实时地形上传、拖刷、取消、移动、撤销和云笔刷绘制。

## 2026-11-21 Steam 遇境补丁试用

- 在游戏关闭时，将 `target/latest-home-auto-patch-final.zip` 中的 `Objects.level.bin` 和 `BstBaked.meshes` 安装到本机 Steam 版遇境（CandleSpace）。替换前备份了两份原件，安装后核对了两份补丁的 SHA-256。此包包含 172 笔地形修改、5 个神龛符号和 5 个树冠。
- 补丁已留在 Steam 安装目录。用户从 Steam 启动后确认可以正常进入遇境，地形与摆件同时安装的版本通过了本次关卡加载实测。当前两份安装文件的哈希仍匹配补丁。10 个摆件已写入对象表，但 Steam 客户端是否实际绘制这些摆件仍未验证。另有 13 个摆件未导出。碰撞也待验证。
- 恢复时先退出游戏，再从 `target/steam-home-trial-20261121-000347/` 取出两份 `.original` 备份，去掉备份后缀并覆盖遇境目录中的对应文件。也可以在 Steam 中验证游戏文件完整性。

## 2026-11-20 一键导出 Steam 地图补丁

- 在 Windows 桌面版打开 Steam 项目，进入场景编辑，点击「导出 Steam 补丁」并选择 ZIP 保存位置。编辑器在本地校验地图与资源库，自动烘焙地形，查找摆件材质并检查着色器要求的顶点属性。原有「导出 JSON」可继续用于交换场景存档。
- ZIP 中的 `patch/` 保存生成文件，`backup/` 保存对应原件，`manifest.json` 记录文件 SHA-256 和跳过原因。导出通过只读方式访问 Steam 资源。
- 用最新遇境存档验证，172 笔地形全部写入，23 个摆件中写入 10 个（5 个神龛符号、5 个树冠）。9 个神龛顶缺少已验证的材质绑定，1 个冥想坛和 3 个神龛灯缺少本关已验证的资源注册。补丁及备份通过回读和哈希核对。随后通过了上文记录的 Steam 遇境加载实测。

## 2026-11-20 遇境导出 Steam 试跑

- 从「遇境魔改?」提取 23 个摆件和 172 笔地形修改。SkyToolkit 生成的对象 BIN 通过 Rust 回读，追加 19 个摆件。冥想坛和 3 个神龛灯缺少已验证的遇境资源绑定。地形全部烘焙，回读的 30,838 个顶点与编辑器回放逐字节一致。
- Steam 0.35.2.426499 原版对照进入遇境并生成角色。对象与地形一起替换时，客户端加载 CandleSpace 后报 `VertexLayout does not supply attribute Attr_Light0, required by shader MeshSh`，约 7 秒退出。保留原版对象、只替换地形时，日志确认加载遇境、生成角色并收到 EnterGame，窗口在试跑期间保持响应至第 61 秒。地形视觉和碰撞待验证。
- 试跑后恢复了两份 Steam 原件，并校验 SHA-256 与试跑前一致。

## 2026-11-20 项目管理器

- Windows 启动进入铺满窗口的深色项目管理器。确认删除后，只清理选中项目及其本地存档，保留游戏资源和已导出的项目文件。项目可使用 Steam、转换新的 APK / IPA / ZIP，或复用已导入包体。双击最近项目恢复上次成功载入的地图，新项目优先打开遇境。
- 项目列表和自动保存使用当前 WebView2 或浏览器的本地存储。节点编辑、传送目标覆盖和镜头轨道按项目隔离。`.skyproj` 可手动导出并导入为独立副本，包含这些存档和资源引用。跨设备恢复需要相匹配的资源库和旧包体导入标识。原有编辑器存档仍可从旧模式访问。
- WebView2 实测 Steam 与已导入 iOS 包体新建、双击恢复、项目文件导出再导入、重启后保留最近项目。新包体转换使用已有导入器，预览包已内嵌运行时。本次没有重新转换各格式的包体。

## 2026-11-20 原版去饱和雾合成预览

- 编辑器读取关卡中自动启动的 `CameraDesaturationEffect`，在雾合成中选择 Steam 资源提供的 `FogUpsampleSaturationSpheres`。每帧提交最近的有效球体，最多 12 个。球体半径采用标记缩放长度，动态 Cham 参数暂用中性值。
- Chrome 用 Steam 资源验证姆明山谷上传 12 个球体、Night_StoryBook 上传 11 个球体，两张图均执行该着色器且无链接错误。故事空间保持关卡原有配置。WASM 和桌面发行版构建通过。[Windows 预览版](../dist/SkyEditor-StoryPreview.exe)

## 2026-11-20 故事空间原生相机效果逆向

- 继续追踪首次进入与引导进度标志。`sub_140982CC0` 的一处调用把二者合成的布尔值传给 `sub_14097EBB0` 的第 13 个参数，下游将它写入传送门条目的 `Enabled`，并用于部分条目内容分支。另一处调用将该值传入较早的参数位置，现有反编译未完整恢复该位置的用途。已确认的 `Enabled` 字段与 `FogUpsampleArtbook` 的渲染状态分属不同对象。[进度标志](../target/story-native/f_140982cc0.c#L2370) · [传参](../target/story-native/f_140982cc0.c#L2864) · [写入 Enabled](../target/story-native/f_14097ebb0.c#L586)
- 反查 `sub_140F1DAF0` 后定位到 `MicrodarknessBarn`。其 `Update` 检查 `global_nature_2026`，`OnLevelUnload` 调用清理函数。该函数内部有写入绘本开关 `1` 的分支，但 IDA 数据库中找到的两个直接调用点都执行 `xor r8d, r8d`，进入关闭分支。读 Steam 安装目录下 176 个 `Objects.level.bin` 搜索以 NUL 结尾的类型名，只有 `Prairie_Island` 命中 `MicrodarknessController`。`MainStreet_StorySpace` 未命中这项或两种相机效果类型。这里的字符串扫描用于交叉核对，实际对象类型以关卡解析为准。[控制器注册与回调](../target/story-native/f_140f23ae0.c#L855) · [更新条件](../target/story-native/f_140f1c790.c#L37) · [开关分支](../target/story-native/f_140f1daf0.c#L53)
- `sub_14135AAB0` 和 `sub_14135AB10` 分别注册为 `kRenderArtBookEffectFn` 与 `kRenderSatSpheresEffectFn`，属于独立的 tweak 回调。绘本开关 `sub_141446260` 的其余静态调用点来自 `sub_1415130C0` 与 `sub_141513240`。当前未发现故事空间入口直接调用绘本开关。实际关卡解析证实故事空间与 WorldEmpty 均没有绘本、去饱和或 MicrodarknessController 实例，姆明山谷有 1 个去饱和实例。[汇编交叉引用与实例计数](../target/story-native/artbook-callers.md)[tweak 注册](../target/story-native/f_14135ce90.c#L724) · [绘本动作更新](../target/story-native/f_1415130c0.c#L87)

- Steam Windows 客户端将绘本描边 `FogUpsampleArtbook` 和局部去饱和 `FogUpsampleSaturationSpheres` 注册为独立雾合成变体，由各自的渲染状态控制。去饱和动作逐帧处理关卡标记，筛选和排序后最多提交 12 个球体，并上传强度、反相与亮度权重。[原生变体注册](../target/story-native/u_satSphere.txt#L1488) · [球体更新](../target/story-native/f_141513410.c#L254)
- `MainStreet_StorySpace` 和它引用的 `WorldEmpty` 都没有这两种相机效果对象，已检查的入场事件也没有显式开启它们。原生入口读取 `OnboardedInStorySpace` 和 `first_loaded_MainStreet_StorySpace`，当前证据未把这些进度标志连到任一渲染开关。姆明山谷 `Night_ValleyForest` 则有自动启动的 `CameraDesaturationEffect`。编辑器目前使用普通雾合成，尚未绑定这两种变体。以上结论来自静态检查，特定剧情入口的最终画面和切图时的效果状态仍待实机比对。[入口资源](../target/story-followup/entry-and-fog.md) · [原生入口分支](../target/story-native/f_140982cc0.c#L2370)

## 2026-11-20 植被光照与故事空间复查

- HugeMoon 的 #218 和 NightDesert 的 #1788、#3282 使用两种原版叶片着色器。两者都采样 `u_windPattern`。编辑器已请求原版 `Noise2Ch.ktx` 并用于草叶，模型采样器解析器缺少这项绑定，导致相应批次回退。两种原版程序均无 LOD0 烘焙光照顶点输入，且目前使用固定灰色环境探针。探针来源及其亮度影响待实机验证。[材质证据](../target/foliage-followup/findings.md)
- Night_StoryBook 草叶的 GEO0 光照编码与当前 `GrassBlade-13f` 的顶点属性绑定相符。局部灯光 PR/CS 纹理目前使用黑色占位。原版 `GrassBladeNew` 的草叶分布和遮蔽差异仍待验证。
- 扫描 116 个 Steam 关卡对象文件，找到六个引用 `MainStreet_StorySpace` 的地图。四条 `LevelLink` 的 `sharedObjects` 均为空，加载事件无显式相机特效调用。姆明山谷 `Night_ValleyForest` 配置了自动启动的去饱和效果，关卡引用 55 个标记，官方雾着色器最多接收 12 个球体。切图状态和球体选择规则仍待确认。[入口与雾变体证据](../target/story-followup/entry-and-fog.md)

## 2026-11-20 原版植被材质与姆明场景排查

- 恢复 `MeshFoliage*` 的原版材质绘制路径。Steam 的 `13f` 普通和发光叶片程序自带透明裁切。Chrome 在用户指定的四个机位检测到原版树叶程序实际绘制，无链接错误。烘焙光照继续走已有 LOD0 绑定。HugeMoon 与 NightDesert 机位附近核查的 DoB 灌木没有可匹配的烘焙数据，仍依赖编辑器默认光照输入，亮度尚未与原版实机对照。
- Night_StoryBook 的草叶已经在调用原版 `GrassBlade`，并从 GEO0 地形采样烘焙光照。尚未确认缺失的草叶遮蔽通道。维持现有草地输入和曝光。
- 原版关卡表将姆明山谷列为 `Night_ValleyForest`。这里和 `Night_StoryBook` 都有自动启动的 `CameraDesaturationEffect`，`MainStreet_StorySpace` 没有该效果对象。原版 `FogUpsampleSaturationSpheres` 最多接收 12 个球体，山谷数据引用 55 个标记。选取规则、缩放到半径的转换和边缘参数仍缺运行时证据，暂未接线。

## 2026-11-20 原版雨滴材质与关卡水面

- 降雨优先通过现有 SPIR-V 管线从 Steam 资源读取原版 `RainDrop` 着色器。该材质在顶点阶段采样环境立方贴图，雨线无需二维贴图。粒子发射仍由编辑器预览实现，复用关卡雨量、下落速度和自动启动标记。原版着色器缺失或无法绑定时用旧预览回退。屏幕挂水和溅水属于独立效果。
- 读取关卡中启用了 `renderSurface` 的局部 `Water`，保留原始范围、海面设置和各水面的运动轨道。埋骨之地 RainMid 有 5 处启用的局部水面，另有 1 处在关卡中关闭。
- Chrome WebGL2 记录确认 RainMid、RainForest、水试炼、风试炼使用 `RainDrop`，晨岛没有降雨。RainMid、RainForest、水试炼、晨岛提交了水面绘制，风试炼没有提交水面。RainMid 的 5 处水面均已提交，但 8 个测试机位的最终画面对照未确认可见水面。深度诊断指向地形遮挡，暂保留关卡原始高度。

## 2026-11-20 场景设置与雨林降雨

- 左侧图层面板提供自动传送、显示蜡烛和显示光翼，默认开启并保存到本地。右侧保留渲染设置。手动点选传送标记仍可用。普通浏览左栏移除放置物体与传送目的地，相关操作在编辑工作区中使用。
- 从原版关卡的 SetRainParams 读取雨量、下落速度及自动启动标记。雨滴由编辑器自写的着色器生成，使用场景深度做遮挡。雨林中依赖剧情触发的降雨使用关卡自带的下雨预设。开启系统减少动态效果时只显示少量静止雨滴。
- 47 项原生测试通过。Chrome 验证 RainForest 有动态雨滴，切到 Dawn 后清除，三个设置跨页面加载保留，编辑工作区和放置回归通过。WASM 和 Windows 发行版构建通过。旧预览程序正在运行，新版单独保存为 [SkyEditor-ScenePreview.exe](../dist/SkyEditor-ScenePreview.exe)。

## 2026-11-20 实时放置预览与组件材质复查

- 选中组件或基础形状后，鼠标在场景内实时显示蓝色半透明模型，复用实际放置的落点和变换。地形、植被、云和擦除工具显示实际笔刷范围。挖低时在原地面标出受影响区域。仅悬停不写入场景，离开画布或右键转动镜头时清除预览。
- 对本机 Steam 资源库进行只读审计，116 张关卡解析无错误。1,219 个组件中，有贴图的从 893 增至 894，仅绑定原始底色的从 1 增至 12，尚无绑定的从 325 降至 313。蓝色秋千座使用 OutfitDefs 指定的 LandColTex。首页仍有 5 个帐篷只有已识别的碰撞网格引用和运行时模型类型，尚未确认原始材质。
- 22 项原生单元测试通过，WASM 和 Windows 桌面发行版构建通过。Chrome 在遇境验证了 JarCrate 预览随鼠标移动、地形预览随半径变化、离开画布清除预览，以及悬停期间场景存档无变化。编辑工作区完整回归通过。[桌面预览版](../dist/SkyEditor-TitlePreview.exe)已更新。

## 2026-11-20 资产库组件贴图

- 首次打开编辑工作区时，工作线程只读扫描当前资源库的关卡对象，按完整网格路径补齐材质。已有贴图绑定优先，只有纯色绑定时可用关卡里的贴图替换。扫描完成后刷新缩略图和已放置模型。
- Chrome 在 Steam 版遇境的「组件」分类搜索并放置 JarCrate，缩略图和场景模型均绑定 512×512 与 16×64 两张贴图。组件首页的截图对比含半透明面板背景，不能用于判定单项贴图覆盖。缺少可用材质绑定的网格仍会显示纯色。
- 20 项单元测试通过。WASM 与桌面发行版构建通过，[桌面预览版](../dist/SkyEditor-TitlePreview.exe)已更新。

## 2026-11-20 编辑器摆件贴图

- 资源索引完成时读取当前资源库的 `PlaceableDefs.json`，让摆件缩略图和放置到场景后的模型共用默认贴图配置。同一网格有多个配置时使用第一组可解析的默认配置。缺少定义的资源仍可沿用从关卡对象读取的材质。
- 19 项单元测试通过，WASM 和桌面发行版构建通过。Chrome 在 Steam 版 CandleSpace 验证了小木凳缩略图和放置模型，均绑定 512×512 与 32×64 两张贴图。[桌面预览版](../dist/SkyEditor-TitlePreview.exe)已更新。

## 2026-11-20 纯黑菜单

- 标题和选图改用纯黑背景，保留无边框卡片。标题入口不再查询或加载 TitleWater。
- 后续关卡 BIN 导出沿用[遇境交接记录](home-handoff/README.md)中的候选文件与解析证据。原客户端实际载入仍待验证。

## 2026-11-20 TitleWater 标题页与选图

- 启动进入独立标题页，「开始旅程」打开地图列表，首次无已选资源时进入资源选择。地图页保留搜索、版本切换和原有导入入口，「返回标题」复用已加载的场景。样式见 [title.css](../web/title.css)。
- 真实关卡来自本机已导入的 iOS LA 0.1.7 资源库，Chrome 和 WebView2 均加载成功。实测镜头为 (3.1, 3.6, 8.2)，yaw 173°、pitch −4°、roll 0°。关卡解析得到 146 个对象、7 个实例和 32,879 个地形顶点。
- 本机 Steam 资源没有 TitleWater 关卡。切换 Steam 后显示静态标题背景与状态提示，可正常打开 116 张地图的列表。Chrome 实测搜索 CandleSpace、返回标题、首次选择资源、390×500 窗口无横向溢出，以及选图进入 CandleSpace。WebView2 实测旧版的 24 张地图、导入入口和返回标题焦点。
- Release WASM、wasm-bindgen 和 Windows 桌面构建通过。单独保存 [标题预览 EXE](../dist/SkyEditor-TitlePreview.exe)，沿用本机资源库，原发布文件保留。截图见 [WebView2 标题页](../target/sky-title-webview2.png)。
- 标题和选图使用无边框磨砂卡片与柔和阴影，移除装饰圆环、SVG 纹理和标语。WebView2 验证了磨砂、搜索、返回焦点及 390×500 和 320×390 窗口布局。截图见 [标题页](../target/sky-title-webview2.png) 和 [选图页](../target/sky-maps-webview2.png)。
- 标题和选图使用无边框磨砂卡片与柔和阴影，移除装饰圆环、SVG 纹理和标语。WebView2 验证了磨砂、搜索、返回焦点及 390×500 和 320×390 窗口布局。截图见 [标题页](../target/sky-title-webview2.png) 和 [选图页](../target/sky-maps-webview2.png)。

## 2026-11-19 TitleWater 游戏主菜单（暂停，尚未交付）

- 用户要求美化版本与地图选择页，做成游戏主界面；背景使用 TitleWater，固定相机位置 (3.1, 3.6, 8.2)，face 173°，up/down -4°，roll 0°。节点功能由用户朋友负责。随后用户要求停止开发，先记录到文档。
- UI 初稿已写入 [index.html](../web/index.html) 与 [style.css](../web/style.css)：标题、版本选择、搜索、导入入口、地图分区列表及深色透明覆盖层，保留原控件 ID。当前布局仍偏全宽地图列表，尚未做实机视觉验收。
- [app.rs](../crates/sky-editor/src/app.rs) 新增 menu_scene、set_menu_canvas 和 reset_scene(menu: bool)，复用现有 WebGL canvas 与关卡加载器。菜单尝试从当前索引读取 TitleWater，把画布移入 menu-background；选地图时放回 viewport，并用 generation 取消过期加载。菜单镜头 yaw=173°、pitch=-4°，转换为弧度。
- [viewport.rs](../crates/sky-editor/src/viewport.rs) 新增菜单渲染分支与输入隔离，菜单不更新编辑器相机 HUD / URL，不触发步行、摆放和传送；减少动态效果设置固定场景动画时间。菜单加载分支跳过 lastLevel 写入、已保存编辑数据应用和普通编辑器 UI 更新。以上为代码实现，仍需运行回归确认。
- Rust 实现代理报告 WASM cargo check、cargo build 与局部 git diff --check 通过。尚未重新生成浏览器绑定文件、实测 TitleWater 背景、测试地图点击 / 版本切换 / 快速切图 / 深链接，也未重新打包 Windows EXE。dist 发布版未更新。
- 已知待办：移除无实际绑定的 ⌘ K 提示；复核 ARCHIVE / 03、相机参数页脚及装饰圆环是否保留；调整为更像游戏主界面的构图；验证小窗口布局。当前机器 Steam assets 路径尚未重新定位，旧文档的 D 盘 Steam 路径不存在；不能据此判断资源缺失。全盘 glob 遇系统目录拒绝访问且输出过大，后续应从 Steam 库配置 / 桌面配置定向定位。
- 恢复时先阅读上述四个源码文件的当前内容，保留仓库已有的历史未提交修改。先完成真实资源浏览器验收，再用现有构建脚本生成并验证 Windows 候选包；不要把当前初稿标记为交付完成。

## 2026-11-19 遇境原客户端发布检查

- 已核对 Steam 遇境编辑快照 `target/home-user.scene.json` 的 SHA-256 为 `adbdfaa09e56e65f384d6a95a28ccd864c92a476e7c35650889bc0a96fa5c0da`。当前导出按钮只下载编辑器场景 JSON。旧版转换器只升级 `BstBaked.meshes`，不读取编辑场景。
- Steam 遇境含 `Objects.level.bin`、`BstBaked.meshes` 和生成的 `Resources.lua`。已检查项目文档、Steam 安装目录及 `Sky Tools` 的候选工具，暂未定位到能发布完整编辑场景的入口。原客户端加载未验证，未写入 Steam 安装目录。

- 根据用户指出的 `Sky Tools` 路径复查，`SkyToolkit.zip` 中的 `bin_json_conv.py` 对 Steam 版原始遇境 10,094 条对象做了 BIN → JSON → BIN → JSON 往返，语义一致。`bin编辑.html` 的保存操作经实测逐字节复制输入。原始对象记录保持原样，追加 5 条装饰 `LevelMesh` 后，独立 Rust 解析得到 10,099 条对象和 701 条 LevelMesh。椅子使用近似材质。
- 用 `sky_meshes_editor.py` 的 GEO0 写入器和随 `old-to-new.zip` 提供的 meshoptimizer 编解码器导出地形。补齐了原工具未保留的头字段及区段对齐。重新解析的 30,838 个顶点与 Rust 笔触回放结果逐字节相同，69 笔修改了 11,022 个顶点高度，原索引、LOD0 和 METR 保留。
- 本机候选文件在 `target/native-home/CandleSpace/`，只包含地形和 5 件摆放道具的改动。21 处云、16 处草、28 处花仍在原 JSON，碰撞和原客户端加载未验证。随后进行了两次 Steam 原客户端试跑，首次观察到正常响应的窗口，但两次均未取得候选资源已加载的证据。试跑结束后原件已恢复，安装目录的两个文件再次通过原始 SHA-256 校验。详见[遇境原客户端交接](home-handoff/README.md)。

## 2026-11-19 Steam 遇境 Windows 单机试玩

用户随后明确要求由《光遇》原客户端加载编辑后的遇境。下述独立试玩包未达到该目标，Steam 游戏目录未改动。Steam 商店页未列出创意工坊或地图导入功能，原生加载路径尚未验证。

- 从编辑器 WebView2 的 Steam CandleSpace 存档提取版本 3 快照，包含 70 个节点（21 云、16 草、28 花、5 资产）和 69 处地形笔触。打包脚本通过 `-HomeScene` 嵌入快照，启动时校验 Steam 资源库指纹并加载编辑后的地形及碰撞。
- 播放器使用独立 WebView2 配置，直接从出生点进入第一人称步行。沿用本机 Steam 资源读取，关闭编辑面板和 localhost 服务器。目标机器需要相匹配的 Steam assets 与 WebView2。
- 运行最终候选 EXE，验证内嵌 JSON 与原快照逐字一致，编辑存档命名空间为空，CandleSpace 成功渲染，按 D 移动约 3.05 米。编辑器和桌面合计 20 个单元测试通过。此次未在另一台电脑验证资源目录选择。

## 2026-11-19 体积云、植被、原地形雕刻与资产材质

- 云笔刷调用已安装的 `CloudFluffy` 体积渲染和官方合成，读取原始关卡的烘焙云格与噪声。缺少可用云格时尝试本机 `Storm` 资源。编辑器把每笔的相机光线和太阳方向变换到原始云格裁片。裁片尺寸有限，烘焙环境光来自源区域。
- 草和花笔刷将布点送入安装资源中的 `GrassBlade` 和 `Flower` 渲染路径，沿用关卡风区及本机贴图。布点参数由编辑器控制。
- 地形笔刷按高度与 X/Z 坡度修改原地形顶点、法线和步行碰撞。保留原始拓扑、材质、阴影及 AO 烘焙数据。版本 3 场景 JSON 记录笔触并兼容旧节点，原资源只读。雕刻精度受原网格密度限制。
- 资产卡片与放置模型改用同一套材质绑定。按完整模型路径从已加载关卡查找原始漫反射纹理、色调、UV 和透明裁切。未知材质使用中性灰。此前的粉色来自散装网格的调试顶点色。预览使用简化光照。

- Windows 发布包和 Chrome 回归通过。遇境验证缩略图有可见像素、放置资产持久化并绘制材质、原地形笔触擦除和撤销、三个笔刷各自产生绘制，以及节点保存、重载和步行传送。两处机位分别做了云笔触添加与撤销的截图；测试未逐像素验证与游戏客户端一致。

## Windows 单文件离线导入

- 发布版内嵌官方 Windows x64 Python 3.14.10 与 Node.js 26.13.1 及许可证。构建时校验上游 SHA256，导入时解压到独立临时目录，通过绝对路径执行，并在完成时清理。
- 将 PATH 限定为系统目录，确认无法解析 Python 和 Node.js 命令后，实际转换 Android APK 3 张地图、iOS IPA 24 张地图和资源 ZIP 1 张地图。逐个检查输出 LVL0 0x3D，并验证临时目录清理。

## 2026-11-19 可视化编辑卡片

- 编辑界面拆成左侧资产库、底部笔刷、右侧属性三张独立卡片，中央保留可点击视口。资产库按家具、组件、场景等分类分页，缩略图由本地模型几何和顶点色生成。云、地面、草和花显示笔刷几何预览。点击预览后可直接在视口放置或刷绘。
- 属性卡可编辑 XYZ 位置、旋转（度）和缩放，修改接入原有保存和撤销。缩略图独立于主视口渲染，按需加载并在切换资源库时清空缓存。
- Chrome 连到 Windows 发布候选包，实测分类切换和分页、模型预览与放置、四类笔刷、擦除撤销、属性输入和轴拖拽、重载恢复及步行跨图。旧版可执行文件运行中，新版以 `dist/SkyEditor-cards.exe` 单独交付。

## 2026-11-19 场景编辑工作区

- 镜头按钮旁新增场景编辑开关，底部工作区提供分类搜索、节点列表、放置、刷绘、擦除和撤销。云朵、地面、草、花使用原创预览几何。调节半径可改变覆盖范围，密度可改变散布数量或地面笔触间距。散装模型使用顶点色预览，因为模型文件中缺少关卡实例的材质绑定。
- 节点按资源库和关卡自动保存，支持 JSON 导入导出与版本 1 方块。版本 2 记录稳定 ID、世界坐标、旋转、缩放、资产路径和传送目的地。方块与刷出的地面参与步行碰撞。选择节点后可拖拽 XYZ 轴，G／R／S 切换变换。
- 传送门支持同图及跨图目的地，并可指定目标存档点 ID。退出编辑后通过步行进入触发区。存档点按资源库与关卡记忆，地面和传送门均为增量节点。场景 JSON 保留可由未来运行时读取的数据，独立平台包仍需实现。
- 34 项 Rust 测试通过。Chrome 连接 Windows 发布包的本地服务，验证四种笔刷、擦除与撤销、拖动 X 轴、重载恢复，以及实际步行穿过自建传送门从遇境抵达晨岛。原有方块在重载后仍支持角色落地，撤销后恢复原地面。

## 2026-11-19 方块节点接入步行碰撞

- 渲染与步行碰撞共用 `sky-core` 的单位方块几何。保存成功后立即同步碰撞，撤销时同步移除。关卡重新加载后，在创建步行角色前恢复已保存节点的碰撞。原始 BIN 保持只读，已有版本 1 节点存档可直接使用。
- 方块碰撞单独更新，与原关卡碰撞取最近命中。角色可以被方块侧面挡住、落到顶面，放置时也可拾取方块顶面继续堆叠。Rust 测试覆盖挡路、落地及移除后回到原地面。Chrome 在遇境验证重新加载后角色能站在原方块顶面，撤销后同一位置落回地面，地图间存档隔离。Windows 打包通过，浏览器回归运行于独立端口的发布 WASM。

## 2026-11-19 四种资源导入入口

- 桌面地图页提供 APK / IPA / ZIP 文件选择和 assets 文件夹选择。接受 Steam 游戏根目录、data 或 assets 目录。切换目录后重新生成只读索引，资源库列表支持切回 Steam，并记住所选版本。
- 样本转换通过：Android 0.8.3 APK 3 关、iOS LA 0.1.7 IPA 24 关、独立资源 ZIP 1 关。Chrome 在发布候选版验证 Android、iOS 与 Steam 切换，恢复 Steam 选择后识别 116 关并打开遇境。遇境放置两块、重开恢复、撤销及地图隔离通过。

## 2026-11-19 物体放置第一阶段

- 新增 `sky-core::scene_edits`。版本 1 的节点记录包含资源库指纹、关卡目录、递增 ID、类型和 Y 朝上的世界坐标。编辑器按资源库和关卡自动保存 JSON，保留不兼容记录，原始资源仅用于读取。
- 视口拾取复用步行碰撞，点击 200 米内平缓表面放置原创单位方块。方块进入不透明深度绘制，同一帧可用一次实例化绘制处理所有方块。放置节点当前为装饰，不加入角色碰撞。
- 桌面从同一存储源恢复节点。存档目前随 WebView 或浏览器的本地存储配置保留。将来独立 Android 试玩端可读取同一份节点数据格式。

## 2026-11-19 ZIP 导入与版本筛选

- 桌面文件选择器支持 ZIP，可读取含地图资源的 ZIP 或内含 APK / IPA 的 ZIP。用 0.8.3 分包 ZIP 导入 3 张地图，用独立遇境资源 ZIP 导入 1 张地图。
- 导入完成后进入该版本。关卡列表和传送目的地只使用当前版本的地图。启动时恢复上次选中的版本。Chrome 验证 Android 显示 3 张地图、iOS 显示 24 张，切换后重新打开保留选择。

## 2026-11-19 手机原包 PVR 贴图

- 旧版资源库优先解析对应包中的 PVR v3 贴图。后台解码保留 mip 链，经现有 RGBA8 上传路径进入 WebGL。两套样本共解码 373 张贴图及 1,818 层 mip，覆盖 Android ETC2 RGBA8 和 iOS PVRTC1 RGBA 2/4 bpp。PNG 尚未接入材质读取。
- Chrome 通过桌面候选版验证 Android 遇境和 iOS 晨岛的后台解码像素进入 WebGL，包含石材、地面和门框贴图。Android 晨岛和 iOS 晨岛终点的大蜡烛样本机位分别捕获 17 次和 8 次 Candle 绘制，两处均捕获 Flame 和雾合成绘制。蜡烛保持原记录缩放，网格类型映射仍是编辑器预览值。

## 2026-11-19 Windows 发布包加固

- 新增独立发布脚本 `scripts/build_hardened.ps1`。固定 BLA 3.5.1，使用 `maximum` 档加固生成的 WASM 和最终 Windows PE，剔除暂存目录里的源映射。开发目录 `web/` 和游戏资源无需修改即可重新构建。
- Node 验证加固 WASM 可以编译，保留原有 301 个导入及 29 个导出。Windows 桌面两项路由测试通过。EXE 由 3,710,464 字节降至 3,488,256 字节。
- 在桌面和 Web 入口加入授权说明。BLA 增加静态分析成本，离线客户端运行时仍可被观察。
- 通过桌面版 8137 服务用 Chrome 在 RTX 5070 上测 MainStreet 固定机位（1600×900，预热 3.5 秒，采样 3×5 秒）。三轮 FPS 中位数 57.29 → 61.28，同为 1,563 次绘制和 1,162,282 个三角形，关卡报告加载 2.8 秒。两个版本均打开 iOS 旧版遇境，尚未比较其稳定帧画面。
- 已将同一 SHA-256 的候选文件发布为 `dist/SkyEditor.exe`，上一版保留于 `dist/SkyEditor.pre-bla.exe`。

## 2026-11-19 旧版传送门步行复测

- Chrome 连接当前发布 EXE 的 8137 服务，从 iOS LA 0.1.7 晨岛机位 `64.4,39.4,136.4,-0.785398,0` 选择原本通往 DawnEnd 的传送门 BstNode_161，将目的地改成同一资源库的 Rain。刷新后确认设置仍在。按 G 进入步行模式，再按 W 沿地面走入入口，实际切换到旧版 `zlegacy/Data/Levels/Rain`。测试结束恢复原目的地。
- Android 0.8.3 遇境也通过同一发布 EXE 的步行回归。选择黎明之环入口 `BstNode_2753888319` 并把目的地明确设为旧版 `zlegacy/Data/Levels/Dawn`，刷新后检查保存值。从 `8.6,2.2,0.0,1.938,0` 按 G、W 沿门洞前进，约 0.75 秒后在 `(11.2, 1.7, 1.0)` 触发切换，并确认 Dawn 完成加载。测试结束恢复原设置。

## 2026-11-19 旧版 APK / IPA 导入

- 桌面端支持导入本地 APK、含 split APK 的外层归档和 IPA。两套地图资源保存在独立目录中，优先使用对应包的模型和可读贴图。Windows 转换入口需要 PATH 中的 Python 3 和 Node.js。
- 两个样本共转换 27 个 LVL0 文件。Android 有 3 个，iOS 有 24 个。转换保留烘焙顶点光照及关卡边界，旧云层距离场存在近似。Android 遇境有 31,801 个地形顶点。iOS 遇境源文件不含地形组或裙边，保留 320 个静态模型的光照记录。iOS 晨岛和晨岛终点分别解出 71,954 和 60,262 个地形顶点。
- 旧版环境字段进入现有编辑器的光照与雾渲染。部分手机贴图格式缺少对应路径或受解码支持限制。兼容预览的画面仍以可读的本地资源和当前着色器为准。
- Chrome 通过桌面 EXE 的本地服务加载两个包的遇境和晨岛。四个样本都捕获到 Flame 和雾合成绘制。Android 晨岛、iOS 遇境和 iOS 晨岛分别捕获到 17、56、48 次 Candle 绘制。旧版大型蜡烛的类型与绑定仍未核实。iOS 的 Prairie_Tutorial 对象表损坏，仍无法打开。
- 传送门面板按关卡目录保存每个入口的目的地。Chrome 实测从 iOS 晨岛按 W 穿过 BstNode_161 进入同资源库的 DawnEnd，再将目的地改为 Rain，刷新后确认设置仍在，点传送进入旧版 Rain。Windows Release、WASM、5 项编辑器测试、10 项渲染测试、2 项桌面测试、2 项导入测试和 5 项转换测试通过。

## 2026-11-19 旧版安装包回归

- Android 0.8.3 样本是嵌套分包，地图在 `split_initial.apk` 中。3 张地图的 TGCL 和转换后的烘焙网格均通过原生解析。源烘焙容器分别为 LVL0 0x36 和 0x33。
- iOS 0.1.7 样本有 24 张地图，源烘焙容器为 LVL0 0x34 和 0x33。`Prairie_Tutorial` 的主 BIN 有两处损坏，导入时使用包内经 SHA-256 核对的备份。`WorldEmpty` 的主 BIN 和备份相同，导入器识别其固定 SHA-256 并恢复 `previewGridResolution` 的字符串偏移。修复后 24 张地图的 TGCL 与烘焙网格全部通过原生解析。两种恢复在导入报告中单独列出。

## 2026-11-19 火试炼动态烛光

- 官方 MeshSh、SandSh 等材质通过 `u_lightPRTex`（相机坐标中的位置与衰减项）与 `u_lightCSTex`（颜色与衰减项）读取 32×16 屏幕分区的点光源。此前这两个采样器绑定黑色回退纹理。`light_tiles.rs` 从点亮预览的烛芯生成分区数据，地形和网格使用原有官方材质着色器照亮附近表面。每区最多 16 盏灯，无投影阴影。原版火焰卡片参数、点光源强度、半径与启用规则仍待核对。
- Chrome 通过打包后的 EXE 服务在 Dawn_TrialsFire 机位 `(-0.73,65.20,-86.89,-0.050,-0.455)` 固定相机和场景时间，仅清空点光源纹理并保留 Candle 与 Flame 绘制。开启点光源时有 66,133 个像素的至少一个 RGB 通道提升超过 16，恢复绘制后与首次开启相比无像素差超过 16。Windows Release、WASM 构建和 13 项 Rust 测试通过。
- 云野村庄机位 `(67.30,191.16,383.60,-0.105,-0.547)` 的旧光晕通过透明合成压暗背景。改为雾合成后的加法绘制。同机位固定帧对照消除了遮罩造成的压暗，但切换光晕时未测到可见像素差，柔光在该机位的可见性仍待核对。

## 2026-11-19 烛芯和光之翼预览调整

- 遇境给定机位前有四组纵向叠放的 CandleObject。中央三条 #14 / #5694 / #2361 属于类型 1 / 5 / 6，Y 分别为 1.4016 / 1.6160 / 1.8270，分别归在不同蜡烛组，启动时均为禁用。编辑器全点亮预览会同时显示各组。烛身变换固定，原版何时切换组仍待核对。
- 云野村庄给定机位前有 20 支烛身，类型 1 / 8 / 9 分别为 12 / 7 / 1，Y 均为 253.5478，缩放因物件而异，原始 lit=false。两个机位的取样视锥内没有独立 Flame 记录。
- 官方 Flame 顶点阶段以 v=0.09 为局部原点，片元阶段使用 phase × 100 + time × 3，颜色对由顶点颜色的字节通道选择。编辑器据此把火焰固定在烛顶附近，缩小火焰输入卡片，补上使用第二组颜色和固定噪声相位的红点。尺寸、颜色和偏移为预览值。独立 Flame 保留原卡片输入。
- Chrome 在两个机位均捕获到官方 Candle 和 Flame 绘制。关闭 Flame 绘制时，遇境和云野村庄的整帧分别有 817 和 2,538 个像素的最大 RGB 通道变化超过 24，恢复后两处均无像素超过该阈值。

- 无网格链接的光之翼使用本地 White 贴图和官方 UnlitAlphaColor 的自发光参数呈现金色，并用本地 UnitPlane 与 UIStarGlow 绘制始终朝向相机的独立光晕。光晕参与深度测试，且不参与拾取。原版动态光晕参数仍待核对。
- Windows Release 和 WASM 重建成功。Chrome 通过 EXE 的本地服务复测两个机位，分别观察到 56 和 114 张红色烛芯卡片。云野村庄相同机位比接入光晕前多 5 次 UnlitAlphaColor 绘制。

## 2026-11-19 蜡烛、火焰与光之翼

- 安装资源中的 BIN 共发现 5,693 条 `CandleObject` 和 2,552 条独立 `Flame`。蜡烛类型计数为 0=441、1=3,104、2=2、3=424、4=185、5=311、6=304、8=789、9=115、10=18。类型 6 原始记录均为禁用。BIN 提供变换与玩法状态，未找到运行时模型绑定、烛身颜色、火焰顶点流或调色板。
- 编辑器按 BIN 的位置和缩放显示并点亮已识别类型的蜡烛，保留原始检查器记录。烛身读取安装包的模型并走官方 Candle SPIR-V，火焰走官方 Flame SPIR-V。预览采用推定的类型映射、烛身颜色与火焰卡片输入。独立 Flame 记录尊重显式 shouldRender=false。火焰颜色与雾距离分别混合，沿用不透明物件深度遮挡。
- 光之翼使用雨林剧场中可追溯的组合。WingBuff #1402 经 Clump #2120 指向 LevelMesh #1991，使用 WingBuffChild_05、UnlitAlphaColor 与 BasicGeoAtlas1。编辑器将这组官方资源与材质参数用于缺少网格链接的放置项，尊重 enabled，不重复生成有链接的项。普通光之翼在游戏中的动态发光与收集状态尚未核对。
- Windows Release、WASM 和 12 项 Rust 测试通过。Chrome 经 EXE 本地服务捕获到 Dawn 的 152 次 Candle draw，遇境和 Dawn 的 Flame 均分颜色、雾距离两次绘制。遇境固定相机 (-0.35,2.45,10.25,3.142,-0.09) 屏蔽 Flame 后有 36 像素的最大 RGB 通道差超过 32，恢复绘制后只余 1 像素差超过 8。Dawn 测试机位在该对照中无可见火焰像素差。

## 遇境空中传送门

- 在用户的高空机位 `(313.48,704.44,742.25,-0.578,-0.754)` 逐个隔离 Portal 绘制，确认空中门来自 CandleSpace BIN 中默认禁用的 #6049 `BstNode_2753888305`。它使用 `PortalAP` 区域，`portalType = 9`。编辑器的「进度物件」开关此前也显示了它。
- 预览按场景名和对象名排除该记录。Chrome 固定机位在开启进度物件时，全部门面绘制开关的截图差异从 242,714 个像素降为 5 个（最大 RGB 通道差 >32）。地面云巢入口在进度物件关闭时仍有 27,874 个像素通过相同阈值。WASM 与 Windows Release 重建成功，更新后的 EXE 已在 8137 监听。

## 遇境传送门与真实模式镜头

- 遇境 Cloud Nest 门采用关卡中 PortalAP #972，排除隐藏重复项 #5108。预览打开 DawnIntroGate_01 #1346 与 SpStoneLantern #242、#2935 的场景节点，依据 SetRender #2377、#3987 和 Clump #2518 的关联。独立火焰 #5086、#545 尚未接入。
- 官方 Portal 着色器走透明混合，常规场景深度没有它的记录，真实模式把无不透明深度的像素作为天空处理时会抹掉传送门。真实模式现在用单独的 RGBA16F 目标绘制官方 Portal，复用场景反向深度进行不透明遮挡，再按 alpha 合成到镜头输出。云层目前没有对传送门做独立距离排序。
- 移除了手电的碰撞网格阴影图、遮挡采样和体积光步进。手电保留柔边圆斑，标准和幽闭镜头用平滑距离衰减与弱光晕。场景曝光设置沿用原值。
- 顶栏「镜头」下拉提供标准、损坏磁带、幽闭视野、夜视。损坏磁带做慢速横向漂移、扫描线和色彩拖影，幽闭视野收窄视窗和光斑，夜视用单色绿并提升暗部。预设保存到 `sky.bodycamPreset`，与真实模式导出共用画布。系统减少动态效果开启时停用横向漂移并固定颗粒。
- Windows Release 和 WASM 构建完成，GLSL 检查与 11 项 Rust 测试通过。Chrome 从 EXE 的 localhost 服务加载 CandleSpace、MainStreet，验证了四种预设的 VideoFrame 像素、预设保存和减少动态效果设置。遇境固定机位禁用官方 Portal 绘制后，导出帧亮像素通道数从 1,620,768 降至 1,460,825，确认传送门进入真实模式输出。

> 按时间倒序（最新在最上面）。**当前状态请先看 [STATUS.md](STATUS.md)**；这里是每一步的过程、逆向地址和验证方法，供追溯。
> 新的一节加在本说明下面，标题格式 `# 日期 时间 主题`。

## 目录（最近）

- 2026-11-19 遇境云巢门框、门面与灯笼
- 2026-11-19 真实模式体积手电、录像标记和变焦
- 2026-11-19 遇境传送门缩略图修复
- 2026-11-19 遇境传送门渲染排查
- 2026-11-19 真实模式恢复烘焙光照并压暗
- 2026-11-19 真实模式手电光斑、亮度与烘焙光照
- 2026-11-18 水试炼天空回归恢复与完整排查
- 2026-11-18 23:26 水试炼 FogCylinder 遮罩修复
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

# 2026-11-19 遇境云巢门框、门面与灯笼

- 遇境（CandleSpace）的云巢门框 `DawnIntroGate_01`（BIN #1346）和两盏 `SpStoneLantern`（#242、#2935）在地图数据里默认同时禁用 `render` 和 `enabled`，由任务图的 `SetRender` 和 `Enable` 节点启用。
- 编辑器按这三个物件的名称启用原始模型。门面启用 `name_mainstreet`（#972），继续排除重叠的隐藏版本。沿用现有官方着色器路径。[worker.rs](../crates/sky-editor/src/worker.rs)
- 灯笼火焰是单独的 BIN 对象（#5086、#545），本次恢复灯笼模型。
- Web/WASM 与 Windows Release 构建通过。Chrome 在 `CandleSpace` 的 `-0.46,2.15,29.98,0,-0.05` 机位完成渲染并记录 9 次官方 `Portal` 绘制，同时保存关闭「进度物件」后的截图。

# 2026-11-19 真实模式体积手电、录像标记和变焦

- 真实模式沿视线做 12 步体积散射采样，反向 Z 深度限制可见光束长度。灯到表面的射线再用 8 个深度样本近似遮挡。视口外和深度缓冲未记录的表面不参与遮挡。[bodycam.frag](../crates/sky-render/src/bodycam.frag)
- 画面左上角加入红点和 REC，左下角加入固定日期 1986/3/19。点阵字体使用柔边和轻微横向重影，直接写入录制使用的 WebGL 画布。
- 全速跑步摇晃频率约提高 14%，步频和幅度轻微变化。C 平滑切换变焦，首次 1.5×，滚轮在变焦时微调到 1.15×–2.5×。固定时钟导出保留开始录制时实际显示的倍率，和轨道 FOV 叠加。系统减少动态效果时停用摇晃并立即应用变焦。[camera.rs](../crates/sky-render/src/camera.rs) · [viewport.rs](../crates/sky-editor/src/viewport.rs)
- GLSL 校验、9 项渲染测试、Web/WASM 和 Windows Release 构建通过。Chrome 在 MainStreet 校验了 C 放大、滚轮微调、恢复及录制时锁定倍率，并读取了真实模式画布的 VideoFrame。

# 2026-11-19 遇境传送门缩略图修复

- 遇境 BIN 的七扇标准门只有 portalType 1–7，贴图为空，UV 为全零。Nintendo_CandleSpace 的 BIN 对相同类型显式列出 PortalDawn / Day / Rain / Sunset / Dusk / Night / Storm。此前编辑器将空贴图回退到整个 Portal 图集，因此各门重复显示所有地图缩略图。
- 本机安装的 `initial/Data/Resources/Persistent.lua` 第 568–591 行定义 Portal、StorySpacePortals 的 ImageRegion。Portal 的七个地图区域依次占据 3×3 图集中前七格，PortalAP 位于第八格。PortalAP、PortalWhite 等是区域名，资源索引中没有同名 KTX 是正常的。现在提前转为实际图集名称及 UV 偏移和缩放，再绑定给原有官方 Portal Shader。
- 主街三条 type 10 记录与 PortalWhite 区域的四角坐标一致，支持将 BIN 的 uvBounds 读成四角，再转换成着色器的偏移和缩放。遇境 #5108 的 U 宽度为零，并与云巢 #972 重叠。遇境预览只显示正常云巢门面，原始对象和链接保留。伊甸入口仍受场景实体门的遮挡。
- 用户给出的三个固定镜头均通过 Chrome 验证。每帧捕获 9 次官方 Portal 绘制，逐次核对了 1024 像素图集绑定和上传的 UV 区域。修复前后 Portal 片元程序文本一致。三个镜头的前后截图分别有 122,669、165,429、29,542 个像素的最大 RGB 通道差超过 32。格式库 3 项测试、Web/WASM 和桌面 Release 构建均通过。

# 2026-11-19 遇境全景门框和门面

- 用户全景镜头 (0.62, 9.19, -20.58, 3.070, -0.240)。关卡的 19 个常驻 LevelGates 实例均没有活动标签，其中 5 个初始禁用的门框预览此前跟随「进度物件 / 光效」。现在这些门框在遇境预览中走各自模型图层，不随活动或进度开关隐藏。原始 BIN 不变。链接加 `activities=0` 可默认隐藏活动物件。
- Chrome 在该镜头、活动关闭时捕获到 10 次官方 Portal 绘制。单独停掉再恢复 Portal 绘制，最大 RGB 通道差超过 32 的像素数为 12,580。停掉绘制与关闭进度组的截图对比，超过同一阈值的差异从修复前 39,860 降到修复后 437。
- 伊甸入口 Portal #5089 位于关闭的实体门后方，单独绘制时在该镜头没有超过阈值的像素差异。远处大型 #6049 同样没有明显像素差异，去向未确认。保留原场景深度遮挡。Web/WASM 和桌面 Release 构建通过。

# 2026-11-19 官方 Portal 门面预览

- 从本机关卡 BIN 读取 Portal 的变换、UV 裁切和翻转、贴图名称、初始启用状态及亮度参数。编辑器用完整变换定位预览平面，经现有 SPIR-V 转译管线运行本机官方 Portal 程序，并在透明合成阶段使用已复制的不透明深度。
- 在「半透明模型」下显示门面，初始禁用的门面计入「进度物件 / 光效」，只有此类门面的关卡也提供开关。门框和可点击的关卡跳转标记沿用各自的现有路径。
- 遇境 #972 由云巢链接 #5034 引用，位置为 (-0.457, 1.905, 20.977)。#5108 距离约 0.062，预览时可能叠加。PortalAP 和 PortalWhite 尚未找到同名贴图，缺失时优先用本机 Portal 贴图。原版运行时门面形状、启用条件与 PortalGeo 参数仍待核实。

- Chrome 帧追踪中，遇境有 10 次官方 Portal 绘制，云巢有 13 次。遇境使用固定镜头 (-0.46, 1.91, 26.98, 0, 0) 做像素对照。仅跳过这些绘制时，截图中央 600×600 区域约 11.4 万像素的最大 RGB 通道差超过 16。恢复绘制后，两张启用截图在该区域没有超过阈值的差异。Web/WASM Release 和 Windows Release 构建成功。

# 2026-11-19 遇境传送门渲染排查

- 编辑器已有可点击的传送标记，点击会打开目标关卡。初次排查时门面尚未接入 3D 绘制。跳转标记入口是 [app.rs](../crates/sky-editor/src/app.rs#L1744)。
- 根据此前关卡排查记录，遇境云巢入口是 Portal #972，引用 PortalAP，portalType 为 12，关卡默认禁用。记录将门面归为原版引擎运行时生成的网格，关联官方 Portal / PortalGeo 着色器。本次仅核对仓库源码与既有记录，未重新验证该生成过程。

- 本机 BIN 验证：遇境 10 个 Portal 均为关卡初始禁用，云巢 13 个中 #10115 初始开启。门框是独立的 LevelGates 网格，部分随进度开启。四个抽查关卡均没有引用 Portal 或 PortalGeo 的 LevelMesh。
- 官方 13f 反射表：Portal 读取世界位置、UV 和作为贴图 UV 偏移与缩放的顶点颜色。片元输出颜色与距离两路 MRT，可接现有透明层。已找到 Portal、StorySpacePortals 和噪声 KTX，本地资产索引中尚未找到 PortalAP 或 PortalWhite 同名文件。

# 2026-11-19 真实模式恢复烘焙光照并压暗

- 恢复正式着色器和备用地形路径对「烘焙光照」开关的读取，默认开启。两条路径分别通过 `set_render_options` 和 `u_noBaked` 应用设置。
- 在真实模式的最终合成压暗画面。表面输出系数从 0.84 降到 0.66，体积云色阶从 `0.020 + 0.075 × 云亮度项` 降到 `0.017 + 0.065 × 云亮度项`。
- GLSL 校验、6 项渲染单测和网页版、Windows Release 构建通过。Chrome 在 MainStreet 完成真实模式截图和 VideoFrame 采样。

# 2026-11-19 真实模式手电光斑、亮度与烘焙光照

- 真实模式的 WebGL2 最终合成读取反向 Z 深度，对表面计算第一人称手电照明，再叠加鱼眼、暗角、颗粒和镜头运动模糊。体积云用独立覆盖和深度保留深灰轮廓，天空保持黑色。视口和录像读取同一个画布。上一轮把取景框加宽到 1.45:1，鱼眼径向系数从 0.58 提到 0.68。
- 排查确认手电光斑由光锥余弦阈值控制，照射长度由距离衰减控制。光锥阈值从 0.70 / 0.960 提到 0.75 / 0.968，外侧半角约从 46° 收到 41°。距离衰减恢复到 32–95 个世界单位。表面最终输出乘 0.84，云层也稍微压暗。[bodycam.frag](../crates/sky-render/src/bodycam.frag)
- 真实模式在每帧关闭官方着色器已接入的烘焙光照通道，也关闭备用地形路径的烘焙顶点光照。退出后按原编辑器设置渲染。已经混入材质底色的光影没有独立通道可供切换。[viewport.rs](../crates/sky-editor/src/viewport.rs) · [preview.rs](../crates/sky-render/src/preview.rs)

- 验证通过 GLSL 校验、6 项渲染单测和 Web/WASM、Windows Release 构建。首次浏览器验证因本地开发服务器未启动而失败。用只读游戏资产启动服务器后，Chrome 在 MainStreet 完成真实模式截图和 VideoFrame 采样。

# 2026-11-18 水试炼天空回归恢复与完整排查

撤回局部水体雾合成中覆盖天空颜色的分支，保留潮汐、垂直水深混合及 FogVolume 代理过滤。复现机位、地表材质与雾参数检查、失败实验及发布前后的像素对照见[水试炼渲染排查](WATER_TRIAL_RENDERING.md)。

# 2026-11-18 23:26 水试炼 FogCylinder 遮罩修复

- **复现**。在水试炼切到「烘焙光」，可以看到圆柱形遮罩。[复现机位](http://localhost:8137/?dev=1&level=Dawn_TrialsWater&cam=155.64%2C86.56%2C-71.71%2C-0.788%2C-0.175) · [回归机位](http://localhost:8137/?dev=1&level=Dawn_TrialsWater&cam=16.57%2C64.91%2C-61.69%2C-0.014%2C0.036)
- **定位**。`LevelMesh #548 / BstNode_1926758587` 使用 `FogCylinder` 网格和 `FogVolume` 着色器。单独关闭「雾体积」材质分类后，普通着色和烘焙光模式中的遮罩均消失。
- **修复**。收集半透明批次时跳过 `FogVolume`，避免其代理网格直接写入场景颜色。此前试验性的自动曝光上限已撤回。局部体积雾渲染仍待接入。[preview.rs](../crates/sky-render/src/preview.rs#L938)
- **验证**。固定机位与潮位，将修复版和旧版关闭「雾体积」的截图对比。RGB 任一通道差值超过 5 的像素在普通着色、烘焙光和回归机位中分别占 0.25%、0.23%、0.23%。渲染器单测 3 项通过，网页版和桌面包均已更新。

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

## 2026-12-14 · 官方花草（FlowerBarn）移植

- 移植县小威 Sky_Map_Editor_0318 的 FlowerBarn 还原代码（署名与许可见 `docs/THIRD_PARTY.md`）→ `sky-render/src/flowers.rs`。
- FlowerPatch 不再在 worker 里自己撒点，改为在 payload 中传递原始字段（`VegetationData.patches`），主线程按官方算法生长：
  按三角形面积和噪声确定种子，每个种子最多 4 个 patch，初始预留点数；每帧根据距离计算目标数量，
  每帧最多新长 300 个点，使用 32768 个槽位的点池，淡入淡出步长 ±15。
- 使用官方 32 字节点格式和 PC 版 Flower-13f 着色器（点精灵）；`type=1` 的 patch 画成草叶。
- 编辑地形后花草会跟着新地形重新生长（构建时传入编辑后的地形）。
- 实测：黎明（Dawn）98 个 patch、47075 个初始点；云野蝴蝶平原 163 个 patch、22227 个初始点；构建约 0.3 秒，每帧更新约 1.5 毫秒（原生）。

## 草与花对照朋友项目修复（2026-12-14）

参考 县小威 Sky_Map_Editor_0318（refs/，只读参考；FlowerBarn 核心早已移植到 sky-render/src/flowers.rs 并保留署名）。

- `u_unitHeightFrac` 原来写死为 1.0，现改为投影矩阵的 |proj[1][1]|。Flower 的点大小公式为 0.5 × frac × 视口高 × w^-0.75 × size，之前草叶和花只画出原版的 58%。所有点精灵着色器（粒子、拖尾、云点）都受影响。
- 全局 `u_windPattern` 绑定 GrassNorTex1（IDA：Sky.exe sub_14148DF80），models.rs 中植被、帆、斗篷改用同一张纹理。
- 删除自造的 GrassBlade 铺草：Sky.exe 中没有 "GrassBlade" 字符串，PC 版所有草叶和花都由 FlowerBarn 根据 FlowerPatch 生成。
- 笔刷种草/种花改为每笔一个覆盖笔刷圆的 FlowerPatch，预览与导出共用同一 donor 规则（`vegetation::placed_patches`），提交后由 `vegetation::sync` 重建 FlowerBarn，编辑器所见即游戏所得。
- sky-tools 新增 `patches <assets> <level>` 命令：列出 FlowerPatch 的参数。

待做：FlowerShadow（草花阴影 pass）、水模拟对草的推开效果（u_waterSimNorm）、草花颜色与原版截图对照。

## 草花改为 PC 版 FlowerBarn + 蝴蝶（2026-12-14 第二轮）

朋友项目逆向的是 macOS 版。用 IDA 对照 PC 版 Sky.exe 后，整体改写为 PC 逻辑（sky-render/src/flowers.rs）：
- u_unitHeightFrac = 0.5 × proj[1][1]（sub_14154FA20，u_proj 位于相机 +496，取 +516）。上一版少乘了 0.5，所有点精灵都大了一倍。
- 种子（sub_141220F30）：三顶点中任一材质匹配即为候选；按「面积/ds > 1.0015 − h(k)·2⁻³¹」抽样，掩码 0x1FFFE000，最多 4096 个；每个种子拆成花簇和草簇（sub_141220C40）。
- 只有花有初始点，总预算 32768；草全部按帧生长。
- 每帧（sub_1412238C0 / sub_1412255B0）：视深门槛花 500 m、草 60 m；目标数 = 0.5 + 总数/√max(1, 视深 − max(10, 2r))；先缩减，再按距离由近到远生长；每帧预算 300（首帧 1500），每簇每次最多 256 个；失败位图不再重试；无透明度淡入淡出；高度/大小乘 growPercentage，0 不画。
- 生成（sub_141222870）：噪声 x^((x<<13)&0x1FFFC000)，多项式 n(15731n+789221)，无 n² 项；草系材质 0x30–0x33 要求三个顶点全是草系；材质交界噪声过渡；三顶点重心插值光照；PC 顶点布局为 pos / userData0 / color / normal / light0 / light1。
- 编辑器近似：射线长 4 m 沿用 macOS 版；点池不足时从远处回收；未接角色推开与 35 号材质混色。

蝴蝶（sky-render/src/motes.rs，移植自朋友 mote-stream / spawn-motes / steering）：
- SpawnMotes 定时发射；MoteParams 游走区域（Marker OBB）内做 Wander + Seek，区域外 Seek；速度 2/8、转向限制 25°–165°、碰撞滑动、扑翼相位；远近尺寸 0.08–0.32，编辑器里用相机代替光崽。
- 使用官方 MoteAnim 着色器加 CharFlyBeingMiniAAnim 模型，实例化绘制。
- 颜色按 PC 实例流取白色（sub_140F2CC40 / sub_140F321E0）。模型位置数据的第 12–15 字节不是颜色，朋友版读成了紫红色。

下一步：冥龙完整行为（状态、探照灯、检测、追击，见朋友 dark-creature-*.ts），鸟群、螃蟹、鱼。

## 冥龙（DarkCreature）完整行为（2026-12-14 第三轮）

sky-render/src/dark_creature.rs，移植自朋友的 dark-creature-*.ts、Motion.Seek / FollowRail、rail.ts（Catmull-Rom、最近点、弧长表）；常量取自其 *-native.json。
- 材质按 PC 版 Sky.exe（sub_1413ECA00）核对后改为官方写法：本体用 Mesh 着色器，贴图为 AvatarMaskBasicTex、AttribSimpleGlow、UpNormal；眼睛是 SpUnitBall + UnlitColor。原来自己编的 Creature 着色器、CreatureRamp、0.30 缩放、速度 14 全部去掉。
- 缩放 = 轴长 × 1.5 × 0.125（眼睛 × 0.4）；速度 4 并平滑；朝向跟随速度方向。
- 状态机：巡逻（沿 patrolRail，waitBeforeEyeOpenTime 到点后闪烁睁眼并开启侦测）→ 警觉 10 秒 → 追击 5 秒（探照光圈半径 10 → 2.5）→ 俯冲攻击 2.5 秒 → 返回 → 沿 cooldownRail 冷却（cooldownTime）→ 回到巡逻；startInRest 的冥龙先上浮 7.5 米再入轨。
- 侦测：眼睛、腹部、两节尾巴、抬高 15 米的近身锚点，加上探照锥；被地形挡住时进入警觉。
- 眼睛配色为巡逻青白、攻击红、休眠黑（pow 2.2）；眼球朝向做四元数平滑；探照点沿视线下偏 10° 打到地面，加正弦摆动。
- 编辑器适配：骨骼用模型静止姿态；载入即唤醒；光崽用真实模式的脚下位置代替；地面光圈用一盏点光代替（颜色取眼睛色，半径取光圈半径）；音效、粒子、命中特效、CloudDrop 环境色未接入；警觉时的转头用正弦摆动近似。
- 渲染器新增 LevelGpu::drive / set_instance_vec4，供外部模拟每帧驱动实例变换和材质参数。
