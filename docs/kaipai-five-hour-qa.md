# 开拍适配五小时冲刺 QA 报告

更新时间：2026-12-27

## 结论

当前 QA 可复现的检查全部通过。Python 归档测试 5/5，当前源码 Rust 开拍相关测试 46/46，当前源码矩阵 helper 重新执行 119 套模板 × 3 种画幅共 357 个组合，退出码为 0。矩阵中 119 个模板均在 wide、tall、square 各执行一次，缺失资源为 0，未发现计划生成错误。本轮还完成了 SEC0054 开拍原片与 Concat 对照工程的完整导出、全帧比较和配方审计。

本报告只记录测试和观测结果。适配器生产代码的修改范围以工作区审查结果为准，QA 文件没有覆盖或重置工作区原有的 P7/P8 改动、Qoder 调研文档和其他智能体新文件。

## 阶段记录

| 阶段 | 状态 | 结果 |
|---|---|---|
| 基线盘点 | 完成 | 保留 P7/P8 工作区修改，固定 Qoder 证据、测试工程和本地素材目录 |
| 工程与资源证据 | 完成 | 形成证据等级、模板覆盖矩阵、Manifest Schema 和资源指纹记录 |
| 适配器实现 | 完成 | 增加通用 Manifest 模块、能力注册表和字幕坐标回归，接入点保持在开拍适配器边界 |
| 回归与运行 | 完成 | Python、Rust、119×3 helper、GPU 预览抽帧、字幕边界和桌面窗口均有退出码或运行证据 |
| 交付审计 | 完成 | Markdown、HTML、CSV、JSON、接触表和逐帧比较报告已生成，等待分片提交推送 |

失败和阻塞记录包括早期错误工作目录导致的 helper 和 Rust 命令失败、系统管理员权限不足导致的 Chocolatey 安装失败，以及外部 DirectML 下载 TLS EOF。前两类已通过正确工作目录和工作区外工具链恢复。开拍原片逐帧对照已完成，但像素级同款仍未通过，差异和证据见《开拍完整导出与逐帧像素对照审计》。

### 分阶段审计

| 阶段 | 已完成 | 失败 | 阻塞 | 下一步 |
|---|---|---|---|---|
| 基线盘点 | 固定 Qoder 调研文件、P7/P8 工作区状态、测试工程和本地素材目录 | 曾从仓库根目录启动命令，已停止使用该路径 | 无 | 后续执行前继续从 `src` 或指定 helper 工作目录启动 |
| 工程与资源证据 | 生成证据等级、119 套模板索引、资源指纹和 Manifest Schema | 无 | 已取得 SEC0054 同一工程的完整开拍导出 | 继续扩展到其他代表性模板 |
| 适配器实现 | 接入通用 Manifest、能力注册表、字幕坐标回归和未知资源隔离 | 未知开拍脚本没有执行 | Lua、GLSL 和未知脚本保持禁止执行 | 继续增加经过测量的能力映射，不扩大脚本执行边界 |
| 回归与运行 | Python 5/5、Rust 46/46、119×3 矩阵 357/357、GPU 抽帧、代表性导出和桌面窗口验收通过 | 早期工具链安装和错误工作目录命令失败，已用独立退出码记录 | 无 | 为三种画幅补充完整全片导出抽帧 |
| 交付审计 | Markdown、HTML、CSV、JSON、接触表、日志和退出码已保存 | 最新产物检查首次因变量命名冲突失败，随后重跑成功 | 无 | 以 `qa5-final-current-artifact-check-rerun.exit` 作为最新审计退出码 |

最新产物检查日志为 `src/target/local-win/qa5-final-current-artifact-check-rerun.log`，原始退出码为 `0`，退出码文件为 `src/target/local-win/qa5-final-current-artifact-check-rerun.exit`。

## 主要修改范围

- `src/crates/concat-host/src/kaipai/manifest/mod.rs`
- `src/crates/concat-host/src/kaipai/mod.rs`
- `src/crates/concat-import/src/kaipai/capabilities.rs`
- `src/crates/concat-import/src/kaipai/mod.rs`
- `src/crates/concat-import/src/kaipai/tests.rs`
- `src/crates/concat-import/src/kaipai/text/tests.rs`
- `docs/kaipai-manifest-schema.json`
- `docs/kaipai-template-coverage.csv`
- `docs/kaipai-adapter-optimal-plan.md/html`
- `docs/kaipai-evidence-report.md`
- `docs/kaipai-caption-audit.md`
- `docs/kaipai-five-hour-qa.md/html`

