# 开拍模板证据报告

来源包括本地 Qoder 会话 `d615f14d-614b-4a93-bc13-a7607018acf3`、开拍官方方案文件、Concat 本地 `inventory.json`、P5 模板统计和本地可读工程。

## 统计

| 证据等级 | 数量 | 说明 |
|---|---:|---|
| exact | 6 | 同时存在可读 `kaipai-import.json` 和 `project.concat` 的模板编号 |
| measured | 67 | 有字幕锚点或场景数量观测 |
| package | 39 | 有本地素材包或候选资源，但缺少足够时间线观测 |
| inferred | 0 | 只有切换、缓存或目录证据 |
| unknown | 7 | 当前没有可用证据 |

当前清单共有 119 套模板。69 套有字幕角色观测，73 套有场景数记录，22 套明确为无场景，46 套场景状态未知。完整工程目录共发现 6 个不同模板编号。


## 证据分级判定规则

覆盖矩阵由 `.concat-local/kaipai/inventory.json` 的 119 条记录与 P5 的模板/字幕 CSV 交叉生成。判定顺序固定如下，避免把缓存目录或推测当作原始配方。

1. `exact` 仅表示本地同时存在可读的 `kaipai-import.json` 和 `project.concat`，且模板编号一致。它证明 Concat 可回放该工程快照，不等于已证明开拍内部算法的全部参数。
2. `measured` 表示 P5 或 inventory 直接观测到字幕角色、锚点或场景数量。未出现的层、参数和时间值保留未知。
3. `package` 表示本地包、候选素材或效果 ID 已存在，但没有足够时间线证据。只允许建立资源指纹和能力候选。
4. `inferred` 仅表示由缓存/切换/目录关系推断出的低风险信息，本次清单没有仅凭此类证据提升模板等级。
5. `unknown` 表示没有可复核证据，禁止跨模板静默套用。

`scene_status=zero` 是明确观测到 `scenes=0`，与 `scene_status=unknown` 分开。前者禁止额外添加运镜，后者必须先采集完整草稿。

## 回放身份与哈希

Manifest 必须同时保存 `adapterVersion`、`sourceSignature`、`manifestHash` 和 `recipeHash`。
`sourceSignature` 标识输入媒体及其时间边界，`manifestHash` 标识模板清单，`recipeHash` 标识生成配方。三者和适配器版本共同作为缓存键，支持 A→B→A 复用并避免重复创建包装轨道。

## 使用规则

- `exact` 可以复制完整图层并做参数校验。
- `measured` 可以使用已观测的字幕锚点或场景计数，未观测字段必须保持未知。
- `package` 只能解析本地资源声明，不能推断完整配方。
- `inferred` 只能用于低风险回退，必须在审计报告中显示。
- `unknown` 不得静默套用其他模板的效果。
- `scene_status=zero` 禁止额外添加场景运镜。
- `scene_status=unknown` 需要采集完整草稿后再提升证据等级。

## Manifest 字段建议

每个模板 Manifest 应包含 `template`、`evidence`、`canvas`、`captionRoles`、`animations`、`scenes`、`transitions`、`stickers`、`audio`、`capabilities` 和 `fallback`。每条效果记录应包含 `packageId`、`kind`、`startMs`、`endMs`、`layer`、`params`、`keyframes`、`sourceAsset`、`fallback`、`fidelity` 和 `warnings`。

## 后续采集顺序

1. 优先补齐高使用率模板和 46 套场景未知模板。
2. 对有 `effects` 的 22 套模板读取 `configuration.plist` 和参数表。
3. 对字幕角色超过一个的模板采集同屏槽位和父子句关系。
4. 对 exact 工程做横屏、竖屏、方形三画幅回归。
5. 每次采集后更新 CSV，不直接修改推断结果为 exact。
