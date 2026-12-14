# 遇境原客户端交接

目标是在 Steam《光遇》原客户端中加载用户编辑的遇境（CandleSpace）。测试客户端版本为 0.35.2.426499。关联资源标识为 R334c5d8d。本次交接已保存完整编辑快照和两份原生格式候选文件。原客户端载入并显示改动尚未证实。

| 文件 | 用途 |
| --- | --- |
| [home-user.scene.json](home-user.scene.json) | 原始 V3 编辑快照。含 69 笔地形和 70 个节点，其中云 21、草 16、花 28、摆件 5。 |
| [BstBaked.meshes](native/CandleSpace/BstBaked.meshes) | 69 笔地形的原生候选。 |
| [Objects.level.bin](native/CandleSpace/Objects.level.bin) | 5 件摆件的原生候选。 |
| [对象映射](evidence/mapping.json) | 节点 ID 178–182 对应的网格及材质。 |
| [原始解析结果](evidence/original.parser.txt)、[候选解析结果](evidence/candidate.parser.txt) | Rust 对象解析对照。 |
| [对象导出脚本](tools/build-candidate.mjs) | 调试脚本留档。依赖原试验目录中的本地原始 BIN、往返 BIN、对象参考夹具与安装版 assets，直接运行前需补齐这些输入和相对路径。 |
| [离线试玩](offline/SkyHome-Offline.exe)、[试玩截图](offline/SkyHome-Offline.png) | 查看完整编辑效果的 Windows 参考，使用 WebView2 和匹配的本机 Steam 资源。此处截图来自独立试玩程序。 |
| [SHA-256 清单](SHA256SUMS.txt) | 核对包内成果。 |

## 导出验证

- 地形经 Rust 解码后，30,838 个顶点的完整顶点缓冲与编辑器回放逐字节一致。11,022 个高度和 10,953 个法线发生变化，最高变化约 +6.45 米。保留 146,298 个索引、195 个区块以及 LOD0、METR。原客户端碰撞与远距离表现待测。
- 对象由 10,094 条增加到 10,099 条，LevelMesh 由 696 增加到 701，原有 34,922 条引用保持不变。追加 1 把椅子和 4 把凳子。椅子材质采用近似绑定。
- 云、草和花仍随 JSON 保存，待转入原生资源。
- 工具调查见 [开发日志](../PROGRESS.md)。对象往返使用本地 SkyToolkit 中的 bin_json_conv.py。地形参照本地 sky_meshes_editor.py 的 GEO0 写入器和 old-to-new 中的 meshoptimizer。地形笔触回放实现在项目的 crates/sky-render/src/terrain_edits.rs。

## Steam 试跑记录

- 两次均先校验原件及候选 SHA-256，再临时替换两个资源，从 Steam 启动。第一次约 18 秒观察到标题为 Sky 且响应正常的窗口。第二次约 35 秒检查时未取得进程记录或截图，原因未定位。
- 两份本地日志均有 CandleSpace 音频库注册。可见资源汇总为 `m_resourceCount = 3983 m_gameResourceCount = 3983, m_levelResourceCount = 0`。日志没有两份候选地图文件已载入的记录，因此无法据此判定渲染成功或判断退出原因。 [试跑日志摘录](evidence/steam-trials.txt)。
- 两次均从备份恢复 Steam 原件。归档前再次计算了安装目录文件的哈希，均匹配试跑前的原件。

| Steam 原件 | SHA-256 |
| --- | --- |
| BstBaked.meshes | f0c37a71aee8821bbc6735a5d3e26727854a0688583e1883a7b9b7870250b5c3 |
| Objects.level.bin | a53ddd8d93037bbe98109d635b70cdf02dc86eb938cc65e33839620675ce7c38 |

接手时先在同一构建下确认客户端确实读取两份候选文件，再用截图检查 5 件摆件和地形变化，并单独验证碰撞。两份候选均包含基于对应版本的关卡数据，请在授权范围内交接。