其余已修改的 P7/P8 文件在本轮保留，不做无关重构。

### 完整工作区变更清单

本轮工作区中可见的适配器、测试和文档变更如下。列表中的 P7/P8 文件是既有工作区修改，本轮仅保留并纳入审计，没有重写其业务逻辑。

- `docs/kaipai-packaging.md`
- `scripts/kaipai/archive.py`
- `scripts/kaipai/test_archive.py`
- `src/crates/concat-host/src/kaipai/mod.rs`
- `src/crates/concat-host/src/kaipai/manifest/mod.rs`
- `src/crates/concat-host/src/kaipai/pack/adaptive.rs`
- `src/crates/concat-host/src/kaipai/pack/catalog.rs`
- `src/crates/concat-host/src/kaipai/pack/mod.rs`
- `src/crates/concat-host/src/kaipai/pack/placement.rs`
- `src/crates/concat-host/src/kaipai/pack/tests.rs`
- `src/crates/concat-import/src/kaipai/mod.rs`
- `src/crates/concat-import/src/kaipai/capabilities.rs`
- `src/crates/concat-import/src/kaipai/overlays/canvas.rs`
- `src/crates/concat-import/src/kaipai/overlays/mod.rs`
- `src/crates/concat-import/src/kaipai/overlays/scenes.rs`
- `src/crates/concat-import/src/kaipai/overlays/shake.rs`
- `src/crates/concat-import/src/kaipai/tests.rs`
- `src/crates/concat-import/src/kaipai/text/tests.rs`
- `docs/kaipai-adapter-optimal-plan.md`
- `docs/kaipai-adapter-optimal-plan.html`
- `docs/kaipai-caption-audit.md`
- `docs/kaipai-evidence-report.md`
- `docs/kaipai-five-hour-qa.md`
- `docs/kaipai-five-hour-qa.html`
- `docs/kaipai-manifest-schema.json`
- `docs/kaipai-official-solution.md`
- `docs/kaipai-official-solution.html`
- `docs/kaipai-template-coverage.csv`

`.codex/` 只保存本地工作记录，不作为适配器功能交付物。

## 测试命令和退出码

| 检查 | 命令 | 结果 |
|---|---|---|
| Python 归档测试 | `python -B -m unittest discover scripts/kaipai` | 5 passed，退出码 0 |
| Rust 开拍测试 | 在 `src` 工作目录执行 `cargo test --locked -p concat-host -p concat-import --lib kaipai -- --include-ignored` | 当前 concat-host 17 + concat-import 29，共 46 passed，退出码 0 |
| 119×3 规划矩阵（历史基线） | `.concat-local/p8/last8.exe`，工作目录 `.concat-local/p8` | wide/tall/square 各 119，错误 0，退出码 0 |
| Manifest/能力注册表隔离编译与单测 | `.concat-local/qa5/data-check`，Rust 2024，离线 | 8 passed，编译并运行通过，退出码 0 |
| 能力注册表生产接入回归 | `cargo test --locked -p concat-import --lib kaipai::tests::audit_records_keep_capability_resolution_for_known_and_unknown_packages` | 1 passed，退出码 0 |
| 当前源码桌面构建 | `cargo --config profile.dev.package.concat.debug=0 build --locked -p concat --bin concat` | 退出码 0，窗口运行验收通过 |
| 当前源码 119×3 helper 构建 | `cargo build --release --offline`，工作目录 `.concat-local/qa5` | 构建完成，退出码 0 |
| 当前源码 119×3 helper 运行 | `.concat-local/qa5/target/release/qa5-matrix.exe`，工作目录 `.concat-local/qa5` | wide/tall/square 各 119，错误 0，缺失资源 0，退出码 0 |
| 当前源码 GPU 预览抽帧 | `concat-cli api` 的 `preview.frame` | SEC0054 三画幅各 4 帧，共 12 张 PNG，GPU 日志确认 RTX 5060/DX12，退出码 0 |
| 当前源码完整导出 | `concat-mcp headless` 的 `export_start`/`export_wait` | SEC0054 宽屏 1,978 帧，1918×1080，30fps，H.264/AAC，退出码 0 |

每个 Windows 命令的原始退出码分别保存在：

