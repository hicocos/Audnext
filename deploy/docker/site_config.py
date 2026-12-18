"""Paths and HTTPS origin shared by the source Compose services."""

import ipaddress
import os
from pathlib import Path
import re


ROOT = Path("/opt/audiobook")
GROUP = 18001
API_UID = 18001
WORKER_UID = 18002
EDGE_UID = 33
API_LISTEN = "127.0.0.1:8081"
EDGE_PORT = 8443
HTTP_ONLY = os.environ.get("AB_HTTP_ONLY", "0") == "1"
EDGE_LOGS = Path("/run/audiobook-edge")
MEDIA = Path("/srv/audiobook/media")


def public_origin():
    origin = os.environ.get("AB_PUBLIC_ORIGIN")
    if not origin:
        port = os.environ["AB_HTTPS_PORT"]
        if HTTP_ONLY:
            origin = "http://localhost" if port == "80" else f"http://localhost:{port}"
            if not port.isdecimal() or not 1 <= int(port) <= 65535:
                raise ValueError("set a valid HTTP port")
            return origin, "localhost", "DNS:localhost"
        origin = "https://localhost" if port == "443" else f"https://localhost:{port}"

    match = re.fullmatch(r"https://([a-z0-9.-]{1,253})(?::([1-9][0-9]{0,4}))?", origin)
    if match:
        host, port = match.groups()
        if not port or (port != "443" and int(port) <= 65535):
            if re.fullmatch(r"[0-9.]+", host):
                try:
                    ipaddress.IPv4Address(host)
                except ValueError:
                    pass
                else:
                    return origin, host, f"IP:{host}"
            elif all(re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", label)
                     for label in host.split(".")):
                return origin, host, f"DNS:{host}"

    raise ValueError("set AB_PUBLIC_ORIGIN to a canonical HTTPS origin with a DNS name or IPv4 address")
