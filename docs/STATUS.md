# 当前状态（2026-11-19）

> 这一页是"现在做到哪了"的唯一入口。每完成一项就改这里；详细过程写进 [PROGRESS.md](PROGRESS.md)（开发日志，最新在上）。
> 标记：✅ 完成并验证 · 🟡 能用但有已知问题 · ❌ 未做

## 官方着色（全部由 `.spv` 机器翻译，见 `crates/sky-spirv`）

| 项目 | 状态 | 说明 / 位置 |
|---|---|---|
| 地形 SandSh / GrassSh / RockFaceSh / SnowSh … | ✅ | `official.rs`，GEO0 逐顶点烘焙光；材质表 `data/semantics.json` |
| 天空盒、大气散射、平均天空色 | ✅ | `atmosphere.rs`（逆向 sub_14193F9C0 / sub_141937560） |
| 体积云 + 雾合成（CloudDepth → CloudFluffy → FogUpsampleHalf → CloudBlur → FogUpsample） | ✅ | `clouds.rs` |
| 局部体积雾 FogVolume | ❌ | 水试炼的雾圆柱遮罩已修复。代理网格不再参与普通及烘焙光视图的场景绘制，局部体积雾渲染待接入。见 [水试炼渲染排查](WATER_TRIAL_RENDERING.md) |
| Fxaa → CompositeHDR → Tonemap | ✅ | `clouds.rs` / `tonemap.rs` |
| 自动曝光（官方 LumFeedback 算法） | 🟡 | 每帧同步 readPixels，拖慢帧率（见"性能"） |
| 海面 Ocean | ✅ | `clouds.rs` draw_ocean |
| 蜡烛、火焰与光之翼 | 🟡 | 使用安装资源的网格和官方着色器。蜡烛类型、火焰输入和无网格链接的光之翼使用预览映射，详见 [开发日志](PROGRESS.md) |
| 模型官方材质（不透明 / 贴花 / 半透明层 rtAlpha → FogUpsample） | ✅ | `models.rs`；半透明逐实例排序 |
| LOD0 逐顶点烘焙光 | ✅ | 发白的根因是 u_pointLight 少除 1000，已修（小农舍、珍珠岛恢复正常） |
| 地形材质模型（非自定义 LevelMaterial / *ShMesh：RockFaceShMesh 等） | ✅ | 按材质编号取地形着色器 Mesh 变体、贴图与颜色（暴风眼岩石） |
| 冰 MeshIceRefraction（BlendedDepth：直接画进主画面） | ✅ | `viewport.rs`；冰面还不够蓝（缺天空探针） |
| 雪模型 SnowMesh* | 🟡 | 贴图/参数已接，测试地图里没出现，未实测 |
| 冰川地形（材质 22） | ✅ | 颜色改白（关卡 baseColor），不再发黄 |
| 泛光 BloomDownOld / BloomUpOld | ✅ | 按游戏渲染图重写：8 级缩放链、u_mix 几何级数、b = bloomIntensity×0.5、色调 (2.2,2.0,1.8) |
| 草与花 GrassBlade / Flower | ✅ | `vegetation.rs` ×2（来自朋友版），图层面板「草花」开关 |
| 岸边发光泡沫 OceanFoamLine | ✅ | `foam.rs`（逆向 sub_140DE0970 / sub_140DE12B0） |
| 骨骼动画（CPU 蒙皮）、BIN 动态 | ✅ | `mesh.rs` / `motion.rs`；321/321 段动画字节对齐 |
| 环境随位置变化（EnvNode 体积混合） | ✅ | `official.rs` Environment::set_camera |
| 树叶 MeshFoliage* 官方路径 | ❌ | 输出黑色，暂用预览着色 |
| 时间抗锯齿 TemporalAa | ❌ | u_pointLight 修正后，用户反馈云/物体交界的锯齿已基本看不出；TemporalAa 仍未接（低优先级） |
| 简易雾 cheapFog（FogUpsampleCheap*） | 🟡 | 已接；颜色带用 cheapFogTint 为推断，墓土近处沙子仍偏亮 |
| 月亮、灯塔信标、焦散 | ❌ | |
| 传送门 Portal（遇境云巢入口等） | ❌ | 官方 Portal 着色器 + 引擎生成门面网格，待逆向 |
| 局部水体 / 水下 | ❌ | 朋友版有（water.rs / underwater.rs），未合入 |
| 阴影、额外 AO | ❌ | 见下"AO 调查" |

## 编辑器界面

> 2026-11-20：标题页和开始到选图已通过浏览器与 WebView2 实测。iOS LA 0.1.7 已导入资源库提供实时 TitleWater，Steam 资源缺少该关卡时使用静态背景。见 [标题预览 EXE](../dist/SkyEditor-TitlePreview.exe) 和 [开发日志](PROGRESS.md)。

| 项目 | 状态 |
|---|---|
| 磨砂悬浮面板、图层 / 地图分开、F1 隐藏界面 | ✅ |
| 地图中文名 116/116（游戏字符串表运行时只读读取 + 别名表 + 自拟名），「中文」开关 | ✅ |
| 地图分区折叠、搜索（中英文） | ✅ |
| 地图标签（存档点/传送/神龛/先祖/NPC/互动），分类开关，悬停显示 XYZ，左键传送 | ✅ |
| 遇境时间变化（滑块 + 本地时间）、渲染倍率 50–200% | ✅ |
| 状态栏摄像机 XYZ / 朝向，地址栏 ?level=&cam= 同步（复制链接回到同一视角） | ✅ |
| 中英切换 | 🟡 只覆盖静态文字 |
| 运镜：关键帧时间轴、平滑插值（含倾斜）、逐帧导出 MP4（WebCodecs，不掉帧） | ✅ |
| Q/E 倾斜镜头、R 回正、T 切换升降 | ✅ |
| 真实模式（G，碰撞行走、体积手电、录像标记，C / 滚轮变焦） | ✅ |
| 选择 / 移动 / 雕刻 | ❌ |

