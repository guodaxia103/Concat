# SenseVoice 未来升级方案

## 1. 当前决策

Concat 当前继续使用原生 `whisper.cpp` / `whisper-rs` 作为默认字幕识别器。

SenseVoice 暂不接入产品主流程。本文件记录已经完成的独立测试、未来可选接入路径和验收标准，后续有明确需求时再按本文实施。

本方案不替换 Whisper，不改动当前字幕时间线模型，不把 SenseVoice 的运行时依赖加入默认桌面安装包。

## 2. 本次独立测试范围

- 音频：`kaipai-intro.wav`
- 时长：66.060812 秒
- 格式：16 kHz、单声道 PCM
- 参考文本：开拍工程 `captionItem.sentences` 中 `type=0` 的 36 个语音句段
- 参考字符数：247
- 平台：Windows，CPU，4 线程
- 测试方式：两个模型分别独立进程冷启动，重复推理后取结果
- 产品源码：未修改

测试产物保存在 `.concat-local/asr-benchmark/`，包括原始 JSON、脚本和对比报告。

## 3. 测试结果

| 指标 | SenseVoiceSmall INT8 ONNX | Concat 原生 whisper.cpp `ggml-small.bin` |
|---|---:|---:|
| 模型文件 | 239,233,841 B | 487,601,967 B |
| 模型加载 | 0.940 s | 0.328–0.462 s |
| 冷启动推理 | 2.786 s | 16.381–16.853 s |
| 热推理 | 约 2.60 s | 约 15.45–29.13 s |
| 峰值 RSS | 553.3 MB | 889.0 MB |
| 字符错误率 CER | **1.215%** | 2.024% |
| 字符准确率 | **98.785%** | 97.976% |
| 起点时间戳绝对误差中位数 | **60 ms** | 120 ms |
| 终点时间戳绝对误差中位数 | **60 ms** | 120 ms |
| 起点时间戳绝对误差 P90 | **147 ms** | 460 ms |
| 终点时间戳绝对误差 P90 | **180 ms** | 455 ms |

### 结果解释

在这份开拍中文口播视频和本机 CPU 条件下，SenseVoice 的字符准确率、速度、内存和时间戳表现更好。这个结果只代表当前素材和当前运行环境，不足以证明它在所有口音、噪声、多人说话和中英混合素材上都优于 Whisper。

Whisper 对比包含两种测试口径：

1. OpenAI Whisper Python/PyTorch 参考测试，用于模型级对比。
2. 与 Concat 同版本 `whisper.cpp` 编译的独立原生测试，用于接近产品实际运行链路的对比。

SenseVoice 测试使用的是独立的 `sherpa-onnx OfflineRecognizer`，不是 Concat 当前的原生依赖，也没有写入产品源码。

## 4. 未来接入目标

如果后续需要接入 SenseVoice，目标不是替换 Whisper，而是增加可选识别后端：

```text
Whisper.cpp  ← 默认字幕识别
SenseVoice  ← 可选中文快速识别
```

两个后端都转换成同一个中间格式，再复用 Concat 现有字幕时间线逻辑。

```text
识别后端
    ↓
concat.caption-track
    ↓
Word / Segment
    ↓
Heard / Cue
    ↓
PlaceCaptions
```

## 5. 推荐运行路线

### 5.1 首选路线

```text
SenseVoiceSmall INT8 ONNX
+ sherpa-onnx
+ Silero VAD
+ Concat caption-track 适配器
```

优点是模型小、CPU 推理快、无需 Python，适合桌面端可选模式。

需要补齐的部分包括：

- token 起点转 start/end 区间
- 英文 subword 合并
- 中文逐字或短语分组
- 标点合并
- 长视频 VAD 分段拼接
- 与片段裁剪、变速和时间线起点的映射
- 关键词高亮字段

### 5.2 高精度字幕路线

```text
FunASR SenseVoice
+ output_timestamp=True
+ sentence_info
+ FSMN-VAD
+ concat.caption-track 适配器
```

该路线依赖 Python 和 FunASR，适合研究、离线批处理和高精度字幕模式，不建议直接作为桌面编辑器默认依赖。

### 5.3 纯原生路线

```text
SenseVoice GGUF
+ llama.cpp
+ Concat 原生适配器
```

这条路线可以不依赖 Python，但长音频 VAD、词级时间戳和字幕对齐仍需要单独实现，暂不作为第一接入目标。

## 6. 标准中间格式

未来所有识别器都转换到 `concat.caption-track`，格式至少包含：

```json
{
  "schema": "concat.caption-track",
  "version": 1,
  "source": {
    "clipId": "clip-001",
    "language": "zh",
    "duration": 66.0608125
  },
  "timing": {
    "timebase": "seconds",
    "domain": "clip",
    "timelineStart": 0.0,
    "speed": 1.0
  },
  "segments": [
    {
      "id": "segment-0001",
      "start": 0.72,
      "end": 1.68,
      "text": "今天带大家体验开拍。",
      "words": [
        {
          "text": "今天",
          "start": 0.72,
          "end": 1.08,
          "confidence": null,
          "keyword": false
        }
      ]
    }
  ]
}
```

Concat 适配器负责把该格式转换成现有的 `Word`、`Segment`、`Heard` 和 `Cue`，不把模型专用字段带入核心文档模型。

## 7. 实施阶段

### P0 研究验证

- 保留 Whisper 作为默认模型
- 使用同一批中文口播素材比较 SenseVoice 和 Whisper
- 增加噪声、方言、中英混合、多人说话样本
- 统一计算 CER、时间戳误差、实时率和峰值 RSS

### P1 独立转换器

- 新增独立的 SenseVoice JSON 转 `concat.caption-track` 工具
- 不接入编辑器 UI
- 不修改原生 Whisper 流程
- 通过固定 JSON 样例做单元测试

### P2 可选识别后端

- 在字幕设置中增加可选识别器
- 默认仍为 Whisper
- SenseVoice 只在用户主动选择时下载和运行
- 两个后端共用同一套字幕断句和时间线生成逻辑

### P3 高精度字幕

- 增加 FunASR 或 CTC 强制对齐选项
- 修正字级时间戳、重叠和过短字幕段
- 对动态字幕逐字高亮做逐帧验收

## 8. 验收标准

未来接入前必须满足：

- 不影响 Whisper 默认字幕流程
- 同一素材导入后字幕文本无异常重复
- 字幕时间不早于片段起点且不超出片段终点
- 变速和裁剪后字幕仍跟随视频片段
- 中英文 token 不被错误拆散
- 中文逐字模式和短语模式都能正常显示
- 动态字幕关键词高亮不发生字符错位
- 长视频分段边界没有重复或丢字
- 桌面包不强制携带 Python 环境
- 失败时能回退到 Whisper

## 9. 暂不实施的内容

- 不替换 Concat 默认 Whisper
- 不把 SenseVoice 依赖加入当前 Cargo workspace
- 不把 sherpa-onnx 加入当前桌面包
- 不改动现有 `Word`、`Segment`、`Cue` 数据结构
- 不在没有多素材回归前改变默认模型

