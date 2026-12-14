# 项目、对象与关卡架构说明

本文根据当前仓库源码说明数据和运行结构。这里的“类”主要指 TGCL 文件中的类型名称和字段 schema；**不是从 C++/C# 基类派生的面向对象继承体系**。TGCL 类型、运行时渲染实例、编辑器新增节点，是三个不同层次，不能按名称相似就视为同一对象。

## 1. Rust crate 分工

Workspace 在 [Cargo.toml](../Cargo.toml#L1) 中用 `members = ["crates/*"]` 收集各 crate。主要依赖方向是基础数据/格式 → 索引与渲染 → Web 编辑器与桌面平台。

| crate | 实际职责与入口 |
|---|---|
| `sky-core` | 错误、字节 Reader、路径归一化、hash；可移植编辑存档 `SceneEdits`，以及导入模型的数据结构。见 [lib.rs](../crates/sky-core/src/lib.rs#L1)、[scene_edits.rs](../crates/sky-core/src/scene_edits.rs#L304)、[imported_model.rs](../crates/sky-core/src/imported_model.rs#L1)。 |
| `sky-formats` | 纯 Rust 文件格式解析：TGCL、mesh、BstBaked、KTX/PVR、Lua resources、shader reflection；`level` 从 TGCL 投影出可渲染内容，`motion` 解释已支持的运动控制器。见 [lib.rs](../crates/sky-formats/src/lib.rs#L1)。 |
| `sky-assets` | 不自行读磁盘；接收平台层提供的 `FileEntry` 清单，识别根目录、生成 `AssetIndex`、资源指纹和差异。见 [lib.rs](../crates/sky-assets/src/lib.rs#L1)。 |
| `sky-spirv` | `translate_program` 将官方 SPIR-V 顶点/片元程序转成 GLSL ES 3.00，并给出属性、uniform block、sampler 绑定。见 [lib.rs](../crates/sky-spirv/src/lib.rs#L24)。 |
| `sky-render` | WebGL2 渲染、相机、模型、地形、天空/云/后处理、纹理上传，以及编辑地形/摆件预览。worker 与主线程之间的渲染数据在 `payload`。见 [lib.rs](../crates/sky-render/src/lib.rs#L1)。 |
| `sky-editor` | WebAssembly 浏览器应用：DOM/App 状态、worker pool、只读 VFS、关卡加载、资产库、选取与变换、剪贴板、场景存档。见 [worker.rs](../crates/sky-editor/src/worker.rs#L35)、[vfs.rs](../crates/sky-editor/src/vfs.rs#L22)、[placement.rs](../crates/sky-editor/src/placement.rs#L133)。 |
| `sky-desktop` | Windows `tao/wry` 桌面壳、本地 HTTP 资产服务、原生文件选择、旧版包体导入、Steam 补丁生成/应用/还原。见 [main.rs](../crates/sky-desktop/src/main.rs#L428)。 |
| `sky-tools` | 原生 CLI 解析/回归与调查工具，如 `check`、`level`、`params`、`mats`；不是编辑器 UI。见 [main.rs](../crates/sky-tools/src/main.rs#L14)。 |
| `sky-scene` | 当前仅有 `in progress` 占位，不应误认为现有场景编辑的核心实现；实际存档在 `sky-core`、交互在 `sky-editor`。见 [lib.rs](../crates/sky-scene/src/lib.rs#L1)。 |
| `balance-float` | 同 workspace 内的独立余额浮窗程序，不是关卡/资产管线的一环。见 [main.rs](../crates/balance-float/src/main.rs#L11)。 |

`sky-formats/lib.rs` 顶部的历史状态注释不一定覆盖后来所有解析改进；判定一个具体格式能否读写，应以该模块实现与测试为准。

## 2. TGCL：类型表、对象表、值与引用

原生 `Objects.level.bin` 是反射式序列化容器。格式定义和结构体在 [tgcl.rs](../crates/sky-formats/src/tgcl.rs#L1)：

- `TypeDef { name, fields }` 是类型 schema；`FieldDef` 给出每个字段名与 `FieldKind`。
- `Object { ty, name, values }` 是一个序列化记录。`ty` 是 `Tgcl.types` 下标，`values` 与该类型的字段顺序一一对应。
- `Value` 可以是 POD 原始字节、字符串、单个对象引用、引用数组，或内联结构数组；POD 的 bool、float、矩阵等含义由字段语义解释。
- `Value::Ref(u32)` / `Refs(Vec<u32>)` 指向**同一 TGCL 的对象表下标**；`NULL_REF = u32::MAX` 表示空。`Object.name`、`bstGuid` 和对象表下标不能互换。
- `ObjView` / `Tgcl::view(index)` 是对某条记录的便利视图；`objects_of("LevelMesh")` 按类型名称筛选，并非调用某个虚方法。`Tgcl::parse_with_legacy_recovery` 按 schema 读取，并检查末尾没有未消费字节，见 [tgcl.rs](../crates/sky-formats/src/tgcl.rs#L64)。

因此 `LevelMesh`、`LevelMaterial`、`Marker`、`Rail`、`Parent`、`Clump` 是记录类型名称，不等于 Rust struct 之间的继承关系。`StructArray(type)` 是内联复合数据，也不是“子类实例”。

### Clump 与 Parent 的区别

`Clump` 是引用分组。`motion::targets` 在读取控制器的 `objects`、Rail 的 `dataPoints` 等字段时，会递归展开 `Clump.data`，并用 `seen` 防止引用环；见 [motion.rs](../crates/sky-formats/src/motion.rs#L16)。它本身不表示渲染网格，也不自动产生一个继承 transform 的场景树节点。

`Parent` 则是一个描述关系的独立 TGCL 对象。`motion::bind` 读取它的 `parent` / `children` 引用及 `enabled`、`relative`、`parentPos`、`parentRot` 等开关，为已支持的运动传播建立关系；当前排除 `useJoints` / `useAvatar`，见 [motion.rs](../crates/sky-formats/src/motion.rs#L57)。这是一组数据驱动的关联，不是语言层面的继承，也不能假设项目已经实现游戏所有 Parent 行为。

## 3. Level 是资源集合，不是单个 mesh

`AssetIndex` 的 `LevelEntry` 聚合关卡目录、Objects、Baked、Resources 等路径；见 [index.rs](../crates/sky-assets/src/index.rs#L31)。常见目录形态为 `<bundle>/Data/Levels/<level>`：

| 文件/资源 | 作用 |
|---|---|
| `Objects.level.bin` | TGCL 对象、材质参数、控制器和对象引用关系。 |
| `BstBaked.meshes` | 烘焙地形/分块、材质 draw 信息及可读取的光照等数据；不是所有场景物件的统一模型文件。 |
| `Resources.lua` 与全局 MeshDefs/ImageDefs 等 | 将逻辑资源名关联到源资源、处理选项和依赖；不是把所有材质都直接写在 mesh 内。 |
| `Data/Meshes/Bin/*.mesh` | 几何、法线、UV、蒙皮/LOD/辅助流。材质通常需要结合场景或定义记录。 |
| Images/Textures 中的 KTX/PVR，Shaders 中的程序与 reflection | 贴图字节和 shader 程序；资源解析与 GPU 上传是不同步骤。 |

`worker::load_level` 先经 VFS 读取 Objects，再使用 `Tgcl::parse_with_legacy_recovery`；按需解析 Baked，并生成对象列表、地形与后续渲染 payload，见 [worker.rs](../crates/sky-editor/src/worker.rs#L360)。`sky-formats::level::mesh_instances` / `materials` / `beamo_instances` 将反射记录转成编辑器理解的语义结构；它们不是重建完整游戏引擎。

同名资源不能只靠裸 stem 全局取最后一个。当前 `AssetIndex::mesh_path_in_context` / `texture_path_in_context` 引入来源 bundle 上下文，并结合资源 alias 与共享回退；见 [index.rs](../crates/sky-assets/src/index.rs#L165)。例如 Steam 的 `initial`、`dawn`、`meshes` 和导入库 `zlegacy` 不能被当作同一目录。相似 processing suffix 也不足以证明几何/UV/材质可互换。

## 4. VFS 与 worker：读源资产和编辑结果分开

`Vfs` 的三种源是目录 Handle、浏览器 File 集合和 HTTP，见 [vfs.rs](../crates/sky-editor/src/vfs.rs#L22)。`walk` 产生清单，`read` 返回相对 assets 根目录的字节；浏览器这一层没有写游戏目录接口，见 [vfs.rs](../crates/sky-editor/src/vfs.rs#L119)。桌面本地 HTTP 服务在 [main.rs](../crates/sky-desktop/src/main.rs#L271) 暴露资产与导入库。

Web 主线程负责 UI 与 WebGL；worker 负责读取/解析/转换较重的数据，使用 [protocol.rs](../crates/sky-editor/src/protocol.rs) 的请求/响应与 `postcard` 序列化传送。`LevelPayload` 是渲染器可消费的快照，TGCL 原始 object index 仍用于源对象定位。资产库 `AssetCatalog` 是全路径资产条目集合；“有资源”“有解析出的材质 binding”“GPU 纹理成功上传”必须分别验证，默认灰色或白色 fallback 不算原生材质成功。

## 5. SceneEdits：非破坏式编辑存档

`SceneEdits` 在 [scene_edits.rs](../crates/sky-core/src/scene_edits.rs#L304) 记录 library 指纹、level、稳定递增的新增节点 id，以及 nodes、terrain_stamps、clay_stamps、original_edits、animations。新增的 `PropNode`、源 TGCL 对象、运行时 instance 数组不是同一 id 空间：

- `PropNode.id` 是编辑文档中新增节点的 id。
- `OriginalTarget::Instance(index)` 指向关卡 instance 数组；`TerrainChunk(index)` 指原始地形块，见 [scene_edits.rs](../crates/sky-core/src/scene_edits.rs#L264)。
- 复制源实例还保留 `source_instance` 来源信息；资产路径只是几何定位，不能代替源实例的材质参数/来源记录。
- JSON 反序列化经 `SceneEditsWire → TryFrom → is_valid` 验证版本、引用、数值、数量等，不是把任意 JSON 直接当游戏对象写入；见 [scene_edits.rs](../crates/sky-core/src/scene_edits.rs#L340)。

浏览器 `Placement::load` 使用 `sky.sceneEdits.{library}:{level}`；项目模式再加 `sky.project.{id}.` 前缀。`commit` 在写 localStorage 前检查当前磁盘值是否仍等于上次读值，以阻止另一个窗口静默覆盖，再刷新渲染/碰撞缓存；见 [placement.rs](../crates/sky-editor/src/placement.rs#L144)。UI 变换/预览只是在源数据之上叠加 edits，并不等于已经修改原版文件。

项目注册、项目命名空间及项目 JSON 导入/导出由 [projects.js](../web/projects.js#L40) 的 `readProjects`、`installProject`、`decodeProject`、`exportProject` 管理。项目存档可移植不代表同时打包全部商业游戏资源；重新打开仍需匹配的资产库。

## 6. 原生导出：共享场景烘焙与平台边界

Steam 路径由桌面壳接收 `export-steam-patch` / `apply-steam-patch` / `restore-steam-patch` IPC，见 [main.rs](../crates/sky-desktop/src/main.rs#L509)。`steam_patch::validate_request` 校验 level 路径、资源 fingerprint 与 SceneEdits，`build_with_stock` 将支持的编辑分别写入 Objects/Resources/BstBaked，并对额外依赖和文件做 hash 校验；见 [steam_patch.rs](../crates/sky-desktop/src/steam_patch.rs#L45)。主要分工：

- `steam_patch/objects.rs`：原生物件和资源依赖；不是简单复制编辑器 JSON。
- `steam_patch/animations.rs`、`animation_keys.rs`：已支持的原生动画记录；遇到不安全的 Parent 关系会拒绝相应导出。
- `steam_patch/terrain.rs`、`terrain/clay.rs`、`cloud.rs`：地形/黏土/云数据写入。
- `steam_patch/install.rs`：原版备份、应用/还原与依赖校验；它才是显式写 Steam 安装资源的路径，不能与只读 VFS 混淆。

APK / IPA / ZIP 的资源导入与原生写出是两条路径。`legacy::import_into` 将内置转换运行时暂存后调用 Python，结果缓存到 `%LOCALAPPDATA%/SkyEditor/imports/<id>`；见 [legacy.rs](../crates/sky-desktop/src/legacy.rs#L39)。[import_legacy.py](../scripts/import_legacy.py#L21) 从 APK 的 `assets/Data/...`、IPA 的 `Payload/<app>.app/Data/...` 或资源 ZIP 抽取白名单文件，归一化为 `zlegacy/Data/...`，验证/转换 Baked 并生成 `import.json`；原始包体不会被当场改写。预览用的格式转换不自动证明原包可写出。

本次从 gvqi 获取的 latest 为 **0.35.2、约 2.85 GB 单体 APK**，manifest 对应 `nativeAndroid32` profile；已观察到 6,925 个 v32 网格、原生 Android reflection/SPIR-V 和 ETC2 目录纹理。下载 UI 已确认版本并完成原包 SHA-256 校验。latest 导入已读取 116 个关卡，其中 115 个 Objects/Baked 保留原生字节，WorldEmpty 的 v51 转换只供预览，来源 schema/fingerprint 不匹配时拒绝写回；这项导入统计不等于全部关卡已完成导出验证。版本和样本证据见 [NATIVE_MODEL_EXPORT.md](NATIVE_MODEL_EXPORT.md#L17)。

最新单体包的 [apk_scene::export](../crates/sky-desktop/src/apk_scene.rs#L160) 已接入共享场景写出：`extract_native_tree` 从源 APK 向隔离临时树提取 `initial/Data` 原生资源，保留 Android mesh/shader/纹理字节；`normalize_native_scene` 规范化 `zlegacy` asset key、来源关卡和目标目录；`native_patches` 调用 [steam_patch::build_apk_resources](../crates/sky-desktop/src/steam_patch.rs#L74)，将 Objects、Resources、Baked 与新增依赖形成 `Data/...` 补丁。它复用 Steam 的场景烘焙逻辑，但显式选择 `ExportPlatform::Android`；不能安全表达的改动、未知 manifest/schema 和原包变化均拒绝写回。原物件编辑、复制/新增、受支持动画/地形及导入模型由这条链处理。真实 latest 的联合原生结构 fixture 已通过：导入带 2×2 PNG 的三角模型写出 Android v32 mesh 与 ETC2 目录 KTX，同时包含复制/删除、1.7 秒循环 TRS 关键帧动画和地形笔刷，共 5 项变更资源；输出 ZIP 逐字节复读核验，源 APK SHA-256 不变，未混用 Steam 原生资源。报告见 [scene-validation.json](../target/apk-latest/scene-validation.json)，其中 `deviceRuntimeVerified` 仍为 `false`。

`write_static_mesh` 现在放行 `StaticMeshTarget::{SteamV32,AndroidV32}`；latest APK 的样本证实二者使用相同 v32 wire 布局。旧 AndroidV28/IosV23 仍报 unsupported；旧版 0.8.3 分包仍仅有原 LevelMesh 变换/删除路径，不能直接套用新平台能力。见 [mesh_write.rs](../crates/sky-formats/src/mesh_write.rs#L21)。Android 平台检查要求兼容的 10f/11f/11h/13f/13h `.android.ref`、`.android.vs.spv`、`.android.fs.spv` 和 ETC2 目录资源；不回退 Windows shader/BC 纹理。导入模型由 PNG/JPEG 生成 RGBA8/sRGB KTX，ETC2 表示目标目录而非生成贴图的压缩编码。导入模型的原生导出只接受单面不透明的漫反射颜色/底色贴图；金属、非 1 粗糙度、金属粗糙度贴图、自发光、透明/遮罩、双面和多 primitive 整体动画等仍明确拒绝，不能称为完整 PBR 或全 shader 支持。

重新打包会移除失效的官方签名并保留原 APK。本地 [apk_sign::sign](../crates/sky-desktop/src/apk_sign.rs#L20) 已实现调用 SDK zipalign、apksigner，用编辑器独立证书签名后执行签名/对齐检查；目前限定已识别的 latest 单体 manifest，不支持旧 split 容器；仅确认 SDK 工具与 JDK 可用，实际 fixture 签名及签名/对齐结果校验仍待完成。编辑器证书不是官方证书，不能覆盖安装官方签名的应用。IPA 资源导入不代表已实现 IPA 重打包/签名。

原包清单、布局比较、解析器往返和 native structural test，只能证明对应格式与结构检查；签名工具校验、设备安装、游戏实际加载和视觉效果需要分别验证。**本次尚无 Android 设备安装/游戏运行验收**，所以不能把“已有 Android 原生写出与签名实现”写成“已验证可运行 APK”。

## 7. 排查一个对象时建议沿这条链定位

1. 从当前 library/level 和 TGCL object index 找到原生记录与 TypeDef，确认资源名、render/enabled、transform 和材质参数。
2. 如引用指向 Clump，展开其 data；如涉及 Parent/运动控制器，单独检查关系与开关，不按树状继承猜测。
3. 用来源上下文解析 MeshDefs/ImageDefs alias、实际 mesh 与纹理路径，区分 bundle 和 processing 变体。
4. 分别验证格式解析、语义材质 binding、GPU 上传与绘制；不要用 fallback 颜色替代成功证据。
5. 编辑器新增/复制/移动后核对 SceneEdits 的 node/source_instance/original target；如需游戏侧结果，再走相应原生导出校验。

本文为源码静态说明；未运行 cargo、未应用补丁、未修改游戏资源。具体功能是否在目标游戏版本中成功，还需对应格式样本与端到端运行验证。