- `src/target/local-win/qa5-python.log.exit`
- `src/target/local-win/qa5-rust.log.exit`
- `src/target/local-win/qa5-final-rust-rerun-correct-root.exit`
- `src/target/local-win/qa5-final-rust-postfmt.exit`
- `src/target/local-win/qa5-last8.log.exit`
- `src/target/local-win/qa5-data-check.exit`
- `src/target/local-win/qa5-current-matrix-build.exit`
- `src/target/local-win/qa5-current-matrix-run.exit`

## 119×3 矩阵统计

复核时按历史数据表 `.concat-local/qa5/results.csv` 的 `(case, code)` 去重，应有 357 组。按 `case` 分组后，每组应有 119 个不同的模板编号。原始证据仅在本地保留。开拍原片和 P13–P15 导出片按文件名标识，详见[逐帧审计](kaipai-full-export-pixel-audit.md)。

- 模板数量：119
- 画幅：wide、tall、square
- 总组合：357
- 组合分布：每种画幅 119
- `missing` 非零：0
- `status=true`：6。该字段来自现有矩阵程序的 `exact` 计划标志，不表示失败
- `status=false`：351。表示由通用适配器生成近似或回退配方，不能解读为计划错误
- 当前源码冷路径时间中位数：10,328 µs
- 当前源码冷路径 P95：92,831 µs
- 当前源码热路径时间中位数：439 µs
- 当前源码热路径 P95：3,021 µs

原始矩阵和抽帧检查表位于 `.concat-local/qa5/results.csv` 与 `.concat-local/qa5/P8-三画幅检查.csv`。抽帧接触表位于：

- `.concat-local/qa5/wide-review.jpg`
- `.concat-local/qa5/portrait-review.jpg`
- `.concat-local/qa5/square-review.jpg`

## 当前源码 GPU 抽帧

使用当前源码构建的 `concat-cli api` 调用 `preview.frame`，从 `SEC0054` 的三画幅工程分别抽取 0、5、20、40 秒，共 12 张 PNG。运行日志确认 compositor 使用 NVIDIA GeForce RTX 5060 Laptop GPU、DX12，三种画幅的命令退出码均为 0。

- 原始 PNG：`.concat-local/qa5/gpu-stills/`
- GPU 运行和边界机器记录：`.concat-local/qa5/gpu-evidence.json`
- 宽屏接触表：`.concat-local/qa5/gpu-wide-contact.jpg`
- 竖屏接触表：`.concat-local/qa5/gpu-tall-contact.jpg`
- 方形接触表：`.concat-local/qa5/gpu-square-contact.jpg`

通过 `clips.bounds` 对同一批三画幅工程进行字幕和标题边界检查。wide 共 136 个文字块，tall 共 62 个，square 共 61 个，三种画幅的越界数量均为 0。归一化边界范围分别为 wide `x=-0.215068..0.215068, y=-0.127778..0.127778`，tall `x=-0.5..0.5, y=-0.5..0.5`，square `x=-0.306481..0.306481, y=-0.5..0.5`。

## 完整导出验证

本轮先从开拍桌面编辑器完成 `20261222194048.mp4` 的本地完整导出，再用 `concat-mcp headless` 的 `project_open`、`timeline_read`、`export_start` 和 `export_wait` 导出同一 SEC0054 宽屏对照工程。开拍原片为 1,982 帧、1918×1080、30 fps、66.066667 秒，Concat 为 1,978 帧、1918×1080、30 fps、65.933008 秒，两份文件均含 H.264/AAC，Concat 导出退出码为 0。

- 开拍原片：`20261222194048.mp4`
- Concat 导出：`.concat-local/qa5/exports/concat-sec0054-wide.mp4`
- MCP 日志：`.concat-local/qa5/exports/concat-sec0054-mcp.log`
- 导出探针：`.concat-local/qa5/exports/kaipai-full-export-probe.json`、`.concat-local/qa5/exports/concat-sec0054-export-probe.json`

## 原始成片像素对照审计

本轮已完成 SEC0054 的完整逐帧对照。比较程序在 RGB24 帧流上搜索开拍导出前缀偏移，最佳对齐为丢弃开拍前 3 帧，共比较 1,978 帧。平均 MAE 为 7.949357，P95 为 14.66436，平均差异像素比例为 67.55%，P95 为 78.43%。结果说明主体画面、背景模糊和主要文案时序接近，但字幕字形基线、部分动画、场景特效和转场仍有可见差异，不能判定为逐像素同款。详细结果见 `docs/kaipai-full-export-pixel-audit.md` 和 `.concat-local/qa5/pixel-compare/full-sec0054-wide.json`。

## 当前代码测试覆盖

