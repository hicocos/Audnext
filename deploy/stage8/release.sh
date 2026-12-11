#!/usr/bin/env bash
# Build from a committed tree. Usage: release.sh NEW_DIRECTORY [native|image|v2]
set -Eeuo pipefail
component=configuration
trap 'rc=$?; printf "{\"state\":\"failed\",\"component\":\"%s\",\"exit_code\":%s}\n" "$component" "$rc" >&2; exit "$rc"' ERR
cd "$(dirname "$0")/../.."
out=$(realpath -m "${1:?pass a new release output directory}")
mode=${2:-native}
case "$mode" in native|image|v2) ;; *) exit 2 ;; esac
if [[ -n $(git status --porcelain --untracked-files=no) ]]; then
  echo 'Commit tracked release input before building.' >&2
  exit 2
fi
revision=$(git rev-parse HEAD)
mkdir "$out"
source deploy/stage8/images.env
release="$out/release"
mkdir -p "$release"/{bin,deploy/stage8,deploy/docker}
component=rust
cargo build --locked --release --workspace
bin=${CARGO_TARGET_DIR:-target}/release
install -m 0755 "$bin"/audiobook-{api,worker} "$release/bin/"
component=web
bash web/build.sh "$release/web"
component=packaging
cp -r migrations "$release/"
cp Cargo.lock rust-toolchain.toml "$release/"
mkdir -p "$release/clients/offline" "$release/api" "$release/docs"
cp -r docs/plugins "$release/docs/"
cp docs/{accounts,abs-import}.md "$release/docs/"
cp clients/offline/{reference.py,README.md} "$release/clients/offline/"
cp api/{README.md,openapi.json,audiobookshelf.openapi.json} "$release/api/"
cp deploy/docker/{README,backup}.md "$release/deploy/docker/"
cp deploy/{README.md,grants.sql,nginx.conf.in,render-nginx.py,stage2.env.example,dependencies.tsv} "$release/deploy/"
cp deploy/stage8/{README.md,backup.py,abs-export.py,observe.py,alerts.json,images.env,postgresql.conf,compose.yaml,compose.accounts.yaml,compose.app.yaml,compose.smtp.yaml,edge.sh,ops.env.example} "$release/deploy/stage8/"
cp deploy/stage8/{observe_probe.py,observe_signals.py,observe_delivery.py,observe_journal.py,observe.env.example,observe.json.example,probe.json.example} "$release/deploy/stage8/"
cp deploy/stage8/{backup_copy_restore.py,no-hardlink-restore.md} "$release/deploy/stage8/"
cp deploy/stage8/{backup-cycle.py,backup-cycle.env.example,release-manifest.py,media-binding.sh} "$release/deploy/stage8/"
cp deploy/stage8/{edge-logrotate.py,compose.journald.yaml,journald-retention.conf} "$release/deploy/stage8/"
cp -r deploy/stage8/systemd "$release/deploy/stage8/"
printf '%s\n' "$revision" > "$release/REVISION"
{
  rustc -Vv
  cargo -V
  node -v
  ldd --version | sed -n '1p'
  uname -m
} > "$release/build-environment.txt"
if [[ $mode == v2 ]]; then
  component=web-compatibility
  previous_id=${AB_RELEASE_PREVIOUS_ID:?set the pinned predecessor release ID}
  python3 -B deploy/stage8/release-manifest.py retain-previous-web "$out" \
    "${AB_RELEASE_PREVIOUS:?set the pinned predecessor release directory}" --previous-id "$previous_id"
fi
(cd "$release" && find . -type f ! -name SHA256SUMS -print0 | LC_ALL=C sort -z | xargs -0 sha256sum > SHA256SUMS)
if [[ $mode == v2 ]]; then
  # This mode layers the current application onto the pinned offline runtime.
  app_base=audiobook-platform@sha256:4d17deb84928c2b55c7b3917d55751ee762de9e0b0769bfa6b6729280c7e99d4
  pg_base=audiobook-postgres@sha256:e5445b6e6e5aa4849597d515cd6db4187e5602c83bf652d163e5f50c3a436c41
  media_sha=449648e6a844a523dd7d4a006062e2eb14bb6aeab80a921601ba14d67c91411f
  component=media
  mkdir "$out/media"
  cp "${AB_RELEASE_MEDIA_DEB:?set the pinned FFmpeg .deb path}" "$out/media/audiobook-ffmpeg.deb"
  printf '%s  %s\n' "$media_sha" "$out/media/audiobook-ffmpeg.deb" | sha256sum --check
  dpkg-deb -x "$out/media/audiobook-ffmpeg.deb" "$out/media"
  bp=$(mktemp -d "$out/.image-build.XXXXXXXX")
  trap 'rm -rf -- "$bp"' EXIT
  mkdir "$bp/context"
  cat > "$bp/context/Dockerfile" <<'DOCKER'
