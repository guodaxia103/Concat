# 开拍完整导出与逐帧像素对照审计

## 结论

本报告保留 P8 基线，并追加 P9/P10 修正后的复测结果。工程导入、字幕边界、镜头曲线和导出链路检查通过。像素对照显示主体画面和主要文案时序保持接近，字幕基线、逐字片头动画、场景特效和转场仍有可见差异，因此当前结论是“工程回归通过，逐像素同款验收未通过”。

## P9/P10 修正与复测

- 字幕基线：对 STM0213 双语字幕的首行应用 `+0.018` 画布单位校正，英文行保持原始测量值。typewriter 动画对已有 ASR 时间再按字形拆分，保留源时间区间。
- 片头动画：保留开拍动画时长，typewriter 和 particle 进入效果分别承载为逐字透明度、短暂缩放和整体 settle 曲线。
- 场景特效：场景镜头曲线按 30fps 渲染时钟采样，审计中保留 `effectID` 和 `actionRange`。
- 转场：识别 `603000300`、`603000001` 的正时长 push 转场，并保留 `603093539` 的高斯模糊入出场区间。
- Rust 开拍导入测试：31 passed，退出码 0。
- Python 归档与脚本测试：5 passed，退出码 0。
- 当前适配器重新生成的工程：[qa-wide-SEC0054-p10](F:/Project_AI/Concat/.concat-local/qa5/qa-wide-SEC0054-p10/project.concat)。
- 最新逐帧统计：[full-sec0054-p10.json](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/full-sec0054-p10.json)，[接触表](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/full-sec0054-p10-contact.jpg)，[转场接触表](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/transition-p10-contact.jpg)。

P10 全帧结果为 `1978` 帧，最佳对齐仍为丢弃开拍前 `3` 帧。MAE 均值 `7.9166`，中位数 `6.6163`，P95 `14.8810`。RMSE 均值 `22.9578`，P95 `37.1472`。相对于 P8，MAE 均值下降约 `0.41%`，RMSE 均值下降约 `1.16%`。差异像素比例均值为 `67.64%`，说明编码、字体栅格化、贴图和转场仍然影响逐像素结果，不能据此宣称同款。

本次 P10 成片使用当前适配器生成的工程，并通过现有 headless MCP 渲染器完成导出。由于本机缺少 `libclang.dll`，`cargo build --locked -p concat-mcp` 退出码为 `101`，因此本次成片渲染器仍是已有二进制，不能作为“当前源码完整重编译”的证据。当前代码级回归和导入结果有效，最终像素验收应在补齐编译依赖并重编译 Concat 后再次执行。

## 对照对象

| 项目 | 开拍原片 | Concat 对照 |
| --- | --- | --- |
| 输出 | 1918×1080，30/1，1982 帧，66.066666 秒，124263990 字节 | 1918×1080，30/1，1978 帧，65.933008 秒，22201728 字节 |
| 模板 | SEC0054，草稿 `timeline_1797939648175` | SEC0054，`qa-wide-SEC0054` |
| 导出方式 | 开拍桌面编辑器本地导出，未调用付费接口 | Concat headless MCP `export_start` + `export_wait` |

## 文件证据

- 开拍完整成片：[20261222194048.mp4](C:/Users/gsy/AppData/Local/Meitu/Kaipai/UserData/KaipaiOutput/20261222194048.mp4)
- Concat 完整成片：[concat-sec0054-wide.mp4](F:/Project_AI/Concat/.concat-local/qa5/exports/concat-sec0054-wide.mp4)
- 开拍媒体探针：[kaipai-full-export-probe.json](F:/Project_AI/Concat/.concat-local/qa5/exports/kaipai-full-export-probe.json)
- Concat 媒体探针：[concat-sec0054-export-probe.json](F:/Project_AI/Concat/.concat-local/qa5/exports/concat-sec0054-export-probe.json)
- 完整逐帧统计：[full-sec0054-wide.json](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/full-sec0054-wide.json)
- 抽样接触表：[full-sec0054-wide-contact.jpg](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/full-sec0054-wide-contact.jpg)
- 配方审计：[recipe-audit-sec0054-wide.json](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/recipe-audit-sec0054-wide.json)

## 全帧像素结果

- 对齐搜索比较了 Kaipai 前缀 0、1、2、3 帧，最低抽样 MAE 为 `7.1155`，最终采用丢弃 Kaipai 前 3 帧后按帧号对齐。该偏移与开拍导出开启封面首帧的行为相符。
- 实际比较 `1978` 帧，RGB24 流式读取，没有把全部帧落盘。
- MAE 均值 `7.9494`，中位数 `6.5063`，P95 `14.6644`。RMSE 均值 `23.2278`，P95 `37.3885`。
- 平均有 `67.55%` 的像素存在至少 1 个 RGB 通道差异，P95 为 `78.43%`。这项指标包含 H.264 编码、字体栅格化、阴影和字幕内容差异，不能单独视为位置错位。
- MAE 超过 16 的帧有 `56`，超过 32 的帧有 `20`。

