#!/usr/bin/env python3
"""Render the native Nginx configuration from explicit deployment values."""
import argparse
import ipaddress
import os
import pwd
import grp
import stat
from pathlib import Path
import re


# Only this isolated document can load the SDK. No permission to access
# first-party cookies, storage, parent DOM, forms or top-level navigation.
PUBLIC_WEB = """        location ~ "^/assets/[a-f0-9]{32}/geetest-frame[.]html$" {
            disable_symlinks on from=$document_root;
            add_header Cache-Control $web_cache;
            add_header X-Content-Type-Options nosniff always;
            add_header Referrer-Policy no-referrer always;
            add_header Content-Security-Policy "default-src 'none'; script-src 'self' 'unsafe-eval' https://static.geetest.com https://static.geevisit.com https://gcaptcha4.geetest.com https://gcaptcha4.geevisit.com https://gcaptcha4.gsensebot.com; style-src 'self' 'unsafe-inline' https://static.geetest.com https://static.geevisit.com; img-src data: blob: https://static.geetest.com https://static.geevisit.com https://monitor.geetest.com; connect-src https://gcaptcha4.geetest.com https://gcaptcha4.geevisit.com https://gcaptcha4.gsensebot.com https://static.geetest.com https://static.geevisit.com https://monitor.geetest.com; font-src 'self' data: https://static.geetest.com https://static.geevisit.com; worker-src blob:; frame-ancestors 'self'; base-uri 'none'; form-action 'none'; sandbox allow-scripts" always;
            try_files $uri =404;
        }

        # Browsers treat the sandboxed document as cross-origin for fonts.
        location ~ "^/assets/[a-f0-9]{32}/fonts/chinese-[a-z0-9-]+[.]woff2$" {
            disable_symlinks on from=$document_root;
            add_header Access-Control-Allow-Origin "*" always;
            add_header Cache-Control $web_cache;
            add_header X-Content-Type-Options nosniff always;
            try_files $uri =404;
        }

        location / {
            disable_symlinks on from=$document_root;
            gzip on;
            gzip_comp_level 5;
            gzip_min_length 1024;
            gzip_proxied any;
            gzip_vary on;
            gzip_types text/css text/javascript application/javascript application/json application/manifest+json image/svg+xml;
            add_header Cache-Control $web_cache;
            add_header X-Request-ID $edge_request_id always;
            add_header X-Content-Type-Options nosniff always;
            add_header Content-Security-Policy "default-src 'self'; img-src 'self' https:; media-src 'self' blob:; base-uri 'none'; form-action 'self'; frame-ancestors 'none'" always;
            try_files $uri $uri/ =404;
        }
"""


def nginx_path(path):
    resolved = path.resolve(strict=True)
    if not re.fullmatch(r"/[A-Za-z0-9._/-]+", str(resolved)):
        raise ValueError(f"{path.name} contains characters unsupported by this template")
    return resolved


def render(template, values):
    return re.sub(r"@([A-Z_]+)@", lambda match: values[match[1].lower()], template)


