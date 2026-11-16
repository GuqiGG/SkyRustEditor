# 游戏数据格式（逆向结论）

全部结论都在本机数据上用 `sky-tools check <游戏目录>` 回归验证过（2026-11-15，指纹 `b7a9343f4911c24e`）。
新版本出来后先跑一遍 `sky-tools check`，再更新本文件。

| 格式 | 解析器 | 覆盖率 |
|---|---|---|
| `.win.ref` 着色器反射 | `sky-formats/src/shader_ref.rs` | 1233 / 1233 |
| `Objects.level.bin`（TGCL） | `sky-formats/src/tgcl.rs` | 116 / 116 关卡，176 个文件全部精确读到 EOF |
| `BstBaked.meshes`（LVL0 / GEO0） | `sky-formats/src/baked.rs` | 116 / 116（8 个关卡没有烘焙几何，按空地形处理） |
| `*.mesh` | `sky-formats/src/mesh.rs` | 6925 / 6925（补齐多 LOD + `ZipPos` 10-10-10 + `ZipUvs` 16 位量化后全覆盖；关卡引用的 3917 个模型无缺失） |
| `*.ktx` | `sky-formats/src/ktx.rs` | 716 / 716（BC7 sRGB 571、BC7 88、BC4 46、RGBA8 9、SRGB8_A8 2） |
| `*Defs.lua` 资源表 | `sky-formats/src/luadefs.rs` | Mesh / Image / Shader 定义 |

## `.win.ref`

所有名字字段都是定长、NUL 填充。SPIR-V 里没有任何 `OpName`，名字只能从这里来；布局（偏移、binding）以 SPIR-V 为准。

```
u32 0x394  u32 stage_count  u32 ?  u32 ?
每个 stage：
  u8 stage(0=VS,3=FS)  u8 1  u8 n_blocks  u8 n_inputs  u8 n_outputs  u8 n_samplers  u8 n_ubos  u8 n_table
  u32 0  char entry[32]
  blocks   : char name[30] u16 n; n × { char name[28] u8 type u8 flags u16 count u24 offset u8 0xFF }
  inputs   : VS: char name[28] u8 type u8 semantic u8 location u8 0；其他: char name[30] u8 type u8 location
  outputs  : char name[30] u8 type u8 location
  samplers : char name[30] u8 type u8 binding
  ubos     : char name[30] u8 a u8 binding u16 size u16 flags
  table    : n_table 字节
文件尾：56 + 48·k 字节的附加记录表（尚未解码）
```
顶点属性语义号：1 position、2 color、3 normal、5 uv0、6 uv1、13/14/15 light0/1/2。

## `*.mesh`（version 32）

```
0x00 u32 32   0x04 char name[64]   0x44 u32 lod_count?   0x48 u32 animated
0x52 u32 compressed_size   0x56 u32 raw_size   0x5A LZ4 block
载荷：
0x00 +inf   0x04 bounds min/max（重复两次）   0x34 4 组 UV 的 min/max
0x74 u32 vertex_count, index_count, …
0x94 u8 flags[31]：flags[0]=1 普通流；0 = 压缩流（ZipPos/ZipUvs，待逆向）；flags[15]≠0 带蒙皮
0xB3 起：
  vertex_count × { f32 pos[3]; u8 color[4] }
  vertex_count × snorm8 normal[4]
  vertex_count × half uv[4][2]          （着色器里 a_uv0 = 前 4 个 half，a_uv1 = 后 4 个）
  [蒙皮] vertex_count × { u8 bone[4]; unorm8 weight[4] }   权重和 = 255
  index_count × u16
```
文件名后缀 `_CompOcc _StripNorm _ZipPos _ZipUvs _StripAnim _StripUv13` 是内容管线加的，关卡里引用的名字不带这些后缀；
另外 `MeshDefs.lua` 里 `resource "Mesh" "<名字>" { source = "<文件>.fbx" }` 给出别名。

## `Objects.level.bin`（TGCL）

```
"TGCL" u32 1  u32 n_types u32 n_fields u32 n_objects u32 ?
u32 types_off u32 fields_off u32 strings_off u32 data_off u32 file_size
types  : { u32 name, u32 first_field, u32 field_count }
fields : { u32 kind, u32 name, u32 size, u32 extra }
         kind 0 POD(size 字节) / 1 C 字符串 / 2 对象引用(u32，0xFFFFFFFF 为空)
         kind 3 数组：u32 count + 元素；extra = 0xFFFFFFFF 为引用数组，否则是类型 extra 的内嵌结构
data   : n_objects × { u32 type, cstring name, 按类型字段顺序排列的值 }
```
关键类型：`LevelMesh`（`resourceName`、`shaderName`、`transform` 列主序 mat4、`shaderParams`、`enabled`、`render`）、
`LevelMaterial`（`material` 枚举、`baseColor`、`shaderName`、`shaderParams`）、`TerrainBlob`、`EnvNode`、`Checkpoint`
（`resumeRegion` → `Marker{pos, quat, scale}`，编辑器用第一个作为初始镜头位置）、`PointLight`（只有 `transform`）。

## `BstBaked.meshes`（LVL0）

```
"LVL0" u32 version(60/61) u32 n_chunks; n × { char tag[4]; u32 offset; u32 size }   → GEO0、LOD0、METR
GEO0：
  u32 index_count, vertex_count, terrain_chunks, extra_chunks, d, vb_size
  vb_size 字节：meshoptimizer 顶点编码（头字节 0xA0），stride 36：
      f32 pos[3]; snorm8 normal[4]; u8 material[4]; unorm8 weight[4];
      unorm8 light0[4]; unorm8 light1[4]; unorm8 light2[4]
  index_count × u8：块内局部索引
  (terrain_chunks + extra_chunks) × 56 字节块记录：
      u32 index_start, u32 vertex_start, u32 id, u16 index_count, u8 vertex_count, u8 flags, f32[10]
```
前 `terrain_chunks` 块是地形，后面的 `extra_chunks` 块是烘焙云海几何。
顶点 `material[]` 是 `LevelMaterial.material` 枚举，`weight[]` 是混合权重。
官方地形着色器（`GrassSh` / `RockFaceSh` / `SandSh` / `SnowSh`，见 `ShaderDefs.lua` 的 `TerrainMats` 组）的顶点输入
正好是 `a_position a_normal a_light0 a_light1 a_light2`，与这 36 字节一一对应。`GrassSh` 不采样任何漫反射贴图：
地形颜色 = `u_matColor`（`baseColor`）× 光照，所以地形的真实颜色只能由官方着色器算出来。
LOD0、METR 尚未解码。

## 资源表 `initial/Data/Resources/*Defs.lua`

`resource|resourcedef "<Kind>" "<Name>" { key = value, … }`。`ImageDefs.lua` 把资源名映射到贴图文件
（如 `BasicGeoAtlas1` → `LandColTex`），`ShaderDefs.lua` 给出每个着色器的 `group`（`TerrainMats`、`Opaque`、
`Blended`、`ObjectDecal`、`ObjectSkirt` …）、`vs` / `fs` 源名和 `defines`——这是逆向 7 个渲染层的主要依据。

## animpack（待做）

见 `计划.md` 的线索表，尚未开始验证。
