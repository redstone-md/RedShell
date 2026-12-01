#!/usr/bin/env bash
# Regenerates every app icon raster from the SVG sources in assets/icon/.
#
#   redshell.svg        master artwork on the macOS grid (824px tile on a 1024px canvas)
#   redshell-small.svg  simplified artwork used for 16, 24 and 32px
#
# Outputs (committed):
#   assets/icon/png/redshell-<N>.png  Windows/Linux sizes, cropped to the tile so it fills
#                                     the canvas like neighbouring icons do
#   assets/icon/redshell.ico          Windows exe icon (16-256)
#   assets/icon/redshell.icns         macOS icon, keeps the macOS padding and shadow
#
# Requires: rsvg-convert (librsvg2-bin), magick (ImageMagick 7), png2icns (icnsutils).
set -euo pipefail

cd "$(dirname "$0")/../assets/icon"

# Windows/Linux crop: the 824px tile plus a 60px margin that holds the drop shadow.
crop_origin=40
crop_size=944

render_tile() { # size output
  local size=$1 out=$2
  if [ "$size" -le 32 ]; then
    rsvg-convert -w "$size" -h "$size" redshell-small.svg -o "$out"
  else
    local scale offset
    scale=$(awk -v s="$size" -v c="$crop_size" 'BEGIN { printf "%.6f", s / c }')
    offset=$(awk -v o="$crop_origin" -v k="$scale" 'BEGIN { printf "%.6f", -o * k }')
    rsvg-convert --zoom "$scale" --left="$offset" --top="$offset" \
      --page-width "$size" --page-height "$size" redshell.svg -o "$out"
  fi
}

mkdir -p png
for size in 16 24 32 48 64 128 256 512 1024; do
  render_tile "$size" "png/redshell-$size.png"
done

magick png/redshell-{16,24,32,48,64,256}.png redshell.ico

icns_dir=$(mktemp -d)
trap 'rm -rf "$icns_dir"' EXIT
for size in 16 32 48 128 256 512 1024; do
  rsvg-convert -w "$size" -h "$size" redshell.svg -o "$icns_dir/$size.png"
done
png2icns redshell.icns "$icns_dir"/{16,32,48,128,256,512,1024}.png >/dev/null
