# 桌面剪辑手动测试记录

对应二次开发版 `6f1f7483` 的 Windows quick 构建。全工作区测试列出的 37 个忽略项中，前一轮已单跑 6 项。本轮对剩余 31 项逐个核对，执行 20 项，11 项缺少条件。保留忽略标记，避免默认测试依赖本机素材、硬件和模型。

## 如何复测

在 `src` 下按包和目标选择用例，单任务编译、串行运行。例如设置环境变量 `CONCAT_PLAY_FOOTAGE` 指向带视频的本机素材，再执行下列命令。

```sh
cargo test -j 1 --profile quick -p concat-host --features gpu --test playback_feel -- --ignored --exact playback_feel --nocapture --test-threads=1
```

库内用例将 `--test playback_feel` 换成 `--lib`，按目标包调整特性开关、包名和 `--exact` 后的完整名称。本次直接复用了同一构建的测试程序，传入相同的测试参数。检查退出码、恰好一个测试成功和实际输出。缺输入直接返回、过滤掉全部用例或回退到其他设备时，不能据此确认目标路径通过。

- 导入用 `CONCAT_IMPORT_FOOTAGE` 指定逗号分隔的文件。解码和混编导出用 `CONCAT_SPEED_SOURCES` 指向包含 H.264、HEVC、AV1 和带透明通道 VP9 的目录。
- 拖动和切分分别用 `CONCAT_SCRUB_FOOTAGE` 和 `CONCAT_SPLIT_PROBE` 指向同一视频。切分点由 `CONCAT_SPLIT_AT` 指定。音频跳转使用 `CONCAT_AUDIO_PROBE`，文件要覆盖最远采样点。
- 英语词错率使用 `CONCAT_WER_AUDIO`、`CONCAT_WER_REFERENCE` 和 `CONCAT_WER_MODELS`。中文转写使用 `CONCAT_CAPTION_FILE`、`CONCAT_CAPTION_MODEL` 和 `CONCAT_CAPTION_LANGUAGE`。不要提交本地素材或模型。

## 有实际输出的 20 项

部分用例用于测量或生成样例，不带性能门槛。部分运行时间与另一个 CPU 核组上的编译重叠，以下数字只记录当次观测，不用于判定两个版本谁更快。

- 8 秒播放显示 240 帧，丢帧和迟到均为 0。2,000 条字幕下单步拖动 7.91 ms。
- 反向精确寻帧 18 帧/秒，偏移为 0。反向近似模式 57 帧/秒，但偏移中位数 78 帧，最大 150 帧。检查停止后落帧时应使用精确模式，近似模式不能证明剪口定位正确。
- 300 帧 H.264 和 1,800 帧 HEVC 导出分别耗时 2.78 秒和 20.03 秒。两次均使用 Intel QSV。FFmpeg 请求 NVENC API 13.1，本机驱动提供 13.0，因此未覆盖 NVENC 成功路径。
- 本地合成的英文语音在 Whisper Small 下词错率 2.4%，只用于检查管线。中文测试确认 SenseVoice Small INT8 有带时间的输出，未做人工准确率评分。

