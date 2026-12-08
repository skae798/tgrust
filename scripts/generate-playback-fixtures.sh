#!/usr/bin/env bash
# Optional fixture maintenance, never part of the build or an account workflow.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
output=${1:-"$root/data"}
mkdir -p -- "$output"
ffmpeg -v error -n -f lavfi -i testsrc2=size=320x180:rate=24:duration=4 \
    -f lavfi -i sine=frequency=440:sample_rate=48000:duration=4 \
    -c:v libopenh264 -b:v 180k -pix_fmt yuv420p -c:a aac -b:a 48k \
    -movflags +faststart -shortest "$output/demo-h264.mp4"
ffmpeg -v error -n -f lavfi -i sine=frequency=660:sample_rate=48000:duration=4 \
    -c:a aac -b:a 48k -movflags +faststart "$output/demo-aac.m4a"
# Keep encoded samples identical; only change the container display matrix.
ffmpeg -v error -n -display_rotation:v:0 90 -i "$output/demo-h264.mp4" \
    -c copy -movflags +faststart "$output/demo-rotated.mp4"
