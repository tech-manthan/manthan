#!/usr/bin/env bash
# Builds the samples that need outside programs; the rest come from the Rust generator
# (`MANTHAN_MEDIA_WRITE_SAMPLES=1 cargo test -p manthan-media --test samples`). Every sample
# is our own content: text written here, test patterns and a sentence spoken by macOS `say`.
#
# Needs: ffmpeg, macOS `say`, and Python with xlwt (BSD) for the .xls file, e.g.
#   python3 -m pip install --target /tmp/xlwt xlwt && PYTHONPATH=/tmp/xlwt ./make-samples.sh
# Keep every file in kilobytes.
set -euo pipefail
cd "$(dirname "$0")"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

python3 - <<'PY'
import datetime, xlwt
book = xlwt.Workbook()
sheet = book.add_sheet("Crops")
date = xlwt.easyxf(num_format_str="YYYY-MM-DD")
rows = [("Tomatoes", 42, datetime.date(2026, 4, 1), True),
        ("Beans", 17, datetime.date(2026, 5, 10), False),
        ("Peas", 8.5, datetime.date(2026, 3, 20), True)]
for c, name in enumerate(["crop", "kg", "planted", "organic"]):
    sheet.write(0, c, name)
for r, (crop, kg, planted, organic) in enumerate(rows, start=1):
    sheet.write(r, 0, crop)
    sheet.write(r, 1, kg)
    sheet.write(r, 2, planted, date)
    sheet.write(r, 3, organic)
book.save("table.xls")
PY

say -o "$work/speech.aiff" "The media pipeline reads this sentence aloud."
ffmpeg -nostdin -hide_banner -loglevel error -y -i "$work/speech.aiff" -ac 1 -ar 16000 \
  -c:a libmp3lame -b:a 24k -map_metadata -1 speech.mp3
ffmpeg -nostdin -hide_banner -loglevel error -y -f lavfi -i testsrc=size=160x120:rate=10 \
  -i "$work/speech.aiff" -t 3 -c:v mpeg4 -q:v 12 -c:a aac -b:a 24k -ac 1 -shortest \
  -map_metadata -1 clip.mp4
ls -l table.xls speech.mp3 clip.mp4
