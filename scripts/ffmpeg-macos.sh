#!/usr/bin/env bash
# Builds the ffmpeg and ffprobe that go into mms.app, for Apple Silicon:
#
#   scripts/ffmpeg-macos.sh
#
# Output: target/ffmpeg-macos/bin/ffmpeg and ffprobe, and target/ffmpeg-macos/licences, which has to go
# wherever they go. Nothing is built again until this script changes. Needs the Command Line Tools and
# Python 3.10 or later; the other build tools are fetched for the build alone. JOBS says how many
# compilers run at once.
#
# They are LGPL: no --enable-gpl (x264, x265) and no --enable-nonfree, so that they can go with an app
# from the App Store, and H.264 is written by the system's VideoToolbox. What the LGPL 2.1 asks of
# whoever hands them out, for FFmpeg and for LAME inside it:
#
#   - The licence's text and a notice that they are used go along: the licences folder, in the app.
#   - Their source is to be had from the same place: the release workflow puts the very archives below
#     with each release. This script is the rest of it ("the scripts used to control compilation").
#   - One may change them and use the changed ones: mms starts them as programs of their own, so anyone
#     can build others with this script, put them in mms.app/Contents/MacOS and sign the app again.
#
# dav1d is under the BSD licence, which asks for its text only.
set -euo pipefail

cd "$(dirname "$0")/.."
root="$PWD/target/ffmpeg-macos"
jobs="${JOBS:-$(sysctl -n hw.ncpu)}"

# The version Homebrew has: what mms decodes with either is the same to the sample.
ffmpeg=ffmpeg-9.0.2
lame=lame-4.0
# FFmpeg's own AV1 decoder only works where the chip decodes AV1, from the M3 on.
dav1d=dav1d-1.5.4

if [[ "$(uname -sm)" != "Darwin arm64" ]]; then
  echo "This builds on Apple Silicon only" >&2
  exit 1
fi

stamp="$(shasum -a 256 scripts/ffmpeg-macos.sh | cut -d' ' -f1)"
if [[ -x "$root/bin/ffmpeg" && -x "$root/bin/ffprobe" && "$(cat "$root/built" 2>/dev/null)" == "$stamp" ]]; then
  echo "target/ffmpeg-macos/bin is up to date"
  exit 0
fi

mkdir -p target/ffmpeg-macos/downloads
rm -rf target/ffmpeg-macos/{bin,built,licences,src,deps,tools}
mkdir -p "$root"/{bin,licences,src,deps,tools}

# Leaves an archive in downloads only once its checksum is right.
fetch() {
  local file="$root/downloads/$1" sha256="$2" url="$3"
  if [[ ! -f "$file" ]]; then
    curl -fsSL --retry 5 --proto '=https' --proto-redir '=https' -o "$file.part" "$url"
    if ! echo "$sha256  $file.part" | shasum -a 256 -c - >/dev/null; then
      echo "$url isn't what it was: wrong SHA-256" >&2
      exit 1
    fi
    mv "$file.part" "$file"
  fi
  echo "$sha256  $file" | shasum -a 256 -c - >/dev/null
}

fetch "$ffmpeg.tar.xz" 8c3850283eb25fa026482078a04051e0be17347b09ef81a0849bec15a96e002e "https://ffmpeg.org/releases/$ffmpeg.tar.xz"
fetch "$lame.tar.gz" 3df5124d5ad3a98312ffd7ba6a9b36230e4f8a3e66d3ce0f425e336c32d216eb "https://downloads.sourceforge.net/project/lame/lame/4.0/$lame.tar.gz"
fetch "$dav1d.tar.bz2" 2abfb0c89212e6e4733a54e0ae509ec00a5b845a6360946f918806e14aedb011 "https://code.videolan.org/videolan/dav1d/-/archive/1.5.4/$dav1d.tar.bz2"
for archive in "$ffmpeg.tar.xz" "$lame.tar.gz" "$dav1d.tar.bz2"; do
  tar -xf "$root/downloads/$archive" -C "$root/src"
done

# dav1d is built with meson, and FFmpeg finds it with pkg-config. Neither comes with the Command Line Tools.
python3 -c 'import sys; sys.exit(sys.version_info < (3, 10))' || { echo "Needs Python 3.10 or later" >&2; exit 1; }
python3 -m venv "$root/tools"
cat > "$root/tools/requirements.txt" <<'PINS'
meson==1.13.0 --hash=sha256:7a0a42fbad2c72b18cfb78c6149e2005a8c425081380f7c6efdfd724afa389e2
ninja==1.13.2 --hash=sha256:fd82e26c0706ad4ab88e5fdd26f3fab0a987a90f810160f6c322e752c6af298b
pkgconf==3.0.7.post0 --hash=sha256:47cbf6889d84297b9a4e1741ae016daa4e198f3ec8bab7ce74554cc50b77cce4
PINS
"$root/tools/bin/pip" install -q --disable-pip-version-check --only-binary :all: --require-hashes -r "$root/tools/requirements.txt"

