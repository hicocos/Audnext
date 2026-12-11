#!/bin/sh
# Run in the service's environment and record the loader's actual library initialization.
set -eu
printf 'revision\t%s\n' "${AB_TRANSCODE_TOOLCHAIN_REVISION:?}"
for tool in ffmpeg ffprobe; do
    case "$tool" in
        ffmpeg) selected=${AB_FFMPEG:-$(command -v ffmpeg)} ;;
        ffprobe) selected=${AB_FFPROBE:-$(command -v ffprobe)} ;;
    esac
    binary=$(readlink -f "$selected")
    sum=$(sha256sum "$binary")
    printf 'tool\t%s\t%s\t%s\t%s\n' "$tool" "$selected" "$binary" "${sum%% *}"
    debug=$(env -u LD_DEBUG_OUTPUT LD_DEBUG=libs "$selected" -version 2>&1)
    for lib in libavutil.so.59 libavcodec.so.61 libavformat.so.61; do
        loaded=$(printf '%s\n' "$debug" | awk -v suffix="/$lib" '
            /calling init:/ && substr($NF,length($NF)-length(suffix)+1)==suffix { print $NF }')
        test -n "$loaded"
        resolved=$(readlink -f "$loaded")
        sum=$(sha256sum "$resolved")
        printf 'library\t%s\t%s\t%s\t%s\n' "$tool" "$lib" "$resolved" "${sum%% *}"
    done
done
