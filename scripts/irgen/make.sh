#!/bin/zsh
# Makes the impulse responses of the Reverb's built-in convolution presets (IR · Wooden Room,
# Concert Hall, Stone Church, Steel Plate) again, as 32 kHz 16-bit FLAC in the folder given, which
# must exist and be empty: scripts/irgen/make.sh /some/empty/folder
#
# The spaces are set in main.rs. To put new ones into a preset, load each into a Reverb
# (`mms --send reverb-impulse <device> <file>`), save the preset (`preset <device> save <name>`),
# keep in its preset.xml only Mode, Mix, Pre-delay, Low Cut, High Cut, Width, Length and the
# sample, with a description, and put the .mmsd under presets/devices/audio/reverb/.
set -e
dir=${1:?the folder to make them in}
here=${0:A:h}
cd "$dir"
rustc -O -o irgen "$here/main.rs"
mkdir out
./irgen 48000 > /dev/null
for n in wooden-room concert-hall stone-church steel-plate; do
  ffmpeg -v error -y -f f32le -ar 48000 -ac 2 -i out/$n.f32 -ar 32000 -sample_fmt s16 -compression_level 12 $n.flac
  ffmpeg -v error -y -i $n.flac -f f32le -ac 2 out/$n-32000.f32
  echo "$n:"
  ./irgen analyze out/$n-32000.f32 32000
done
