# 开拍完整导出与逐帧像素对照审计

## 结论

本报告保留 P8 基线，并追加 P9/P10/P13/P14 修正后的复测结果。工程导入、字幕边界、镜头曲线和导出链路检查通过。P14 已接入 605126314「文字快剪」包内的红色下划线贴图，并按 603093539 包内 Lottie 数据校准高斯模糊、位移和旋转曲线。像素对照显示主体画面和主要文案时序保持接近，字幕逐字曲线、场景纹理和部分转场仍有可见差异，因此当前结论是“本轮目标修复验收通过，逐像素同款验收未通过”。

## P9/P10 修正与复测

- 字幕基线：对 STM0213 双语字幕的首行应用 `+0.018` 画布单位校正，英文行保持原始测量值。typewriter 动画对已有 ASR 时间再按字形拆分，保留源时间区间。
- 片头动画：保留开拍动画时长，typewriter 和 particle 进入效果分别承载为逐字透明度、短暂缩放和整体 settle 曲线。
- 场景特效：场景镜头曲线按 30fps 渲染时钟采样，审计中保留 `effectID` 和 `actionRange`。
- 转场：识别 `603000300`、`603000001` 的正时长 push 转场，并保留 `603093539` 的高斯模糊入出场区间。
- Rust 开拍导入测试：31 passed，退出码 0。
- Python 归档与脚本测试：5 passed，退出码 0。
- 当前适配器重新生成的工程：[qa-wide-SEC0054-p10](F:/Project_AI/Concat/.concat-local/qa5/qa-wide-SEC0054-p10/project.concat)。
- 最新逐帧统计：[full-sec0054-p10.json](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/full-sec0054-p10.json)，[接触表](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/full-sec0054-p10-contact.jpg)，[转场接触表](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/transition-p10-contact.jpg)。

P10 全帧结果为 `1978` 帧，最佳对齐仍为丢弃开拍前 `3` 帧。P10 的 MAE 均值 `7.9166`，中位数 `6.6163`，P95 `14.8810`。P13 使用补齐字体和标签样式的当前源码重编译二进制重新导出，MAE 均值 `7.9093`，中位数 `6.6201`，P95 `14.8687`，RMSE 均值 `22.9093`，P95 `37.1491`，差异像素比例均值 `67.55%`。相对于 P10，P13 的 MAE 均值下降约 `0.09%`，RMSE 均值下降约 `0.21%`。差异像素比例仍受编码、字幕栅格化、下划线贴图和转场实现影响，不能据此宣称同款。

P13 成片使用当前适配器生成的工程，并通过补齐 LLVM 18.1.0、FFmpeg 9.0 shared 开发包和动态 Whisper/ggml 运行库后重新编译的 `concat-mcp` 完成导出。`cargo build --locked -p concat-mcp` 退出码为 `0`。MCP `export_wait` 返回 `state=done`，完整输出为 `C:/Users/gsy/concat-sec0054-p13.mp4`。进程结束时 headless MCP 提示桌面窗口未开启自动化服务，这是 MCP 进程收尾提示，不影响已完成的导出结果。

## P13 工具链与回归证据

- LLVM：`F:/toolchain/LLVM/bin/libclang.dll`，用于 `ffmpeg-sys-the-third` 和 Whisper 绑定生成。
- FFmpeg：`F:/toolchain/ffmpeg-sdk2/include`、`lib`、`bin`，使用 MSVC shared 开发包。
- Rust 开拍导入测试：32 passed，退出码 0。
- Python 归档测试：5 passed，退出码 0。
- Python 脚本编译：退出码 0。
- 完整导出：`C:/Users/gsy/concat-sec0054-p13.mp4`，1,978 帧，1918×1080，30fps。
- 逐帧统计：[full-sec0054-p13.json](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/full-sec0054-p13.json)。
- 接触表：[full-sec0054-p13-contact.jpg](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/full-sec0054-p13-contact.jpg)。

P13 通过工程导入、完整导出、字幕边界和回归测试验收。逐像素同款验收仍未通过，接触表中 7.2 秒、7.4 秒、45.6 秒和 61.6 秒附近仍能看到转场曲线和开拍下划线贴图的差异。

## P14 下划线贴图与转场曲线复测

