ARG RUST_IMAGE=rust:1.96.0-trixie
ARG NODE_IMAGE=node:24.23.0-trixie-slim
ARG DEBIAN_IMAGE=debian:13.8-slim

FROM ${RUST_IMAGE} AS rust-build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY migrations/ migrations/
RUN cargo build --release --locked --workspace --bins

FROM ${NODE_IMAGE} AS web-build
RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends ca-certificates python3 \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY web/package.json web/package-lock.json web/
RUN cd web && npm ci --no-audit --no-fund
COPY docs/plugins/catalog-export.abplugin.json docs/plugins/
COPY web/ web/
RUN bash web/build.sh /out/web

FROM ${DEBIAN_IMAGE} AS runtime
RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        ca-certificates curl ffmpeg nginx openssl postgresql-client python3 \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 18001 audiobook \
    && useradd --uid 18001 --gid audiobook --no-create-home --no-log-init --shell /usr/sbin/nologin audiobook-api \
    && useradd --uid 18002 --gid audiobook --no-create-home --no-log-init --shell /usr/sbin/nologin audiobook-worker \
    && mkdir -p /opt/audiobook/deploy/docker

WORKDIR /opt/audiobook
COPY LICENSE compose.yaml ./
COPY --from=rust-build /src/target/release/audiobook-api /src/target/release/audiobook-worker bin/
COPY --from=web-build /out/web/ web/
COPY deploy/ deploy/
COPY migrations/ migrations/
# Permit the application group to traverse the image's /root when a user
# mounts /root/books at its original path. Never change host permissions.
RUN chmod -R u=rwX,go=rX LICENSE compose.yaml deploy migrations \
    && chgrp audiobook /root && chmod 0710 /root

CMD ["/opt/audiobook/bin/audiobook-api"]