| 包 | 用例及源码 | 范围或缺少的条件 |
| --- | --- | --- |
| concat-corpus | [`golden::synth::measure`](../src/crates/concat-corpus/src/golden/synth.rs) | 色差和边界测量 |
| concat-corpus | [`golden::tests::a_sample_page`](../src/crates/concat-corpus/src/golden/tests.rs) | 生成可视样例页 |
| concat-export | [`tests::export_speed`](../src/crates/concat-export/src/lib.rs) | 1080p 300 帧导出 |
| concat-footage | [`moments::tests::an_hour_of_talking`](../src/crates/concat-footage/src/moments.rs) | 长语音摘要性能 |
| concat-host | [`cards::tests::draw_every_card`](../src/crates/concat-host/src/cards.rs) | GPU 绘制 134 个卡片文件 |
| concat-host | [`playback::tests::split_timing`](../src/crates/concat-host/src/playback.rs) | 66 秒视频在第 21 秒切分 |
| concat-host | [`edit_scale`](../src/crates/concat-host/tests/edit_scale.rs) | 100、500、2000 条字幕 |
| concat-host | [`an_ordinary_project_exports_at_speed`](../src/crates/concat-host/tests/export_speed.rs) | 1,800 帧混编输出 QSV HEVC |
| concat-host | [`each_source_decodes_at_speed`](../src/crates/concat-host/tests/export_speed.rs) | 四种视频编码各两次、每次 300 帧 |
| concat-host | [`import_speed`](../src/crates/concat-host/tests/import_speed.rs) | 视频探测、缩略图、波形和胶片条 |
| concat-host | [`playback_feel`](../src/crates/concat-host/tests/playback_feel.rs) | 960×540 单层播放，8 秒 |
| concat-media | [`pool::tests::scrub_feel`](../src/crates/concat-media/src/pool.rs) | 拖动速度、精确与近似帧 |
| concat-media | [`samples::probe::audio_seek_and_decode_timing`](../src/crates/concat-media/src/samples.rs) | 0、480、1100 秒音频跳转 |
| concat-speech | [`beats::tests::three_minutes`](../src/crates/concat-speech/src/beats.rs) | 3 分钟节拍分析 |
| concat-speech | [`isolate::probe::isolate_a_file_by_hand`](../src/crates/concat-speech/src/isolate.rs) | 内置 DeepFilterNet 分离 |
| concat-speech | [`transcribe::accuracy::word_error_rate`](../src/crates/concat-speech/src/transcribe.rs) | Whisper Small 英语 WER，合成测试文稿 |
| concat-speech | [`transcribe::real_audio::transcribes_a_file_with_the_installed_model`](../src/crates/concat-speech/src/transcribe.rs) | Whisper Small 读取本机生成的英文 WAV |
| concat-speech | [`transcribe::tests::captions_of_a_file`](../src/crates/concat-speech/src/transcribe.rs) | SenseVoice Small INT8 处理开拍介绍音轨 |
| concat-stretch | [`tests::speed_of_the_stretch`](../src/crates/concat-stretch/src/tests.rs) | 立体声 0.5×、2× |
| concat-vision | [`stabilize::track::tests::time_a_frame_at_the_analysis_size`](../src/crates/concat-vision/src/stabilize/track.rs) | 480×270 稳定跟踪计时 |

## 缺少条件的 11 项

| 包 | 用例及源码 | 范围或缺少的条件 |
| --- | --- | --- |
| concat-host | [`capcut::tests::the_drafts_on_this_machine_import`](../src/crates/concat-host/src/capcut.rs) | 缺少本机 CapCut 真实草稿 |
| concat-host | [`enhance::tests::enhance_stage_timing`](../src/crates/concat-host/src/enhance.rs) | 缺少 Real-ESRGAN x4v3 权重 |
| concat-media | [`decode::tests::mediacodec_decodes_a_real_file_as_the_cpu_does`](../src/crates/concat-media/src/decode.rs) | 需要 Android MediaCodec 及设备样本 |
| concat-render | [`upscale::tests::upscale_speed`](../src/crates/concat-render/src/upscale.rs) | 缺少 Real-ESRGAN x4v3 权重 |
| concat-speech | [`kokoro::en::tests::the_real_dictionaries_read_a_paragraph`](../src/crates/concat-speech/src/kokoro/en.rs) | 缺少 Kokoro 英文字典 |
| concat-speech | [`kokoro::tests::every_language_reads_a_sentence`](../src/crates/concat-speech/src/kokoro/mod.rs) | 缺少 Kokoro 多语言包 |
| concat-speech | [`kokoro::tests::heard_words_are_timed_as_they_were_read`](../src/crates/concat-speech/src/kokoro/mod.rs) | 缺少 Kokoro 模型与语音资源 |
| concat-speech | [`kokoro::tests::networks_timed`](../src/crates/concat-speech/src/kokoro/mod.rs) | 缺少 Kokoro 比较网络 |
| concat-speech | [`parakeet::tests::parakeet_hears_english`](../src/crates/concat-speech/src/parakeet.rs) | 缺少 Parakeet 英文模型 |
| concat-speech | [`pocket::tests::a_read_comes_out_as_speech`](../src/crates/concat-speech/src/pocket.rs) | 缺少 Pocket TTS 模型和参考音色包 |
| concat-speech | [`vocals::tests::separate_a_file_by_hand`](../src/crates/concat-speech/src/vocals.rs) | 缺少 Spleeter 人声与伴奏网络 |
