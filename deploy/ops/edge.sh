#!/bin/sh
set -eu
set --
if [ -n "${EDGE_APP_LISTEN:-}" ]; then
  set -- --app-listen "$EDGE_APP_LISTEN" --app-ca /run/audiobook-app-trust/ca.pem \
    --app-crl /run/audiobook-app-trust/crl.pem --app-socket-dir /run/audiobook-app
fi
python3 /opt/audiobook/deploy/render-nginx.py \
  --listen "$EDGE_LISTEN" --upstream "$AB_API_LISTEN" --server-name "$EDGE_NAME" \
  --state /run/audiobook-edge --cert /run/audiobook-tls/cert.pem --key /run/audiobook-tls/key.pem \
  --web /opt/audiobook/web --media "$AB_MEDIA_DIR" --body-bytes "$AB_HTTP_BODY_BYTES" \
  --http-connections "$EDGE_HTTP_CONNECTIONS" --media-connections "$EDGE_MEDIA_CONNECTIONS" \
  --edge-connections "$EDGE_WORKER_CONNECTIONS" --proxy-timeout "$EDGE_PROXY_TIMEOUT_MS" \
  --login-rate "$EDGE_LOGIN_RATE" --login-burst "$EDGE_LOGIN_BURST" --retry-after "$AB_RETRY_AFTER_SECONDS" \
  --worker-user www-data --output /run/audiobook-edge/nginx.conf "$@"
nginx -t -c /run/audiobook-edge/nginx.conf
exec nginx -c /run/audiobook-edge/nginx.conf -g 'daemon off;'
