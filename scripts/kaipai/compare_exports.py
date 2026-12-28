#!/usr/bin/env python3
"""Compare two rendered videos frame by frame without storing every frame."""

from __future__ import annotations

import argparse
import json
import math
import subprocess
from pathlib import Path
from statistics import mean, median

import numpy as np
from PIL import Image, ImageDraw


def probe(path: Path, ffprobe: Path) -> dict:
    command = [
        str(ffprobe),
        "-v",
        "error",
        "-show_entries",
        "format=duration,size:stream=index,codec_name,codec_type,width,height,r_frame_rate,nb_frames",
        "-of",
        "json",
        str(path),
    ]
    return json.loads(subprocess.check_output(command, text=True))


def frames(path: Path, ffmpeg: Path, width: int, height: int):
    command = [
        str(ffmpeg),
        "-hide_banner",
        "-loglevel",
        "error",
        "-i",
        str(path),
        "-map",
        "0:v:0",
        "-vsync",
        "0",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-",
    ]
    process = subprocess.Popen(command, stdout=subprocess.PIPE)
    assert process.stdout is not None
    size = width * height * 3
    try:
        while True:
            data = process.stdout.read(size)
            if len(data) != size:
                break
            yield np.frombuffer(data, dtype=np.uint8).reshape((height, width, 3))
    finally:
        process.stdout.close()
        process.wait()


def sample_frame(path: Path, ffmpeg: Path, seconds: float, width: int, height: int) -> np.ndarray:
    command = [
        str(ffmpeg),
        "-hide_banner",
        "-loglevel",
        "error",
        "-ss",
        f"{seconds:.6f}",
        "-i",
        str(path),
        "-frames:v",
        "1",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-",
    ]
    data = subprocess.check_output(command)
    expected = width * height * 3
    if len(data) != expected:
        raise RuntimeError(f"{path}: expected {expected} bytes, got {len(data)}")
    return np.frombuffer(data, dtype=np.uint8).reshape((height, width, 3))


def metrics(left: np.ndarray, right: np.ndarray) -> dict:
    diff = left.astype(np.float32) - right.astype(np.float32)
    absolute = np.abs(diff)
    mae = float(absolute.mean())
    rmse = float(np.sqrt(np.mean(diff * diff)))
    psnr = float("inf") if rmse == 0 else 20 * math.log10(255.0 / rmse)
    pixel_diff = np.any(absolute > 0, axis=2)
    threshold_diff = np.any(absolute > 16, axis=2)
    ys, xs = np.where(threshold_diff)
    bbox = None if len(xs) == 0 else [int(xs.min()), int(ys.min()), int(xs.max()), int(ys.max())]
    return {
        "mae": mae,
        "rmse": rmse,
        "psnrDb": psnr,
        "differentPixels": int(pixel_diff.sum()),
        "pixelsOver16": int(threshold_diff.sum()),
        "differentPixelRatio": float(pixel_diff.mean()),
        "bboxOver16": bbox,
    }


