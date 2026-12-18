#!/usr/bin/env bash
# Fetch a prebuilt image for this checkout, keeping Compose's project and volumes intact.
set -euo pipefail
cd "$(dirname "$0")/../.."

registry=ghcr.io/hicocos/audnext
destination=$(docker compose config --format json | python3 -c 'import json,sys; print(json.load(sys.stdin)["services"]["api"]["image"])')
if [[ "$destination" != "$registry:main" ]]; then
    # Explicit pins, mirrors and locally built images follow the operator's choice.
    docker image inspect "$destination" >/dev/null 2>&1 || docker pull "$destination"
    exit
fi

revision=$(git rev-parse --verify HEAD)
platform=$(docker version --format '{{.Server.Os}}/{{.Server.Arch}}')
case "$platform" in
    linux/amd64|linux/arm64) arch=${platform#linux/} ;;
    *) printf '暂无 %s 的预构建镜像，请参阅部署指南中的源码构建步骤。\n' "$platform" >&2; exit 1 ;;
esac
ref="$registry:sha-$revision"
matches_checkout() {
    [[ "$(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.revision"}} {{.Os}}/{{.Architecture}}' "$1" 2>/dev/null)" == "$revision $platform" ]]
}
if matches_checkout "$destination"; then
    printf '本机已有当前提交的 %s 镜像。\n' "$platform"
    exit 0
fi
if ! matches_checkout "$ref"; then
    if ! docker pull --platform "$platform" "$ref" 2>/dev/null; then
        tag=$(git describe --tags --exact-match --match 'v[0-9]*' "$revision" 2>/dev/null || true)
        if [[ ! "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
            printf '无法从 GHCR 拉取当前提交的镜像。请检查 GitHub Actions 构建状态，或切换到正式版标签后重试。\n' >&2
            exit 1
        fi
        printf '从 GitHub Release %s 下载 %s 预构建镜像。\n' "$tag" "$platform"
        temp_dir=$(mktemp -d)
        trap 'rm -rf -- "$temp_dir"' EXIT
        cd "$temp_dir"
        asset="audnext-linux-$arch.tar.gz"
        release="https://github.com/hicocos/Audnext/releases/download/$tag"
        for file in "$asset.sha256" "$asset"; do
            curl --fail --location --silent --show-error --retry 3 "$release/$file" --output "$file" || {
                printf '请在 GitHub Releases 检查 %s 的镜像文件是否已发布。\n' "$tag" >&2
                exit 1
            }
        done
        sha256sum --check --strict "$asset.sha256"
        docker image load --input "$asset"
        ref="$ref-$arch"
    fi
fi
matches_checkout "$ref" || { echo '镜像提交或架构与当前安装不匹配。' >&2; exit 1; }
docker image tag "$ref" "$destination"
printf '已准备好 %s 镜像 %s。\n' "$platform" "$revision"