Rust 开拍测试覆盖了以下行为：版本和时间区间的 fail-closed、字幕 Unicode 高亮和相对时间、画幅选择、切点转场、源时间音频尾部、非循环特效窗口、显式回放、场景未知值隔离、叠加标题拆分、跟踪模糊副本、精确毫秒切分、缩放和抖动不重叠、速度能力边界、字体和样式回退、资源路径拒绝、工程重开和编辑保护。

Python 归档测试覆盖了目录归档与恢复的基本不变量。

## 构建与运行验收

使用工作区外的临时工具链完成了当前源码桌面构建。构建命令为 `cargo --config profile.dev.package.concat.debug=0 build --locked -p concat --bin concat`，退出码为 0。构建使用 LLVM 的 `libclang.dll`、FFmpeg 9.1 shared 开发包和项目支持的动态 Whisper 绑定生成流程，环境变量只存在于本次构建进程。

构建后的 `src/target/debug/concat.exe` 已用 `--project` 打开 `.concat-local/p8/P8 · 开拍模板体验`。窗口状态验证为标题 `Concat`、工程名 `P8 · 开拍模板体验`、`1918 × 1080 · 30 fps`、`75` 个片段、`12` 条轨道、状态 `saved`，进程响应正常。运行证据保存在 `src/target/local-win/qa5-desktop.pid` 和 `src/target/local-win/qa5-desktop-runtime.log`。

## 仍受限项目

早期尝试从仓库根目录直接构建独立 release helper 时，`ffmpeg-sys-the-third` 的构建脚本找不到 `pkg-config`，原始失败日志保存在 `src/target/local-win/qa5-matrix.log`。随后使用工作区外工具链并从正确工作目录构建和执行当前源码 helper，已得到 119×3 全部通过的结果。

早期尝试用 Chocolatey 补齐 `pkgconfiglite`、`llvm` 和 `ffmpeg-shared` 时，当前 shell 没有管理员权限，安装命令退出码为 1，未改变系统工具链。随后改用工作区外的官方压缩包完成本次构建。原始日志保存在 `src/target/local-win/qa5-toolchain-install.log`。

早期临时 release helper 的原始退出码为 101，保存在 `src/target/local-win/qa5-matrix.log.exit`。当前源码 helper 的构建和运行退出码均为 0，分别保存在 `src/target/local-win/qa5-current-matrix-build.exit` 和 `src/target/local-win/qa5-current-matrix-run.exit`。曾经把构建与运行合并执行的旧记录 `qa5-current-matrix.exit` 为 101，原因是从错误工作目录启动二进制，已由上述独立构建和正确工作目录运行记录替代。

当前矩阵、GPU 预览抽帧和本次窗口验收验证了计划生成、工程打开、回放安全性和代表性画面的真实绘制，不等同于完整全片导出和与开拍原片逐帧像素差验证。下一阶段应为每个画幅补充完整导出抽帧，并把 `exact/native-approx/static-fallback/unsupported` 作为独立字段写入矩阵。

本轮复核中有一次从仓库根目录执行 Rust 命令，因根目录没有 `Cargo.toml` 返回 101。随后在实际 `src` 工作目录并补齐 FFmpeg DLL 搜索路径后重跑，46 个测试全部通过，最终退出码为 0。

本轮隔离编译还发现并修复了 Manifest `EvidenceLevel` 缺少 `Default` 实现的问题。修复后，Manifest 与能力注册表在不加载 FFmpeg、Whisper 或视觉运行时的条件下可独立编译并执行基本解析与未知资源解析检查。

## QA 产物

本次新增或生成的 QA 文件仅限：

- `docs/kaipai-five-hour-qa.md`
- `.concat-local/qa5/`
- `src/target/local-win/qa5-*.log` 及对应 `.exit`
- `.concat-local/qa5/Cargo.toml` 与当前源码 119×3 helper（从 `.concat-local/qa5` 工作目录执行）

本报告生成时尚未执行提交和推送，本轮未调用付费 API。

## P9/P10 追加复测（2026-12-28）

在上游 `origin/main` 合并后，开拍适配器完成字幕基线、字形级 typewriter、场景曲线采样和转场审计修正。当前工作树的 `concat-import` 开拍测试为 31 passed，Python 归档测试为 5 passed。基于当前适配器重新生成 `qa-wide-SEC0054-p10/project.concat`，使用 headless MCP 导出后完成 1,978 帧全帧比较。

