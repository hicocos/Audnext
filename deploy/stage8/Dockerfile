ARG DEBIAN_IMAGE
FROM ${DEBIAN_IMAGE}
COPY apt/ /tmp/apt/
RUN cd /tmp/apt && sha256sum --quiet -c SHA256SUMS && \
    DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends /tmp/apt/*.deb && \
    rm -rf /tmp/apt /var/lib/apt/lists/* && \
    groupadd --system --gid 18001 audiobook && \
    useradd --system --uid 18001 --gid audiobook --no-create-home audiobook-api && \
    useradd --system --uid 18002 --gid audiobook --no-create-home audiobook-worker
COPY release /opt/audiobook
ARG REVISION
LABEL org.opencontainers.image.title="Audnext" \
      org.opencontainers.image.revision=$REVISION
WORKDIR /opt/audiobook
CMD ["/opt/audiobook/bin/audiobook-api"]