def address(value):
    host, _, port = value.rpartition(":")
    port = int(port)
    if not 1 <= port <= 65535:
        raise ValueError("port must be in 1–65535")
    ip = ipaddress.ip_address(host.strip("[]"))
    return ip, f"[{ip}]:{port}" if ip.version == 6 else f"{ip}:{port}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--listen", default="127.0.0.1:8443")
    parser.add_argument("--upstream", default="127.0.0.1:8081")
    parser.add_argument("--server-name", required=True)
    parser.add_argument("--trusted-proxy", type=ipaddress.ip_address,
                        help="Trust the immediate loopback proxy's X-Forwarded-For header")
    parser.add_argument("--http-only", action="store_true", help="Serve HTTP for direct access or external TLS termination")
    for name in ("cert", "key"):
        parser.add_argument(f"--{name}", type=Path)
    for name in ("state", "web", "media"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    parser.add_argument("--app-listen", help="Additional HTTPS address for clients enrolled in the App CA")
    for name in ("app-ca", "app-crl", "app-socket-dir"):
        parser.add_argument(f"--{name}", type=Path)
    parser.add_argument("--worker-user", default="nobody")
    limits = {
        "body_bytes": (262144, 1024, 262144),
        "proxy_timeout": (5000, 100, 65000),
        "login_rate": (8, 1, 1000),
        "login_burst": (12, 1, 1000),
        "edge_connections": (512, 16, 20000),
        "http_connections": (128, 1, 10000),
        "media_connections": (64, 1, 4096),
        "retry_after": (1, 1, 3600),
    }
    for key, (default, _, _) in limits.items():
        parser.add_argument("--" + key.replace("_", "-"), type=int, default=default)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        listen_ip, listen = address(args.listen)
        if args.trusted_proxy is not None and not (listen_ip.is_loopback and args.trusted_proxy.is_loopback):
            raise ValueError("a trusted proxy requires loopback proxy and public listener addresses")
        ip, upstream = address(args.upstream)
        if not ip.is_loopback:
            raise ValueError("upstream must be loopback")
        if not re.fullmatch(r"[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?", args.server_name):
            raise ValueError("server name must be a DNS name or IPv4 address")
        values = {"listen": listen, "upstream": upstream, "server_name": args.server_name}
        for name in ("state", "web", "media"):
            values[name] = str(nginx_path(getattr(args, name)))
        if args.http_only:
            if args.cert or args.key or args.app_listen:
                raise ValueError("HTTP cannot be combined with local TLS or App mTLS")
            values.update(listener_tls="", server_tls="", upstream_host="$http_host",
                          public_scheme="$public_scheme", host_check="")
        else:
            if not args.cert or not args.key:
                raise ValueError("HTTPS requires cert and key")
            values.update(listener_tls=" ssl", upstream_host=args.server_name, public_scheme="https",
                          host_check=f'        if ($host != "{args.server_name}") {{ return 421; }}',
                          server_tls=f"""        ssl_certificate {nginx_path(args.cert)};
        ssl_certificate_key {nginx_path(args.key)};
        ssl_protocols TLSv1.2 TLSv1.3;
""")
        web, media = (Path(values[name]) for name in ("web", "media"))
        if web == media or web in media.parents or media in web.parents:
            raise ValueError("the public web root and the media tree must be separate")
        for key, (_, low, high) in limits.items():
            value = getattr(args, key)
            if not low <= value <= high:
                raise ValueError(f"{key} must be in {low}–{high}")
            values[key] = str(value)
        values["avatar_bytes"] = str(min(args.body_bytes, 128 * 1024))
        values["link_bytes"] = str(min(args.body_bytes, 32 * 1024))
        values["package_bytes"] = str(min(args.body_bytes, 192 * 1024))
        values["proof_bytes"] = str(min(args.body_bytes, 24 * 1024))
        if args.http_connections * 2 + args.media_connections * 3 + 8 > args.edge_connections:
            raise ValueError("edge worker connections must cover control and media connections")
        uid = os.geteuid()
        worker = pwd.getpwnam(args.worker_user) if uid == 0 else pwd.getpwuid(uid)
        group = grp.getgrgid(worker.pw_gid).gr_name
        if not all(re.fullmatch(r"[a-zA-Z0-9_-]+", name) for name in (worker.pw_name, group)):
            raise ValueError("invalid Nginx worker user or group")
        values["nginx_user"] = f"user {worker.pw_name} {group};" if uid == 0 else ""
        socket_dir = Path(values["state"]) / "track-proxy"
        mode = 0o710 if uid == 0 else 0o700
        socket_path = socket_dir / "media.sock"
        if len(os.fsencode(socket_path)) >= 104:
            raise ValueError("media socket path is too long")
        try:
            socket_dir.mkdir(mode=mode)
        except FileExistsError:
            pass
        status = socket_dir.lstat()
        if not stat.S_ISDIR(status.st_mode) or status.st_uid != uid:
            raise ValueError("media socket directory must be owned by the renderer")
        if uid == 0:
            os.chown(socket_dir, uid, worker.pw_gid)
        socket_dir.chmod(mode)
        values["media_socket"] = str(socket_path)
        template = Path(__file__).with_name("nginx.conf.in").read_text()
        common, body = template.split("@BEGIN_CLIENT_SERVER@\n", 1)
        if args.http_only:
            common += """    map $http_x_forwarded_proto $public_scheme {
        default http;
        https https;
    }
"""
        server, footer = body.split("@END_CLIENT_SERVER@\n", 1)
        client_servers = render(server, values | {
            "api_upstream": "audiobook_api",
            "client_tls": "",
            "client_dn": '""',
            "proxy_settings": (f"        set_real_ip_from {args.trusted_proxy};\n"
                               "        real_ip_header X-Forwarded-For;\n"
                               "        absolute_redirect off;\n") if args.trusted_proxy else "",
            "web_location": PUBLIC_WEB,
        })
        app = (args.app_listen, args.app_ca, args.app_crl, args.app_socket_dir)
        if any(app):
            if not all(app):
                raise ValueError("set app-listen, app-ca, app-crl and app-socket-dir together")
            _, app_listen = address(args.app_listen)
            if app_listen.rsplit(":", 1)[1] == listen.rsplit(":", 1)[1]:
                raise ValueError("the App listener must use a separate HTTPS port")
            app_ca, app_crl = nginx_path(args.app_ca), nginx_path(args.app_crl)
            app_socket = nginx_path(args.app_socket_dir) / "app.sock"
            if len(os.fsencode(app_socket)) >= 104:
                raise ValueError("App socket path is too long")
            client_servers += f"""
    upstream audiobook_app {{
        server unix:{app_socket};
        keepalive 8;
    }}

"""
            client_servers += render(server, values | {
                "listen": app_listen,
                "api_upstream": "audiobook_app",
                "client_dn": "$ssl_client_s_dn",
                "proxy_settings": "",
                "client_tls": f"""        ssl_client_certificate {app_ca};
        ssl_crl {app_crl};
        ssl_verify_client on;
        ssl_session_cache off;
        ssl_session_tickets off;
        if ($ssl_client_verify != SUCCESS) {{ return 403; }}
""",
                "web_location": "        location / { return 404; }\n",
            })
        args.output.write_text(render(common, values) + client_servers + footer)
    except (OSError, ValueError, KeyError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
