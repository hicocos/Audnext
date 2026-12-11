#!/usr/bin/env bash
# Build the audiobook media profile from previously acquired, authenticated Debian inputs.
set -euo pipefail
here=$(realpath "$(dirname "$0")")
sources=$(realpath "${1:?pass the signed Debian source bundle}")
deps=$(realpath "${2:?pass the signed Debian build dependencies}")
out=$(realpath -m "${3:?pass a new output directory}")
jobs=${4:-4}
[[ $(dpkg --print-architecture) == amd64 && $jobs =~ ^[1-9][0-9]*$ ]]
umask 022
mkdir "$out"
export LC_ALL=C TZ=UTC SOURCE_DATE_EPOCH=1796408649
python3 -B "$here/verify-ffmpeg-source.py" "$sources" "$deps" "$out" > "$out/signed-inputs.json"
dpkg-source --no-check -x "$sources/ffmpeg_7.1.5-0+deb13u1.dsc" "$out/source" > "$out/source.log" 2>&1
test ! -s "$out/source/debian/patches/series"
fixes=$here/ffmpeg-fixes
(
    cd "$fixes"
    sha256sum --check <<'SUMS'
0cf4cbc034c6194c8ccd1a65bff9c961c41c629f64306bc308b8a9de000b3131  CVE-2026-107678.diff
ba25d33f4821898d40530559325936b9784a14bea84ddf1f1d5bb8fe4dff63a1  CVE-2026-125064.diff
SUMS
    cd "$out/source"
    sha256sum --check <<'SUMS'
5aa91bd7e9ce98e393d0bfe1bccfbe8a0e7b1be3b1243f07c0cc2acbd51985d6  libavutil/encryption_info.c
00d1864fb74d3cd026cba2381b857819d0cd4b9e0fed73b0145f8742088f520f  libavcodec/g726.c
SUMS
    patch --batch --forward --fuzz=0 -p1 -i "$fixes/CVE-2026-107678.diff"
    patch --batch --forward --fuzz=0 -p1 -i "$fixes/CVE-2026-125064.diff"
    sha256sum --check <<'SUMS'
1878f759d9b80464571eb23422d8a3767290e0bd870a937145de977abbeb5054  libavutil/encryption_info.c
856b7fdd4fc4fe4b47dd71c7fef503ca9f1acae571820a3ead7142feee0a4697  libavcodec/g726.c
SUMS
) > "$out/backport.log"
mkdir "$out/build" "$out/deps" "$out/package"
for package in libmp3lame-dev libmp3lame0 nasm zlib1g-dev zlib1g; do
    dpkg-deb -x "$deps"/"${package}"_*.deb "$out/deps"
done
dpkg-query -W -f='${binary:Package}\t${Version}\n' \
    gcc gcc-14 binutils make libc6 libc6-dev dpkg-dev linux-libc-dev > "$out/toolchain.tsv"

# Give both builds the same workspace path, with a read-only toolchain and no network.
isolate=(bwrap --die-with-parent --unshare-net --ro-bind / / --bind "$out" /mnt --tmpfs /tmp
    --dev /dev --proc /proc --chdir /mnt/build --clearenv
    --setenv PATH /mnt/deps/usr/bin:/usr/bin:/bin --setenv SOURCE_DATE_EPOCH "$SOURCE_DATE_EPOCH"
    --setenv LC_ALL C --setenv TZ UTC
    --setenv CPATH "../deps/usr/include:../deps/usr/include/x86_64-linux-gnu"
    --setenv LIBRARY_PATH "../deps/usr/lib/x86_64-linux-gnu")
"${isolate[@]}" ../source/configure \
    --prefix=/opt/audiobook-ffmpeg --toolchain=hardened --enable-gpl \
    --enable-shared --disable-static --disable-network --disable-autodetect \
    --enable-libmp3lame --enable-zlib --disable-debug --disable-doc --disable-ffplay \
    --extra-version=0+deb13u1.ab1 --extra-cflags='-ffile-prefix-map=/mnt/source=.' > "$out/configure.log" 2>&1
printf '%s\n' "LDFLAGS += -Wl,-z,origin -Wl,-rpath,'\$\$ORIGIN/../lib'" >> "$out/build/ffbuild/config.mak"
"${isolate[@]}" make -j"$jobs" ffmpeg ffprobe > "$out/build.log" 2>&1
"${isolate[@]}" make install-progs install-libs DESTDIR=../package > "$out/install.log" 2>&1

stage=$out/package
media=$stage/opt/audiobook-ffmpeg
docs=$stage/usr/share/doc/audiobook-ffmpeg
mkdir -p "$stage/DEBIAN" "$docs"
install -m 0644 "$out/source"/{COPYING.GPLv2,COPYING.LGPLv2.1,debian/copyright} "$docs/"
cat > "$stage/DEBIAN/control" <<'CONTROL'
Package: audiobook-ffmpeg
Version: 7:7.1.5-0+deb13u1+ab1
Architecture: amd64
Maintainer: Audiobook release engineering
Depends: libc6 (>= 2.41), libmp3lame0 (>= 3.100), zlib1g (>= 1:1.3.dfsg+really1.3.1)
Description: Private FFmpeg tools for the Audiobook server
 Debian 7.1.5 base with the Audiobook media profile and two upstream library backports.
CONTROL
for tool in ffmpeg ffprobe; do
    readelf -d "$media/bin/$tool" | grep -F '[$ORIGIN/../lib]'
    env -u LD_LIBRARY_PATH -u LD_PRELOAD "$media/bin/$tool" -version > "$out/$tool.version"
    env -u LD_LIBRARY_PATH -u LD_PRELOAD ldd "$media/bin/$tool" > "$out/$tool.ldd"
    for lib in libavutil.so.59 libavcodec.so.61 libavformat.so.61; do
        grep -F "$lib => $media/bin/../lib/$lib " "$out/$tool.ldd"
    done
done
find "$stage" -print0 | xargs -0 touch -h -d "@$SOURCE_DATE_EPOCH"
dpkg-deb --root-owner-group -Zxz -z6 --build "$stage" "$out/audiobook-ffmpeg_7.1.5-ab1_amd64.deb"
(
    cd "$stage"
    find opt/audiobook-ffmpeg -type f -print0 | sort -z | xargs -0 sha256sum > "$out/media.sha256"
)
(
    cd "$out"
    sha256sum audiobook-ffmpeg_7.1.5-ab1_amd64.deb > package.sha256
)
