#!/usr/bin/env python3
"""Run the Compose Nginx edge and retain bounded, sanitized logs."""

import os
from pathlib import Path
import signal
import subprocess
import sys

from site_config import API_LISTEN, EDGE_LOGS, EDGE_PORT, HTTP_ONLY, MEDIA, ROOT, public_origin


STATE = Path("/run/audiobook-nginx")
TLS = Path("/run/audiobook-tls/active")
LOG_NAMES = ("nginx-access.jsonl", "nginx-error.log", "download-completions.log")
LOG_BYTES = 16 * 1024**2
LOG_COPIES = 4


def nginx_config(host):
    conf = STATE / "nginx.conf"
    transport = ["--http-only"] if HTTP_ONLY else ["--cert", TLS / "cert.pem", "--key", TLS / "key.pem"]
    app = []
    if os.environ.get("AB_APP_SOCKET_DIR"):
        app = ["--app-listen", "0.0.0.0:8444", "--app-ca", "/run/audiobook-app-trust/ca.pem",
               "--app-crl", "/run/audiobook-app-trust/crl.pem",
               "--app-socket-dir", os.environ["AB_APP_SOCKET_DIR"]]
    subprocess.run(
        [sys.executable, "-B", ROOT / "deploy/render-nginx.py",
         "--listen", f"0.0.0.0:{EDGE_PORT}", "--upstream", API_LISTEN, "--server-name", host,
         "--state", STATE, *transport,
         "--web", ROOT / "web", "--media", MEDIA, "--output", conf, *app],
        check=True,
    )
    text = conf.read_text()
    for name in LOG_NAMES:
        text = text.replace(str(STATE / name), str(EDGE_LOGS / name))
    temporary_paths = ("client_body", "proxy", "fastcgi", "uwsgi", "scgi")
    directives = "".join(f"    {name}_temp_path {STATE / name.replace('_', '-')};\n"
                         for name in temporary_paths)
    text = text.replace("http {\n", f"http {{\n{directives}", 1)
    text = text.replace("        index index.html;\n",
                        "        index index.html;\n        absolute_redirect off;\n", 1)
    conf.write_text(text)
    return conf


def rotate_logs(nginx):
    reopen = False
    for name in LOG_NAMES:
        current = EDGE_LOGS / name
        try:
            if current.stat().st_size < LOG_BYTES:
                continue
        except FileNotFoundError:
            continue
        for generation in range(LOG_COPIES, 1, -1):
            previous = EDGE_LOGS / f"{name}.{generation - 1}"
            if previous.exists():
                previous.replace(EDGE_LOGS / f"{name}.{generation}")
        current.replace(EDGE_LOGS / f"{name}.1")
        reopen = True
    if reopen:
        nginx.send_signal(signal.SIGUSR1)


def serve(host):
    os.umask(0o027)
    config = ["nginx", "-e", "stderr", "-c", nginx_config(host)]
    subprocess.run([*config, "-t"], check=True)
    with subprocess.Popen([*config, "-g", "daemon off;"]) as nginx:
        for signum in (signal.SIGQUIT, signal.SIGTERM, signal.SIGINT):
            signal.signal(signum, lambda *_: nginx.send_signal(signal.SIGQUIT))
        try:
            while True:
                try:
                    return nginx.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    rotate_logs(nginx)
        finally:
            if nginx.poll() is None:
                nginx.send_signal(signal.SIGQUIT)


def check(host):
    scheme = "http" if HTTP_ONLY else "https"
    return subprocess.run(
        ["curl", "--fail", "--silent", "--insecure", "--output", "/dev/null",
         "--header", f"Host: {host}", f"{scheme}://127.0.0.1:{EDGE_PORT}/readyz"],
    ).returncode


if __name__ == "__main__":
    try:
        _, host, _ = public_origin()
        if sys.argv[1:] == ["healthcheck"]:
            sys.exit(check(host))
        sys.exit(serve(host))
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"Audnext Edge: {error}")