P14 使用当前源码重新编译 `concat-mcp`，重新生成同一 SEC0054 工程并通过 `export_start`、`export_wait` 完成导出。下划线资源来自开拍本地包 `605126314/ar/res/arp/mcpResource-22/seqFrame_00023.png`，适配器以独立 `Sticker` 图片项挂在对应 `文字快剪` 标签的时间范围内，位置仍使用开拍的 `relativeCenterX/Y` 转换到 Concat 中心原点坐标。

603093539 包的本地 Lottie 数据显示，入场段使用 156.1 的高斯模糊、-0.165 的横向偏移和 11 度旋转，出场段从 0 逐步移动到 -0.108 并旋转到 -8 度。P14 已把这些关键帧写入原生可编辑的图片参数，保留 125ms 出场和 167ms 入场时长，并继续限制在相邻切点内。

- Rust 开拍导入测试：32 passed，退出码 0。
- 完整导出：`C:/Users/gsy/concat-sec0054-p14.mp4`，1,978 帧，1918×1080，30fps。
- 逐帧统计：[full-sec0054-p14.json](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/full-sec0054-p14.json)。
- 全片接触表：[full-sec0054-p14-contact.jpg](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/full-sec0054-p14-contact.jpg)。
- 转场窗口接触表：[transition-sec0054-p14-aligned.jpg](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/transition-sec0054-p14-aligned.jpg)。

P14 全片比较仍为 1,978 帧，最佳对齐为丢弃开拍前 3 帧。MAE 均值 `7.9175`，中位数 `6.6213`，P95 `14.8807`，RMSE 均值 `22.8839`，P95 `37.1722`。与 P13 相比，全片指标基本持平，说明本轮改动集中在局部贴图和转场窗口，未改变其他画面。局部对齐接触表显示 45.5 秒和 61.5 秒附近已经出现与开拍一致的模糊、位移和旋转阶段，文字快剪下划线也已可见。全片逐像素同款仍未通过，字幕栅格化、场景纹理和开拍导出时基差异仍需单独处理。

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

## P15 剩余转场修正与复验

P15 核对了开拍本地 `603000300` 包的 `configuration.plist` 和 `mvar/ar/configuration.plist`。该包是 1 秒 `FilterMix`“左右切换”，与 Concat 原生 `push` 的预切位移语义不同。此前的映射会在约 7.2 秒处产生开拍原片没有的强推入和模糊。适配器现在保留原始包 ID 和时长审计，落盘为可编辑的 `concat.hard-cut`，并只对本地配置和逐帧结果均支持的 `603000001` 继续使用 240ms 原生左移。

字幕位置和 604000562 放大场景使用原始 `relativeCenterX/Y`、本地包曲线和三画幅边界测试复核。没有发现新的整体坐标翻转或场景曲线偏差，因此没有添加无证据的全局偏移。字幕字体栅格化、英文内容和部分开拍动画仍会造成像素差异，报告继续单独标记为近似。

- Rust 开拍导入测试：32 passed，退出码 0。
- Python 归档测试：5 passed，退出码 0。
- 完整构建：`.codex/build-full.cmd` 成功，退出码 0。
- 完整导出：`C:/Users/gsy/concat-sec0054-p15.mp4`，1,978 帧，1918×1080，30fps。
- 逐帧统计：[full-sec0054-p15.json](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/full-sec0054-p15.json)。
- 全片接触表：[full-sec0054-p15-contact.jpg](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/full-sec0054-p15-contact.jpg)。
- 转场窗口接触表：[targeted-sec0054-p15-aligned.jpg](F:/Project_AI/Concat/.concat-local/qa5/pixel-compare/targeted-sec0054-p15-aligned.jpg)。

P15 全片比较仍为 1,978 帧，最佳对齐为丢弃开拍前 3 帧。MAE 均值从 P14 的 `7.9175` 降到 `7.6342`，中位数 `6.5878`，P95 `14.6890`，RMSE 均值 `22.5143`，P95 `36.6552`，差异像素比例均值 `67.20%`。MAE 超过 16 的帧从 `64` 降到 `37`，超过 32 的帧从 `20` 降到 `12`。7.2 秒和 7.4 秒的错误运动已消除，字幕边界和 604000562 放大场景未回归。全片逐像素同款仍未通过，剩余差异主要来自字幕字形与内容、开拍 FilterMix/GLSL 转场和导出时基，不能宣称已逐像素同款。
