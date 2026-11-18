# Sky Editor — 架构

一个 wasm 二进制，两种入口：主线程（UI + WebGL2 视口）和 Worker（解析、解码、转译）。
所有游戏格式、着色器转译都在不依赖浏览器的纯 Rust crate 里，可以在本机用 `sky-tools` 跑回归。

```
crates/
  sky-core      共享基础：错误类型、路径规范化、哈希、二进制读取器、日志宏
  sky-formats   游戏格式解析：.ref / .ktx / .mesh / Objects.level.bin / BstBaked.meshes / .animpack / resource.manifest
  sky-spirv     官方 .spv → GLSL ES 3.00 机器转译 + 反射合并（.ref 提供名字，SPIR-V 提供布局）
  sky-assets    资源目录识别、索引、版本指纹、版本差异；只依赖 Vfs trait，不依赖浏览器
  sky-render    WebGL2 渲染核心：GL 上下文封装、着色器程序缓存、纹理/缓冲管理、帧图（7 层由数据驱动）
  sky-scene     场景模型：实体、变换、选择、命令栈（撤销/重做只存差异）、关键帧
  sky-editor    wasm 入口（cdylib）：DOM UI、输入与相机、Worker 桥、持久化（IndexedDB/OPFS）
  sky-desktop   桌面壳（wry/WebView2）：内嵌 web/，在 /__assets/ 只读提供游戏 assets 目录，
                /__assets/__strings/ 只读提供旁边的 data/Strings（地图中文名）
  sky-tools     本机 CLI：格式转储、全量着色器转译验证、版本对比
data/           逆向得到的数据表（渲染层、uniform 语义、版本清单）。适配新版本只改这里
web/            index.html、样式（设计令牌）、引导脚本
scripts/        构建与开发服务器
```

## 线程模型

- **主线程**：只做交互、UI、提交 GL 命令。任何超过 4 ms 的工作都不放这里。
- **Worker 池**（`navigator.hardwareConcurrency - 1`，最少 1 个）：读文件、解析、贴图解码、着色器转译。
  消息用 `postcard` 编码为 `ArrayBuffer` 并以 transfer 方式传递，不做结构化克隆的深拷贝。
- 目录句柄（`FileSystemDirectoryHandle`）可结构化克隆，直接发给 Worker，由 Worker 自己读文件。

## 数据流

```
选择目录 → Vfs → 索引(sky-assets) → 版本指纹 → 缓存命中? ──是──→ 读 OPFS 缓存
                                              └─否─→ Worker 池转译全部着色器 → 写缓存
选地图 → Worker 解析关卡/网格/贴图 → 主线程上传 GPU → 按需编译着色器变体（KHR_parallel_shader_compile）
```

## 坐标与裁剪空间约定

官方着色器是 Vulkan 约定（深度 0..1，帧缓冲 y 向下）。转译器在顶点着色器末尾机械地追加
`gl_Position.z = 2z - w`。画面在离屏 RT 中保持与 Vulkan 相同的内存行序，最后由编辑器自己的
呈现 pass 翻转到画布。这样 `gl_FragCoord`、RT 采样坐标、正反面判定都与 Vulkan 完全一致，
不需要改动任何官方着色器逻辑。

## 不变量

1. 进入 GPU 的游戏画面着色器只来自 `sky-spirv` 对官方 `.spv` 的转译输出。
2. 游戏目录只读。所有写入只发生在 OPFS / IndexedDB。
3. 任何路径都不写死；只认目录结构特征。
4. 解析失败必须带上文件路径和原因上抛到 UI。

## 官方渲染管线（每帧，`crates/sky-editor/src/viewport.rs`）

```
不透明：官方地形（SandSh/GrassSh/RockFaceSh/SnowSh，GEO0 烘焙光）
      + 官方模型（MeshSh 等，LOD0 逐顶点烘焙光；骨骼动画 CPU 蒙皮）
      + 草与花（GrassBlade / Flower）
  ↓ 拷贝深度（u_opaqueDepth）；有冰时拷贝颜色（u_opaqueColor）
冰 MeshIceRefraction（BlendedDepth）：直接画进主画面，写深度
半透明层 rtAlpha0/1：Blended 模型（逐实例由远到近）+ 岸边泡沫 OceanFoamLine
  ↓
体积云：CloudDepth(¼) → CloudFluffySuperCoarse(⅛) → Coarse(¼) → CloudFluffy(½) + 海面 Ocean
  ↓
FogUpsampleHalf（时间累积 + 大气）→ CloudBlur → FogUpsample（合成云/雾/半透明层）
  ↓
Fxaa → CompositeHDR → 自动曝光（LumFeedback 算法）→ 泛光 BloomDownOld/UpOld → Tonemap
```

尚未接入：TemporalAa（及 MotionGen / MotionDilate）、局部水体、水下、树叶官方路径。见 [STATUS.md](STATUS.md)。