def contact_sheet(samples: list[tuple[float, np.ndarray, np.ndarray]], output: Path) -> None:
    thumbs: list[Image.Image] = []
    labels: list[str] = []
    for seconds, kaipai, concat in samples:
        for label, frame in (("Kaipai", kaipai), ("Concat", concat)):
            image = Image.fromarray(frame).resize((480, 270), Image.Resampling.LANCZOS)
            canvas = Image.new("RGB", (480, 300), "#101114")
            canvas.paste(image, (0, 30))
            ImageDraw.Draw(canvas).text((8, 8), f"{seconds:.2f}s {label}", fill="white")
            thumbs.append(canvas)
    sheet = Image.new("RGB", (960, 300 * ((len(thumbs) + 1) // 2)), "#101114")
    for index, image in enumerate(thumbs):
        sheet.paste(image, ((index % 2) * 480, (index // 2) * 300))
    sheet.save(output, quality=92)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--kaipai", type=Path, required=True)
    parser.add_argument("--concat", type=Path, required=True)
    parser.add_argument("--ffmpeg", type=Path, required=True)
    parser.add_argument("--ffprobe", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--contact-sheet", type=Path, required=True)
    parser.add_argument("--samples", type=float, nargs="+", default=[0, 5, 10, 20, 40, 60])
    args = parser.parse_args()

    kaipai_probe = probe(args.kaipai, args.ffprobe)
    concat_probe = probe(args.concat, args.ffprobe)
    width = int(next(s for s in kaipai_probe["streams"] if s["codec_type"] == "video")["width"])
    height = int(next(s for s in kaipai_probe["streams"] if s["codec_type"] == "video")["height"])
    concat_video = next(s for s in concat_probe["streams"] if s["codec_type"] == "video")
    if (width, height) != (int(concat_video["width"]), int(concat_video["height"])):
        raise RuntimeError("video dimensions differ")

    sampled = []
    for seconds in args.samples:
        left = sample_frame(args.kaipai, args.ffmpeg, seconds, width, height)
        right = sample_frame(args.concat, args.ffmpeg, seconds, width, height)
        sampled.append({"timeSeconds": seconds, **metrics(left, right)})

    # Search for a cover-first-frame offset before the expensive full pass.
    # Sampling selected timestamps avoids retaining hundreds of 6 MB frames.
    offset_candidates = []
    offset_sample_times = [0.0, 1.0, 2.0, 5.0, 10.0, 20.0]
    concat_samples = {
        seconds: sample_frame(args.concat, args.ffmpeg, seconds, width, height)
        for seconds in offset_sample_times
    }
    for offset in range(4):
        values = []
        for seconds in offset_sample_times:
            left = sample_frame(args.kaipai, args.ffmpeg, seconds + offset / 30.0, width, height)
            values.append(metrics(left, concat_samples[seconds])["mae"])
        offset_candidates.append({"kaipaiFrameOffset": offset, "sampleMae": float(mean(values))})
    best_offset = min(offset_candidates, key=lambda item: item["sampleMae"])["kaipaiFrameOffset"]

    kaipai_iter = frames(args.kaipai, args.ffmpeg, width, height)
    concat_iter = frames(args.concat, args.ffmpeg, width, height)
    kaipai_buffer = []
    for _ in range(best_offset):
        try:
            kaipai_buffer.append(next(kaipai_iter))
        except StopIteration:
            break
    full = []
    count = 0
    for concat_frame in concat_iter:
        try:
            kaipai_frame = next(kaipai_iter)
        except StopIteration:
            break
        item = metrics(kaipai_frame, concat_frame)
        full.append(item)
        count += 1
    # The first-frame search consumes the offset frames. Report the actual compared pair count.
    mae_values = [item["mae"] for item in full]
    rmse_values = [item["rmse"] for item in full]
    ratio_values = [item["differentPixelRatio"] for item in full]
    result = {
        "source": str(args.kaipai),
        "reference": str(args.concat),
        "alignment": {
            "kaipaiFrameOffset": best_offset,
            "candidates": offset_candidates,
            "comparedFrames": count,
            "timeBase": "30 fps, frame index alignment after dropping the selected Kaipai prefix",
        },
        "probe": {"kaipai": kaipai_probe, "concat": concat_probe},
        "sampledFrames": sampled,
        "fullFrameMetrics": {
            "maeMean": float(mean(mae_values)),
            "maeMedian": float(median(mae_values)),
            "maeP95": float(np.percentile(mae_values, 95)),
            "rmseMean": float(mean(rmse_values)),
            "rmseP95": float(np.percentile(rmse_values, 95)),
            "differentPixelRatioMean": float(mean(ratio_values)),
            "differentPixelRatioP95": float(np.percentile(ratio_values, 95)),
            "framesWithMaeOver16": int(sum(value > 16 for value in mae_values)),
            "framesWithMaeOver32": int(sum(value > 32 for value in mae_values)),
        },
        "method": "RGB24 streaming comparison of every decoded video frame. No chroma resampling compensation, OCR, or perceptual alignment was applied.",
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2), encoding="utf-8")

    contact_samples = []
    for seconds in args.samples:
        contact_samples.append(
            (
                seconds,
                sample_frame(args.kaipai, args.ffmpeg, seconds, width, height),
                sample_frame(args.concat, args.ffmpeg, seconds, width, height),
            )
        )
    args.contact_sheet.parent.mkdir(parents=True, exist_ok=True)
    contact_sheet(contact_samples, args.contact_sheet)
    print(json.dumps(result["alignment"] | {"fullFrameMetrics": result["fullFrameMetrics"]}, ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
