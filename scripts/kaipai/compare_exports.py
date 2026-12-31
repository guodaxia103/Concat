#!/usr/bin/env python3
"""Compare two rendered videos frame by frame without storing every frame."""

from __future__ import annotations

import argparse
import json
import math
import subprocess
from itertools import zip_longest
from pathlib import Path
from array import array

import numpy as np
from PIL import Image, ImageDraw


def probe(path: Path, ffprobe: Path) -> dict:
    command = [
        str(ffprobe),
        "-v",
        "error",
        "-show_entries",
        "format=duration,size:stream=index,codec_name,codec_type,width,height,r_frame_rate,nb_frames,start_time,duration,time_base",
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
        "-fps_mode",
        "passthrough",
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
            if not data:
                break
            if len(data) != size:
                raise RuntimeError(f"{path}: incomplete frame")
            yield np.frombuffer(data, dtype=np.uint8).reshape((height, width, 3))
    finally:
        process.stdout.close()
        status = process.wait()
    if status:
        raise subprocess.CalledProcessError(status, command)


def timestamps(path, ffprobe):
    command = [str(ffprobe), "-v", "error", "-select_streams", "v:0", "-show_entries",
               "frame=best_effort_timestamp_time", "-of", "csv=p=0", str(path)]
    pts = array("d")
    with subprocess.Popen(command, stdout=subprocess.PIPE, text=True) as proc:
        for line in proc.stdout:
            if line.strip():
                pts.append(float(line.partition(",")[0]))
        if proc.wait():
            raise RuntimeError(f"{path}: cannot read frame times")
    if not pts or any(b <= a for a, b in zip(pts, pts[1:])):
        raise ValueError(f"{path}: missing or unordered presentation timestamps")
    return pts


def audio_metrics(paths, probes, ffmpeg):
    tracks = [[s for s in p["streams"] if s["codec_type"] == "audio"] for p in probes]
    if not any(tracks):
        return []
    result = []
    for i, pair in enumerate(zip_longest(*tracks)):
        if None in pair:
            result.append({"missingTrack": i})
            continue
        # Compare the actual decoded samples. Container duration alone misses a muted tail.
        def blocks(path):
            cmd = [str(ffmpeg), "-v", "error", "-i", str(path), "-map", f"0:a:{i}",
                   "-ac", "1", "-ar", "16000", "-f", "f32le", "-"]
            with subprocess.Popen(cmd, stdout=subprocess.PIPE) as proc:
                while data := proc.stdout.read(6400):
                    yield np.frombuffer(data, dtype="<f4")
                if proc.wait():
                    raise RuntimeError(f"{path}: cannot decode audio")
        error = 0.
        delta = 0
        for a, b in zip_longest(*map(blocks, paths), fillvalue=np.empty(0)):
            delta += len(a) - len(b)
            n = min(len(a), len(b))
            if n:
                error = max(error, float(np.mean(np.abs(a[:n] - b[:n]))))
        result.append({"startDelta": float(pair[0].get("start_time", 0)) - float(pair[1].get("start_time", 0)),
                       "lengthDelta": delta / 16000, "maxBlockMae": error})
    return result


def metrics(left: np.ndarray, right: np.ndarray) -> dict:
    # Keep scratch space proportional to row width, including all-pixel changes.
    total = squared = changed = over = 0
    rows, columns = left.shape[:2]
    hit_x, hit_y = np.zeros(columns, bool), np.zeros(rows, bool)
    for y in range(0, rows, 64):
        block = slice(y, y + 64)
        diff = np.subtract(left[block], right[block], dtype=np.int16)
        np.abs(diff, out=diff)
        total += int(diff.sum())
        squared += int(np.square(diff, dtype=np.int32).sum(dtype=np.int64))
        maximum = diff.max(axis=2)
        changed += np.count_nonzero(maximum)
        mask = maximum > 16
        over += np.count_nonzero(mask)
        hit_x |= mask.any(axis=0)
        hit_y[block] = mask.any(axis=1)
    mae, rmse = total / left.size, math.sqrt(squared / left.size)
    psnr = None if rmse == 0 else 20 * math.log10(255.0 / rmse)
    bbox = None
    if over:
        xs, ys = np.flatnonzero(hit_x), np.flatnonzero(hit_y)
        bbox = [int(xs[0]), int(ys[0]), int(xs[-1]), int(ys[-1])]
    return {
        "mae": mae,
        "rmse": rmse,
        "psnrDb": psnr,
        "differentPixels": int(changed),
        "pixelsOver16": int(over),
        "differentPixelRatio": float(changed / (rows * columns)),
        "bboxOver16": bbox,
    }


def contact_row(sheet, row, seconds, left, right):
    draw = ImageDraw.Draw(sheet)
    for x, label, frame in ((0, "Kaipai", left), (480, "Concat", right)):
        thumb = Image.fromarray(frame).resize((480, 270), Image.Resampling.LANCZOS)
        sheet.paste(thumb, (x, row * 300 + 30))
        draw.text((x + 8, row * 300 + 8), f"{seconds:.2f}s {label}", fill="white")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--kaipai", type=Path, required=True)
    parser.add_argument("--concat", type=Path, required=True)
    parser.add_argument("--ffmpeg", type=Path, required=True)
    parser.add_argument("--ffprobe", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--contact-sheet", type=Path, required=True)
    parser.add_argument("--samples", type=float, nargs="+", default=[0, 5, 10, 20, 40, 60])
    parser.add_argument("--strict", action="store_true", help="fail on any unmatched frame, timing or threshold violation")
    parser.add_argument("--max-mae", type=float, default=0, help="worst frame, RGB units")
    parser.add_argument("--max-audio-mae", type=float, default=0, help="worst 100 ms mono block, full scale")
    parser.add_argument("--time-tolerance-ms", type=float, default=0)
    parser.add_argument("--offset-frames", type=int, default=0, help="diagnostic only; positive skips source, negative skips reference")
    parser.add_argument("--region", nargs=7, type=float, action="append", default=[],
                        metavar=("X", "Y", "W", "H", "FROM_SEC", "TO_SEC", "MAX_MAE"))
    args = parser.parse_args()
    if args.strict and args.offset_frames:
        parser.error("strict checks cannot discard leading frames")
    if any(not math.isfinite(v) or v < 0 for v in (args.max_mae, args.max_audio_mae, args.time_tolerance_ms)):
        parser.error("thresholds must be finite and nonnegative")
    paths = (args.kaipai, args.concat)
    probes = [probe(path, args.ffprobe) for path in paths]
    videos = [next(s for s in p["streams"] if s["codec_type"] == "video") for p in probes]
    width, height = videos[0]["width"], videos[0]["height"]
    if (width, height) != (videos[1]["width"], videos[1]["height"]):
        raise RuntimeError("video dimensions differ")
    for x, y, w, h, start, end, limit in args.region:
        if not (all(v.is_integer() for v in (x, y, w, h)) and 0 <= x < x+w <= width
                and 0 <= y < y+h <= height and 0 <= start < end and 0 <= limit < math.inf):
            parser.error("invalid pixel region, interval, or limit")

    pts = [timestamps(path, args.ffprobe) for path in paths]
    skip = (max(args.offset_frames, 0), max(-args.offset_frames, 0))
    streams = [frames(path, args.ffmpeg, width, height) for path in paths]
    for stream, n in zip(streams, skip):
        for _ in range(n):
            next(stream)
    count = min(len(t) - n for t, n in zip(pts, skip))
    if count <= 0:
        raise ValueError("no comparable frames")
    targets = {min(range(count), key=lambda i: abs(pts[1][i+skip[1]] - pts[1][skip[1]] - t))
               for t in args.samples}
    sampled = []
    sheet = Image.new("RGB", (960, 300 * len(targets)), "#101114")
    mae_values, rmse_values, ratio_values = (np.empty(count) for _ in range(3))
    regions = [{"bounds": r, "worstMae": None} for r in args.region]
    errors = []
    worst_pts = 0.
    decoded = list(skip)
    for i, (left, right) in enumerate(zip_longest(*streams)):
        decoded[0] += left is not None
        decoded[1] += right is not None
        if left is None or right is None:
            continue
        a, b = pts[0][i+skip[0]], pts[1][i+skip[1]]
        worst_pts = max(worst_pts, abs(a - b))
        item = metrics(left, right)
        mae_values[i], rmse_values[i], ratio_values[i] = item["mae"], item["rmse"], item["differentPixelRatio"]
        if i in targets:
            sampled.append({"timeSeconds": b, "sourceSeconds": a, **item})
            contact_row(sheet, len(sampled) - 1, b, left, right)
        for region in regions:
            x, y, w, h, start, end, limit = region["bounds"]
            if start <= b < end:
                roi = (slice(int(y), int(y+h)), slice(int(x), int(x+w)))
                value = metrics(left[roi], right[roi])["mae"]
                if region["worstMae"] is None or value > region["worstMae"]:
                    region.update(worstMae=value, frame=i, seconds=b)
    if decoded != list(map(len, pts)):
        raise RuntimeError("decoded frame counts disagree with presentation timestamps")
    tails = [n - head - count for n, head in zip(decoded, skip)]
    audio = audio_metrics(paths, probes, args.ffmpeg)
    tolerance = args.time_tolerance_ms / 1000
    if any(tails) or any(skip):
        errors.append("unpaired frames")
    if worst_pts > tolerance:
        errors.append("video timestamps")
    if all("duration" in v for v in videos) and abs(float(videos[0]["duration"]) - float(videos[1]["duration"])) > tolerance:
        errors.append("video duration")
    if any("missingTrack" in t or abs(t["lengthDelta"]) > tolerance or abs(t["startDelta"]) > tolerance
           or t["maxBlockMae"] > args.max_audio_mae for t in audio):
        errors.append("audio")
    for i, r in enumerate(regions):
        if r["worstMae"] is None or r["worstMae"] > r["bounds"][-1]:
            errors.append(f"region {i}")
    if float(mae_values.max()) > args.max_mae:
        errors.append("frame MAE")
    result = {
        "acceptance": {"strict": args.strict, "passed": not errors if args.strict else None,
                       "failures": errors if args.strict else [], "maxMae": args.max_mae,
                       "maxAudioMae": args.max_audio_mae, "toleranceSeconds": tolerance},
        "audio": audio, "regions": regions,
        "source": str(args.kaipai),
        "reference": str(args.concat),
        "alignment": {
            "kaipaiFrameOffset": args.offset_frames, "decoded": decoded,
            "unpairedHead": skip, "unpairedTail": tails, "comparedFrames": count,
            "rawStartDelta": pts[0][0] - pts[1][0], "maxPairedPtsDelta": worst_pts,
            "timeBase": "decoded presentation timestamps in seconds",
        },
        "probe": {"kaipai": probes[0], "concat": probes[1]},
        "sampledFrames": sampled,
        "fullFrameMetrics": {
            "maeMax": float(mae_values.max()), "worstFrame": int(mae_values.argmax()),
            "maeMean": float(np.mean(mae_values)),
            "maeMedian": float(np.median(mae_values)),
            "maeP95": float(np.percentile(mae_values, 95)),
            "rmseMean": float(np.mean(rmse_values)),
            "rmseP95": float(np.percentile(rmse_values, 95)),
            "differentPixelRatioMean": float(np.mean(ratio_values)),
            "differentPixelRatioP95": float(np.percentile(ratio_values, 95)),
            "framesWithMaeOver16": int(sum(value > 16 for value in mae_values)),
            "framesWithMaeOver32": int(sum(value > 32 for value in mae_values)),
        },
        "method": "RGB24 streaming comparison of every decoded video frame. No chroma resampling compensation, OCR, or perceptual alignment was applied.",
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2), encoding="utf-8")

    args.contact_sheet.parent.mkdir(parents=True, exist_ok=True)
    sheet.save(args.contact_sheet, quality=92)
    print(json.dumps(result["alignment"] | {"fullFrameMetrics": result["fullFrameMetrics"]}, ensure_ascii=False, indent=2))
    return int(args.strict and bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())
