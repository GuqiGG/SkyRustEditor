# Steam 原版资产复用验证

## 本次改动

- 对跨关卡的原版网格及贴图，使用 Steam 安装清单中已存在的文件，核对 bundle、大小和 SHA-1，不修改资源清单，不生成新依赖文件。
- 网格输出完整的关卡资源别名定义，保留原始 `source`、`processing` 等字段。全局 `MeshDefs.lua` 中存在定义，不等于游戏已经预加载该网格；只追加原名引用会造成 `Unable to find resource definition for Mesh`。
- 2026-11-23 晚间遇境补丁再次暴露同类问题：本地 donor 分支仍生成 `resourceref "Mesh" "CShrineCivilian_01"`。此分支与跨地图分支都必须核对现有网格并输出完整定义；修复当前资源脚本时保留对象 BIN 和地形字节，不清空用户地图。
- `Prop_PastryTeaTable` 使用对应 `PlaceableDefs.json` 的静态材质参数与自己的原版网格。位置、旋转、缩放沿用项目文档。不把穿戴款偷偷替换成外形不同的放置款，也不自动添加座位、茶杯、食物等玩法组件。
- stairs 精确资产 `meshes/data/meshes/bin/ap24houseinterior_stairs.mesh` 兼容旧 LevelMesh 的字段布局；仅 `frustrumCulling`、`lodPercents` 使用当前目标地图原版类型匹配的默认值，其他未知缺字段继续拒绝，着色器参数按字段名与类型投影。
- 此楼梯仅在 Steam 使用原始碰撞 donor：原 MeshDefs 必须保留 `registerCollision=true` 与已验证的处理字段，原对象需为静态、启用碰撞、无外部 collider 引用。新增输出保留该精确资产的 `collision=true`，其他资产与 Android 不泛开碰撞。不重建或替换原网格，保留 WoodBase / WoodBaseSh / PropRampAntiqueTint 材质；回读成功不等于人工行走验收。
- 无法安全表达的资产继续明确提示，不以预览成功或 BIN 往返成功冒充游戏验证。

## 验证范围

- 安装清单解析、路径安全与 SHA-1 校验有单元测试。
- 原版船、晨岛门及糕点茶桌已完成只读导出测试：网格来源、材质字段、无新依赖与输入文件不变。
- 全工作区标准测试此前共 178 项通过；本次发现原名注册失败后新增完整别名及保守名称长度断言。
- 第一次完整别名实机加载暴露 `len + 1 <= N` 原生断言。别名改为 31 字节（含终止符不超过 32 字节），不声称已确定游戏所有字符串字段的真实容量；冲突检查保留。
- 2026-11-23 18:33:05 通过 Steam 正式入口启动三件测试物体补丁，最新日志确认 CandleSpace 加载、local init、服务器连接与 `Recvd EnterGame`；加载及入场阶段无 `[E]`。退出进入 `Game::Terminate()` 后仍有 Renderer 内存清理错误，与此前日志中的退出错误同类，尚未修复。这证明该组合可加载，不等于完整生命周期无错误、逐件视觉验收或整个资产库兼容。
- 测试结束后使用原有校验哈希的事务恢复测试前场景，不改动原版网格、贴图或原生资源清单。

## 仍不支持

- Steam 新生成网格/贴图的资源清单扩展未验证，因此需要此类新依赖的自定义导入模型仍拒绝应用。
- 原版材质只覆盖已核实的字段；未复现的 Avatar 等复杂着色器不声称外观准确。
- Steam 地形块删除仍拦截，以避免原生 `triCount != 0` 断言。
