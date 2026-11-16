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
