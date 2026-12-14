# 第三方代码与署名

## Sky_Map_Editor_0318（县小威）

- 作者：县小威（XianXiaoWei）<https://github.com/XianXiaoWei>
- 项目：<https://github.com/XianXiaoWei/Sky_Map_Editor_0318>
- 许可：《禁止商用版权许可》，全文见 [licenses/Sky_Map_Editor_0318-LICENSE.md](../licenses/Sky_Map_Editor_0318-LICENSE.md)。
  仅限学习、研究和非商业用途；传播时须保留作者署名、版权声明和许可文件；
  商业使用须另行取得作者的书面许可。

本项目中移植自该项目的部分：

| 本项目文件 | 来源文件 | 修改 |
| --- | --- | --- |
| `crates/sky-render/src/flowers.rs` | `src/core/flower-distribution.ts`、`flower-vertices-runtime.ts`、`flower-update-runtime.ts` | TypeScript 改写为 Rust；用普通结构体代替原生内存布局；地面检测改为烘焙地形的 XZ 网格；输出顶点按 PC 版 Flower-13f 着色器调整（草叶标记写入 `a_userData0.w`，淡入淡出改为缩放高度和大小） |

这部分代码不受本项目其他部分的授权方式影响，仍遵循上述许可。