# Nothing of Homebrew's is to be found, or it would be linked.
export PATH="$root/tools/bin:/usr/bin:/bin:/usr/sbin:/sbin"
export PKG_CONFIG_LIBDIR="$root/deps/lib/pkgconfig"
unset CPATH LIBRARY_PATH PKG_CONFIG_PATH CFLAGS LDFLAGS
# The oldest macOS that mms.app says it runs on.
export MACOSX_DEPLOYMENT_TARGET=11.0

(
  cd "$root/src/$dav1d"
  meson setup build --prefix "$root/deps" --libdir lib --buildtype release --default-library static -Denable_tools=false -Denable_tests=false
  ninja -C build -j "$jobs" install
)

(
  cd "$root/src/$lame"
  # It declares some old functions nowhere, which newer C refuses (https://sourceforge.net/p/lame/bugs/517/).
  ac_cv_prog_cc_c23=no CFLAGS="-O3 -Wno-implicit-function-declaration" ./configure --prefix="$root/deps" --disable-shared --enable-static --disable-frontend --disable-decoder --disable-dependency-tracking
  make -j "$jobs"
  make install
)

# All that FFmpeg reads itself, as one may import any file; of what it writes and filters only what mms
# asks for (src/ffmpeg.rs, src/render.rs, src/export.rs, src/media_cache.rs, src/audio_data.rs,
# src/demo.rs), with what FFmpeg puts between filters by itself. No network, and so no TLS.
(
  cd "$root/src/$ffmpeg"
  # Paths as seen from here: ffmpeg tells anyone what it was configured with.
  ./configure \
    --cc=/usr/bin/clang \
    --extra-cflags="-I../../deps/include" --extra-ldflags="-L../../deps/lib" \
    --pkg-config-flags=--static \
    --disable-autodetect --disable-network --disable-securetransport \
    --disable-doc --disable-debug --disable-ffplay --disable-shared --enable-static \
    --enable-videotoolbox --enable-audiotoolbox --enable-zlib --enable-bzlib \
    --enable-libmp3lame --enable-libdav1d \
    --disable-protocols --enable-protocol=file,fd,pipe \
    --disable-devices --enable-indev=lavfi \
    --disable-encoders --enable-encoder=h264_videotoolbox,prores_ks,rawvideo,aac,libmp3lame,flac,pcm_s16le,pcm_s24le,pcm_f32le \
    --disable-muxers --enable-muxer=mp4,mov,wav,mp3,flac,rawvideo,pcm_f32le \
    --disable-filters --enable-filter=scale,fps,trim,atrim,setpts,asetpts,concat,minterpolate,testsrc2,aresample,format,aformat,null,anull,split,asplit
  make -j "$jobs" ffmpeg ffprobe
  # As the build leaves them they are stripped already; the linker signs them ad hoc.
  cp ffmpeg ffprobe "$root/bin/"
)

licence="$("$root/bin/ffmpeg" -v error -L)"
if [[ "$licence" != *"Lesser General Public"* ]]; then
  echo "This isn't an LGPL build:" "$licence" >&2
  exit 1
fi
for program in ffmpeg ffprobe; do
  if otool -L "$root/bin/$program" | tail -n +2 | grep -vE '^[[:space:]]+(/usr/lib/|/System/Library/Frameworks/)'; then
    echo "$program links the libraries above, which not every Mac has" >&2
    exit 1
  fi
done

cp "$root/src/$ffmpeg/COPYING.LGPLv2.1" "$root/licences/FFmpeg-LGPL-2.1.txt"
cp "$root/src/$lame/COPYING" "$root/licences/LAME-LGPL.txt"
cp "$root/src/$dav1d/COPYING" "$root/licences/dav1d-BSD.txt"
cat > "$root/licences/README.txt" <<NOTICE
mms reads and writes audio and video files with ffmpeg and ffprobe, two programs beside it in
Contents/MacOS. They are not part of mms, and come under licences of their own:

  FFmpeg   $ffmpeg   LGPL 2.1 or later   https://ffmpeg.org
  LAME     $lame   LGPL 2 or later     https://lame.sourceforge.io
  dav1d    $dav1d   BSD, 2 clauses      https://code.videolan.org/videolan/dav1d

LAME and dav1d are linked into them. None is changed. The source of all three is with every release of
mms, at https://github.com/GregorLohaus/mms/releases, and scripts/ffmpeg-macos.sh in mms's own source is
how they were built. You may change them and use yours instead: put them in Contents/MacOS and sign the
app again (codesign --force --sign - for each of them, then for mms.app).
NOTICE

rm -rf target/ffmpeg-macos/{src,deps,tools}
echo "$stamp" > "$root/built"
ls -l "$root/bin"
