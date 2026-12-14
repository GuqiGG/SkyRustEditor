# 资产库材质基线审计

本次只读检查运行中的 `http://127.0.0.1:8137` 编译版 worker，未修改源码或游戏文件、未运行 cargo。基线采集于 2026-11-21，先于本轮 source-context/material adapter 修复。清单覆盖 Steam 资产库全部 **6,925 个 mesh 路径**，不是任意的 578 项子集。

## 基线计数

| 分类 | 总数 | 有纹理 binding | 仅纯色/过程 shader binding | 无 binding |
|---|---:|---:|---:|---:|
| Props | 1,220 | 907 | 12 | 301 |
| Furniture | 265 | 237 | 9 | 19 |
| Vegetation | 313 | 246 | 22 | 45 |
| Scene | 660 | 558 | 85 | 17 |
| Shrines | 36 | 29 | 1 | 6 |
| Portals | 9 | 7 | 0 | 2 |
| Other | 4,422 | 2,927 | 149 | 1,346 |
| **总计** | **6,925** | **4,911** | **278** | **1,736** |

分类精确复现资产库的文件名及 resource alias 推断。只按文件名估算会得到不同 Props 数量，因此不要将初步的 1,187/287 与最终数据混用。

“有纹理 binding”仅表示解析器生成了纹理路径，不证明 GPU 解码或绘制正确，更不代表完整复现原版 shader。默认 0.55 灰色和共享 1×1 白色 fallback 均不算已修复或原生材质。

## 修复后同口径对照（第一轮 WASM）

使用 `scripts/test_local_web.mjs` 读取新编译磁盘 WASM，同时代理原 editor 的只读资产服务。已断言 before/after **完全相同的 6,925 个路径**；以下仍使用基线分类，避免 alias 修复改变分类导致数字漂移。

| 分类 | 总数 | 有纹理 binding | 仅纯色/过程 shader binding | 无 binding |
|---|---:|---:|---:|---:|
| Props | 1,220 | 1,056 | 12 | 152 |
| Furniture | 265 | 245 | 9 | 11 |
| Vegetation | 313 | 266 | 23 | 24 |
| Scene | 660 | 562 | 84 | 14 |
| Shrines | 36 | 29 | 1 | 6 |
| Portals | 9 | 8 | 0 | 1 |
| Other | 4,422 | 3,559 | 154 | 709 |
| **总计** | **6,925** | **5,725** | **283** | **917** |

第一轮恢复了 **820 项原无 binding 的条目**（813 项有纹理、7 项纯色/过程材质）；另有 2 项旧纯色升级为纹理，共 1,265 项 binding 数据发生变化。尚余 917 项无 binding。这是解析覆盖统计，**GPU 纹理解码/绘制通过数量另测**；不能将 820 项直接称为 GPU 全通过。

唯一旧纹理→无 binding 的路径为 `meshes/data/meshes/bin/docolor_kitelighthorn_01.mesh`。上下文修复把原生默认绑定归到 `initial/.../DoColor_KiteLighthorn_01_CompOcc.mesh`，但几何核验进一步证明旧路径也属于合法的同源 processing 变体：两者解 LZ4 后 positions/normals/UVs/indices 的 SHA-256 全部相同，均 4,288 vertices / 8,190 indices / 同 bounds，仅 CompOcc 辅助流不同。已将这一有证据的恢复点交给实现代理；在下一次扫描确认前，本表保留这个真实丢失状态，不将其掩盖为零回归。

逐路径 before/after 及变更 binding 为 `target/material-audit-diff.jsonl`；摘要为 `target/material-audit-after-summary.json`。剩余原因沿用基线证据，不把“未覆盖”视为“缺原生文件”。

剩余 **419 项有 OutfitDefs 原生定义**的无 binding 路径中，主类为 AvatarCham 142、AvatarHairClipped 132、AvatarClipped 63、AvatarAlpha 15、AvatarFurCham 9、AvatarChamAlpha 8；AvatarHair / ChamButterfly / ChamElderMask / ScrollAlphaTest 各 5，其他小族共 30。普通 Avatar 仅余 1 项（BirthdayHat 的另一 processing 变体），AvatarGem 与 SpiritBody 均为 0。418 项的原生 canonical 解析路径就是缺失条目本身，因此主要是 shader adapter 覆盖，而不是大量同 stem 变体绑定丢失。优先按 Hair/Clipped/Cham 的原版语义扩展，并验证 attrib/ramp/mask/alpha；不能把 ramp 直接当普通 albedo。逐 shader / 每项路径证据在 `target/material-audit-remaining-outfits.json`。

## 基线 Props 301 项无 binding 的进一步归因