P10 的 MAE 均值为 7.9166，P95 为 14.8810，RMSE 均值为 22.9578，P95 为 37.1472，最佳对齐仍为丢弃开拍前 3 帧。该结果比 P8 的 MAE 和 RMSE 均值略有下降，但接触表仍显示字幕逐帧动画、场景特效和高斯模糊转场存在可见差异，逐像素同款验收仍未通过。

本轮 `cargo build --locked -p concat-mcp` 因本机缺少 `libclang.dll` 退出码 101，P10 成片由已有 headless MCP 二进制导出。当前代码回归有效，完整源码重编译和最终像素验收需在补齐 LLVM/FFmpeg/Whisper 开发依赖后复跑。

## P13 重新编译与逐帧复测（2026-12-28）

本轮补齐 LLVM 18.1.0、FFmpeg 9.0 MSVC shared 开发包以及动态 Whisper/ggml 运行库，使用工作区外工具链重编译当前源码。`cargo build --locked -p concat-mcp` 退出码为 0。Rust 开拍测试由 31 个增至 32 个，全部通过。Python 归档测试 5 个全部通过，脚本编译退出码为 0。

P13 重新生成同一 SEC0054 工程并通过 headless MCP 完整导出。输出 `concat-sec0054-p13.mp4`，1,978 帧，1918×1080，30fps。开拍原片仍为 1,982 帧，最佳对齐为丢弃开拍前 3 帧。

P13 全帧结果为 MAE 均值 7.9093，中位数 6.6201，P95 14.8687，RMSE 均值 22.9093，P95 37.1491，平均差异像素比例 67.55%，MAE 超过 16 的帧 60，超过 32 的帧 20。相对 P10，MAE 均值下降约 0.09%，RMSE 均值下降约 0.21%。

P13 增加了真实开拍字体包解析，并将 605126314「文字快剪」标签恢复为红色衬线字、白色描边和开拍尺寸。工程导入、完整导出、字幕边界和回归测试通过。逐像素同款仍未通过，7.2 秒、7.4 秒、45.6 秒和 61.6 秒附近的转场曲线，以及开拍标签下划线贴图仍存在可见差异。证据见 `docs/kaipai-full-export-pixel-audit.md` 和 `.concat-local/qa5/pixel-compare/full-sec0054-p13.json`。

## P14 下划线贴图与转场曲线（2026-12-28）

P14 在开拍适配器边界内增加了 605126314 包的下划线图片资源，并从 603093539 本地 Lottie 数据校准了高斯模糊、位移和旋转关键帧。适配器没有执行开拍 Lua 或 GLSL 脚本，贴图作为 Concat 原生图片项保存，转场作为原生图片参数和高斯模糊效果保存。

Rust 开拍测试 32/32 通过，LLVM、FFmpeg 和 Whisper 依赖下的当前源码构建通过。SEC0054 重新导出为 `concat-sec0054-p14.mp4`，全帧比较完成 1,978 帧。P14 的 MAE 均值为 `7.9175`，P95 为 `14.8807`，RMSE 均值为 `22.8839`，P95 为 `37.1722`。局部对齐接触表确认 605126314 下划线已经出现，45.5 秒和 61.5 秒窗口出现了与开拍相同阶段的模糊、位移和旋转。全片逐像素同款仍未通过，字幕栅格化、场景层和导出时基差异保留为后续问题。

## P15 剩余字幕、场景和转场复验

P15 对 `603000300` 本地转场包做了只读配置核对。包内声明为 1 秒 `FilterMix`“左右切换”，Concat 原生 push 会产生错误的预切运动，因此适配器改为记录来源包和回退原因的可编辑硬切。`603000001` 仍按本地 240ms 入出场配置保留原生左移。字幕位置继续使用开拍画布左上角归一化中心坐标转换，并复核 604000562 的 1 到 1.25 放大曲线，没有发现需要新增的整体偏移。

P15 的 Rust 开拍测试为 32/32，Python 归档测试为 5/5，完整源码构建成功。使用同一 SEC0054 工程导出 `concat-sec0054-p15.mp4` 后完成 1,978 帧逐帧比较。最佳对齐仍为丢弃开拍前 3 帧，MAE 均值 `7.6342`，P95 `14.6890`，RMSE 均值 `22.5143`，P95 `36.6552`，MAE 超过 16 的帧 `37`，超过 32 的帧 `12`。相对 P14，7.2 秒和 7.4 秒窗口的错误推入已消除，字幕边界与放大场景没有回归。字幕字形、英文内容、部分开拍 FilterMix/GLSL 转场和导出时基仍未达到逐像素同款。