## 已知问题与调查结论

### 1. 云和物体交界的细小锯齿（u_pointLight 修正后基本消失）
- 体积云在半分辨率计算，FogUpsample 逐像素比较"全分辨率物体深度 vs 半分辨率云深度"选择显示谁 → 交界两像素一跳。我们的实现与官方一致。
- 游戏里靠 **Fxaa + TemporalAa**（渲染图 sub_141433AE0 的 "Antialias" 阶段，两步各有开关 `v190+85` / `v190+84`）。游戏 Pass 不支持 MSAA（字符串 "MSAA is not currently supported for pass %s"）。
- TemporalAa：本帧颜色 + 4 个邻点（`u_aaCornerUvs0/1`，渲染对象 +250h/+260h）夹住按运动向量回找的历史，按 0.9 混合；`u_cameraCut` 时不混合。
- 每帧抖动 `u_jitterFullHalf` 在帧数据结构 +60h（上一帧 +70h），**抖动序列和开关默认值尚未逆出**。还需要 MotionGen / MotionDilate 运动向量 Pass。

### 2. AO 调查
- 游戏的遮蔽来源：LOD0 逐顶点烘焙光、GEO0 地形烘焙光、`u_averageSkyOcclusion`。三者都已接入。
- 球谐探针 `u_probeSh*` / `u_probeCenter`：登记在 sub_141935860（环境对象 +0x699AC 起），全代码段找不到写入 → 游戏里大概率恒为 0，与我们一致。
- 烘焙文件只有 GEO0 / LOD0 / METR 三块，没有探针数据。LOD0 每三角形 1 字节（faceBytes）含义未知。
- 实际看到"缺阴影"的例子（星空画廊·城市小农舍）是**官方路径下烘焙光没生效/过亮**的问题，不是缺 AO：同一模型在预览路径（烘焙光视图）颜色和屋檐阴影都正确。已排除：贴图、UV、烘焙光数据（a=255）、焊接顶点数。下一步：点选该实例读出实际绑定的烘焙光与着色器变体，或用着色器探针输出中间量。

### 3. 夜景亮度（珍珠岛）
- 被月光照亮的岛比雾亮约 10 倍。嫌疑：SandSh 环境项 `(_1726+_1555)/(0.2·_1746+0.06)` 的放大。工具：`?fogdbg=20..23`。

### 4. 性能
- 有 GPU 加速（RTX 5070 / ANGLE D3D11），瓶颈在 CPU。云巢（MainStreet）1300 次绘制、CPU 约 19 ms。
- 改进顺序：自动曝光改 PBO + fence 异步读回并隔帧测 → 绘制排序 / 合并 UBO / 缓存状态 → GPU 蒙皮 → 标签只在相机变化时更新 → 渲染缩放。

### 5. 部分物件倒着移动（已修：轨道朝向改为 −Z 朝前，见 PROGRESS 16:00）
- 用户反馈：鸟等物件「往后飞」。例：蓝鸟戏院 `?level=Rain_BlueBirdTheater&cam=-3224.51,6.90,12.94,5.203,-0.292`，物件 **CharBirdDawnAnim**（LevelMesh，SpiritMemoryMesh，原始 enabled = 关，骨骼动画）。
- 已排除：贴图上传与模型 UV 都没有翻转，UV 滚动类（如 BirdStripCurve，u_uvScroll = (0, 0.1)）方向应与游戏一致。
- 嫌疑：①`sky-render/src/motion.rs` 的轨道朝向把切线对到模型 +Z（`Mat3::from_cols(right, up, forward)`），若引擎模型以 −Z 或别的轴朝前，沿轨道且 orientationUpdate 开启的物件会倒着走；②骨骼动画时间方向 / 根节点位移方向。
- 逆向线索：BIN 字段 `orientationUpdate` 在 Sky.exe 字段登记表 sub_140ED5200 / sub_141122BB0 / sub_1416D2110 中出现，需确认哪个属于 MoveObjectAlongRail，再追每帧更新函数里的朝向计算。

## 下一步（按优先级）

1. 复查各地图亮度（u_pointLight 修正后）；墓土近处沙子是否仍偏亮；移植 u_sunAccess / u_lightShadowConsts。
2. 性能：自动曝光异步读回。
3. TemporalAa：逆出抖动序列，接 MotionGen / MotionDilate / TemporalAa。
4. 夜景亮度、月亮、灯塔信标。
5. 树叶官方路径发黑；冰面天空探针；局部水体（朋友版 water.rs）。
6. 动画：速度倍率 / 随机起始帧、群体、NPC 行为、角色 .animpack。
7. 编辑功能：选择、移动、关键帧。

## 逆向环境

- IDA：`D:/Apps/Python/Scripts/idalib-mcp.exe --port 8745 "C:/Users/guqig/.local/re/Sky.exe.i64"`（后台运行）。会话里的 MCP 客户端连不上时，可直接用 HTTP 调用：见 PROGRESS「2026-11-18 IDA 直连」。
- SPIR-V：`C:/VulkanSDK/1.4.357.0/Bin/spirv-cross <spv> --vulkan-semantics`；变量名在同名 `.ref` 里。
- `sky-tools`：`shaders` / `params <Level> <着色器名>` / `mats` / `uv <mesh>` / `meshlight`（`DUMP=<名字>` 打印烘焙光统计）/ `env` / `anim` 等。