- **142 项**在 OutfitDefs 有原生 mesh/material 定义：138 项 Avatar，1 项 Avatar+SpiritBodyAlpha，2 项 AvatarScrollAlphaTest，1 项 AvatarGem。现有 outfit adapter 只接受 LitAlphaColor，因而漏掉这些；不能称为“没有原生材质”。包括 CharSkyKid_Prop_AP02Bell_02、AP03Flute_01、AP04Guitar_01/02、AP19Camera 等 processing 变体。
- **9 项**只有隐藏的原生实例（render=false）：CineCandleSpaceEndCoL1–7、CineCandleSpaceEndCrowd、StormEndStatueBrokenCollision_01。前 8 项有 UnlitAlphaColor+White；最后一项是 DirectionalLightingNoUv 碰撞资源。可用隐藏实例作预览 donor，但不能改动其游戏 render 状态。
- **2 项**为 PropCrab_01/02，场景使用 SpiritMemoryMesh，没有当前 adapter 支持的 diffuse/tint。
- **148 项**尚未在 116 场景的 mesh 材质或当前 PlaceableDefs/OutfitDefs 中找到直接原生定义，需要继续按资源类型调查，不能标为不可修复。例：AP01CandleA_CompOcc 至多个季节 CandleA、AF_S27_CivilianTent、AF_S27_MarketTent 等。额外递归检查其他 24 个 JSON resource registries 未发现这些 mesh 的直接定义；116 场景所有类型/嵌套字段中，5 个 AF_S27 Tent 仅出现于 AutoForestElement.colliderMesh（8 次引用），这是碰撞网格字段，不是材质 donor。MeshDefs 的 AP01CandleA 原生别名为 SeasonCandle05，已将 alias 纳入所有类型搜索，不能凭相似名字套材质。

全库 1,736 项无 binding 中：1,215 项在 OutfitDefs 有定义，2 项在 PlaceableDefs 有定义，24 项只有隐藏原生实例，8 项有 processing 变体 donor 候选，18 项有场景引用但无支持的 diffuse/tint，5 项只出现当前不支持的 sampler，剩余 464 项在本次覆盖的数据里没有直接定义。其中部分是 Avatar、特效或碰撞资源，不能与常规可摆放物件统一按贴图模型处理。

## 同名与外包 bundle 的核验

基线中去掉 `_CompOcc` 等 processing suffix 后有 **10 个多路径家族**；9 个无 binding 的条目有已绑定纹理的兄弟变体。这不是 10 个 exact 同 stem 冲突。已通过 HTTP 读取并计算 SHA-256：**9 组全部不相同**，不能以相同 stem 声称是 byte-identical。

DoColor_KiteLighthorn_01 的候选跨 `initial` 与 `meshes` bundle，其余大多是同 bundle 的 processing 变体。Kite 在 PlaceableDefs 有 White/PropRampS25/UpNormal 的明确原生定义；对其变体迁移应结合 resource 和源上下文。完整 SHA-256 证据位于 `target/material-audit-sibling-hashes.json`。

## 最小共享修复点

1. **原生上下文解析**：场景 mesh 和 texture 都先按来源 bundle 解析，再回退 initial/shared；不要把某 bundle 的路径/材质错误绑定给另一个同名路径。
2. **隐藏 donor 与完整度选择**：扫描预览 donor 时可读取 render=false 的材质，但保持游戏实例状态不变；在多个 donor 中优先完整、可解析的 diffuse 数据。
3. **OutfitDefs shader adapter**：当前只支持 LitAlphaColor，漏掉大量有明确原生定义的 Avatar 系族。应按原版语义单独实现，并将效果不支持状态明确呈现；不要将 attribTex、noise、lightmap、cube、video 等任意 sampler 当 diffuse。
4. **processing 变体映射**：须有资源定义/上下文支持，不能仅凭 basename 或相同大小外推。不要对全库 1,736 项套默认纹理。

## 数据与范围

- `target/material-audit.json`：汇总及逐路径紧凑条目。
- `target/material-audit-items.jsonl`：6,925 行，key/category/status/reason、引用次数、至多一个 nativeExample、至多两个 definitionMatches。
- 内部原始证据：`target/material-audit-index.json`、`target/material-audit-worker.json`、`target/material-audit-native.json`、`target/material-audit-definitions-evidence.json`；大体积原始展开另存 `target/material-audit-raw.json`。
- 116/116 个场景 Objects.level.bin 均成功按 TGCL schema 解析，共 71,334 条 LevelMesh/Beamo/BeamoDecal 引用。
- 额外 60 个 BlobPrefab Objects.level.bin 全部成功解析，但对象类型为 TerrainBlob，零 LevelMesh/Beamo/BeamoDecal；它们不是本次漏扫的直接 mesh 材质 donor。
- native Python 证据没有解 BstBaked 地形材质、过程 actor 展开或 GPU UV/KTX/PVR；编译 worker 基线包含其既有 terrain/outfit adapter。修复后的同口径 worker 对照与 GPU 抽检另行记录。
- 三个导入库仅作额外侦察：worker 分别返回 iOS 628、Android 252、0.4.6 1,004 条绑定。其索引会合并 Steam mesh，但仅扫描导入场景，不能用其未绑定 Steam 路径计算导入失败率。iOS 原生 TGCL 24 场景中有两项旧格式解析失败（Prairie_Tutorial、WorldEmpty），该范围未作全项结论。