## 配方审计结果

开拍草稿保存了 `110` 个 bubble。type 6 为片头，type 4 有 `37` 个中文句块，type 9 有 `63` 个中英动态字幕块，type 5 有 `9` 个场景标签。Concat 生成了 `136` 个文字项和 `8` 个非文字项，另保留 `216` 个画面关键帧。

| 检查项 | 开拍原始配方 | Concat 当前落盘配方 |
| --- | --- | --- |
| 画布 | `1918.979808714134×1080.0`，草稿内部尺寸 | `1918×1080`，活动时间线 |
| 场景 | 4 段，effectId `440/441/442/443`，时间点 5.920s、14.440s、46.243s、59.550s | 3 个效果层 `fx317/fx318/fx319`，1 个入场转场 `fx316` |
| 字幕动画 | 入场材质 `610000003` 63 次、`610059016` 17 次、`610000010` 12 次，存在 287–1640ms 的多种时长 | 已转换为 Concat 透明度、位置和缩放关键帧，当前项目共 `216` 个关键帧 |
| 文字位置 | bubbleFormula 中心坐标范围 x `0.200`–`0.800`，y `0.196`–`0.900` | Concat 使用中心原点偏移，当前宽屏文字边界检查为 136 块，越界 0 |

## 坐标与字幕位置

开拍 bubble 的 `relativeCenterX/Y` 是相对于整个输出画布左上角的中心坐标。Concat 的 `offset_x/y` 以画布中心为原点，右和下为正。当前适配公式是 `offset_x = relativeCenterX - 0.5` 和 `offset_y = relativeCenterY - 0.5`，像素反算为 `((offset_x + 0.5) × W, (offset_y + 0.5) × H)`。本轮片头标题的中心坐标已经逐项对上，说明坐标起点和画布换算没有发生整体翻转。

已发现的字幕差异主要来自版式语义和字形基线。开拍 type 9 一条记录可能同时包含中文、英文和逐字时间，Concat 会把它拆到中文轨和英文轨，某些动态字幕还会根据字宽和上下行安全间距调整最终落点。以片头后的 `hello`、`大家好`、`特色功能` 为例，Concat 的中心横坐标与开拍接近，纵坐标约有 0.048 的归一化差异，换算到 1080p 约 51 像素。这是需要继续校准的真实位置差异，不属于画布比例换算错误。

## 动画、转场和特效差异

- 字幕动画的素材 ID 和时长已经从开拍配方中读出，Concat 当前以原生透明度、位置和缩放关键帧承载。开拍的特定素材动画仍会产生不同的逐帧曲线，尤其是 `610059016` 和 `610000010`。
- 开拍场景记录有 4 段连续 effectId，Concat 当前落盘只有 3 个独立效果层和 1 个入场转场。当前画面保持了主视频、模糊背景、人像前景和场景素材的层级关系，但场景特效和转场不是逐帧同源复刻。
- 抽样接触表显示主体人物、纵向主画面和背景模糊已经对齐。可见差异集中在红色标题、双语字幕的基线与字体渲染、部分入场时刻和场景文字。

## 验收判断

| 验收层 | 结果 | 依据 |
| --- | --- | --- |
| 开拍本地完整导出 | 通过 | 桌面编辑器显示导出成功，1918×1080，30fps，约 66 秒 |
| Concat 完整导出 | 通过 | `export_start`、`export_wait` 完成，1978 帧，进程退出 0 |
| 全帧比较程序 | 通过 | 1978 帧完成流式比较，比较脚本退出 0 |
| 字幕边界 | 通过 | SEC0054 宽屏文字块 136 个，越界 0 |
| 字幕逐像素同款 | 未通过 | 已量化发现平均像素差异和约 51 像素的动态字幕纵向差异 |
| 转场与场景特效逐帧同款 | 未通过 | 开拍 4 段场景效果与 Concat 3 层效果加 1 个转场的结构仍不相同 |

## 后续修复顺序

1. 补齐 LLVM/FFmpeg/Whisper 的 Windows 开发依赖，使用当前源码重编译 `concat-mcp` 和桌面编辑器，再复跑同一套全帧比较。
2. 继续按模板包校准 `610059016`、`610000010` 和 `605126314` 的真实曲线，重点检查字形逐帧出现和高亮颜色。
3. 将 `603093539` 的高斯模糊转场接入渲染器的原生过渡实现，按开拍的入出场区间做逐帧回归。
4. 保留当前 P9/P10 指标作为回归基线，字幕包围盒、关键帧时间和全帧统计必须一起复核。

本报告使用的开拍文件来自本机当前草稿。素材文件、模板包和视频成片只作为本机审计证据，没有复制到仓库。