FROM verified-base
RUN rm -rf /opt/audiobook
COPY --from=payload . /opt/audiobook
ARG REVISION
LABEL org.opencontainers.image.revision=$REVISION
DOCKER
  base_layout=$(python3 -B - "$app_base" "$bp/base" <<'PY'
import importlib.util
from pathlib import Path
import sys
spec = importlib.util.spec_from_file_location("overlays", "deploy/stage8/package-overlays.py")
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
print(module.export_base(sys.argv[1], Path(sys.argv[2])))
PY
)
  tag="audiobook-platform:audnext-$revision"
  pg_tag=audiobook-postgres:17.12
  epoch=$(git show -s --format=%ct "$revision")
  component=app-image
  docker build --platform linux/amd64 --pull=false --network=none --provenance=false --sbom=false \
    --build-context "verified-base=$base_layout" --build-context "payload=$release" \
    --build-arg "SOURCE_DATE_EPOCH=$epoch" --build-arg "REVISION=$revision" --tag "$tag" "$bp/context"
  component=image-export
  docker tag "$pg_base" "$pg_tag"
  docker save "$tag" | gzip -n > "$out/app-image.tar.gz"
  docker save "$pg_tag" | gzip -n > "$out/postgres-image.tar.gz"
  rm -rf -- "$bp"
  trap - EXIT
  printf '{"app_base":"%s","postgres_base":"%s","media_sha256":"%s"}\n' "$app_base" "$pg_base" "$media_sha" \
    > "$out/input-provenance.json"
fi
(epoch=$(git show -s --format=%ct "$revision")
 tar --sort=name --mtime="@$epoch" --owner=0 --group=0 --numeric-owner -C "$out" -cf - release | gzip -n > "$out/release.tar.gz")
if [[ $mode == image ]]; then
  component=legacy-image
  # The host fetches exact packages from immutable, signed Debian snapshots.
  # The image build itself uses the retained and checksum-verified .debs offline.
  python3 deploy/stage8/image-packages.py "$out/apt" "$DEBIAN_IMAGE"
  cp deploy/stage8/Dockerfile "$out/"
  printf '*\n!Dockerfile\n!apt/\n!apt/**\n!release/\n!release/**\n' > "$out/.dockerignore"
  tag="audiobook-platform:$revision"
  docker build --platform linux/amd64 --network=none --build-arg "DEBIAN_IMAGE=$DEBIAN_IMAGE" \
    --build-arg "REVISION=$revision" --iidfile "$out/image.id" -t "$tag" "$out"
  docker run --rm "$tag" ffmpeg -version > "$out/image-ffmpeg.txt"
  docker run --rm "$tag" nginx -V > "$out/image-nginx.txt" 2>&1
  docker run --rm "$tag" dpkg-query -W > "$out/image-packages.tsv"
  docker run --rm "$POSTGRES_IMAGE" postgres --version > "$out/image-postgres.txt"
  docker run --rm "$POSTGRES_IMAGE" dpkg-query -W > "$out/postgres-image-packages.tsv"
  docker image inspect "$POSTGRES_IMAGE" --format '{{.Id}} {{join .RepoDigests ","}}' > "$out/postgres-image.id"
  docker save "$tag" | gzip -n > "$out/image.tar.gz"
  (cd "$out" && sha256sum image.tar.gz image.id image-*.txt image-packages.tsv postgres-image.id postgres-image-packages.tsv > image.sha256)
fi
(cd "$out" && sha256sum release.tar.gz > release.sha256)
if [[ $mode == v2 ]]; then
  component=manifest
  python3 -B deploy/stage8/release-manifest.py create "$out" --release-id "audnext-$revision" \
    --previous "$previous_id" \
    --input-provenance "$out/input-provenance.json" \
    --image app "$tag" app-image.tar.gz --image postgres "$pg_tag" postgres-image.tar.gz
  python3 -B "$release/deploy/stage8/release-manifest.py" verify "$out"
fi
