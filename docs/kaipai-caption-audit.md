# 开拍字幕适配审计（只读生产逻辑）

本审计聚焦当前 Concat 开拍导入器的字幕路径。结论只依据工作区源码和本次新增的单元测试，不把推断描述成开拍原始数据。审计未调用付费接口，也没有修改导入生产逻辑。

## 已核对的实现行为

### 1. 字幕块类型和父子句

`src/crates/concat-import/src/kaipai/text.rs` 将 `type=4` 和 `type=9` 识别为字幕（约第 126 行）。导入前先收集可见且有文字的 `type=9` 子块，并读取其 `bubbleMapIDs`。当 `type=4` 的 `itemId` 被子块覆盖，或父块引用了可见子块时，父块只记录为 `parent-only`，不会重复创建标题轨道（约第 109–147 行）。

本次新增测试 `visible_type_nine_child_suppresses_covered_type_four_parent` 验证一个可见子句只生成一条标题项，同时保留父句的审计记录。

### 2. 逐字时间和不匹配回退

`words` 会按 `showWordList` 拼接原文，检查每个单字的 `showStartTime/showEndTime` 是否落在句子区间内，且要求拼接结果与显示文本完全相同（`text.rs` 约第 72–97 行）。任一条件失败时返回 `None`。对 `type=9`，调用方记录 `Some words lack matching timing. Kept static text.` 警告，并将 `Title.words` 置为空，保留可编辑的静态字幕（约第 191–202 行）。

本次新增测试 `mismatched_show_word_list_falls_back_to_static_caption` 验证不会把错误的逐字时间写入文档，同时报告回退警告。

### 3. 坐标约定

开拍保存的 `relativeCenterX/Y` 由字幕样式读取。Concat 的 `Picture` 使用中心原点，因此普通字幕路径采用 `relativeCenterX - 0.5` 和 `relativeCenterY - 0.5`。多行包布局只在存在本地行度量时调整行间相对偏移，单行的保存锚点保持不变（`text/style.rs` 约第 19–40、127、182–183 行）。

本次新增测试 `relative_center_is_converted_from_top_left_normalized_coordinates_on_three_aspects` 覆盖 16:9、9:16 和 1:1 画幅，并验证单字幕锚点在中心原点转换后仍为 `(-0.29, 0.174)`。这证明了当前基础坐标换算跨画幅稳定。它不等价于逐帧视觉验收，含有专用包行度量或自动避让的模板仍需抽帧对照。

## 验收指标

以下指标用于后续真实工程抽帧回归，当前单元测试只覆盖其中的数值锚点和回退分支。

| 指标 | 目标 | 当前证据 |
| --- | ---: | --- |
| 归一化锚点转换 | 16:9、9:16、1:1 均保持 `offset = relativeCenter - 0.5` | 三画幅单元测试 |
| 字幕起止时间 | 与源句区间一致，误差 ≤ 1 ms | 源码使用整数毫秒并转换为 Tick，需真实工程抽检 |
| 逐字时间 | 每个单字在句子区间内，误差 ≤ 1 ms | `words` 边界检查；不匹配时静态回退测试 |
| 父子句去重 | 可见 type=9 覆盖 type=4 时只保留子句 | 父子句单元测试 |
| 关键词高亮 | 字符区间不越界，关键字颜色与源数据一致 | 现有 `spoken_highlights_keep_unicode_ranges_and_relative_times` |
| 动画相位 | 进入/退出关键帧与源模板差 ≤ 1 帧 | 目前只有锚点和关键帧单元测试，未完成逐帧对照 |
| 画面安全区 | 字幕不越界且不覆盖主体 | 当前 `layout::arrange` 有静态避让，仍需三画幅抽帧验证 |

## 仍需补证的部分

1. 本次审计没有拿到 119 套模板的完整原始帧级参考，因此不能宣称所有模板已达到开拍逐帧一致。
2. 字体度量、发光/描边、动态字效和本地包行度量会影响视觉位置。基础中心换算已验证，专用包偏移应通过实际工程快照和抽帧回归确认。
3. `showWordList` 缺失、空数组或句子字段缺失时同样会回退静态文本。后续应在完整工程样本中统计回退率，并把异常素材列入模板覆盖矩阵。

## 本次测试文件

- `src/crates/concat-import/src/kaipai/text/tests.rs`
- 新增测试：`mismatched_show_word_list_falls_back_to_static_caption`
- 新增测试：`relative_center_is_converted_from_top_left_normalized_coordinates_on_three_aspects`
- 新增测试：`visible_type_nine_child_suppresses_covered_type_four_parent`
