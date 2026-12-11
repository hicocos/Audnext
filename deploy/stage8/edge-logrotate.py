#!/usr/bin/env python3
"""Render the Debian logrotate policy for one audiobook edge."""
import argparse
import json
import re
import shlex
import subprocess
import sys
from pathlib import Path


def docker(*args):
    return subprocess.check_output(["/usr/bin/docker", *args], text=True, timeout=30)


def reopen_compose(state, project):
    containers = docker("ps", "-q", "--filter", f"label=com.docker.compose.project={project}",
                        "--filter", "label=com.docker.compose.service=edge").split()
    if not containers:
        return
    if len(containers) != 1:
        raise ValueError("the policy must identify one running edge")
    container, = containers
    mounts = json.loads(docker("inspect", "--format", "{{json .Mounts}}", container))
    if not any(mount["Destination"] == "/run/audiobook-edge" and mount["Type"] == "bind"
               and Path(mount["Source"]).resolve() == state for mount in mounts):
        raise ValueError("the running edge uses a different log directory")
    docker("kill", "--signal", "USR1", container)


def positive(value):
    number = int(value)
    if number < 1:
        raise argparse.ArgumentTypeError("expected a positive integer")
    return number


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--state", required=True, type=Path)
    parser.add_argument("--compose-project", help="reopen a Compose edge instead of the native Nginx")
    parser.add_argument("--max-bytes", type=positive, default=16 * 1024**2)
    parser.add_argument("--keep-days", type=positive, default=30)
    parser.add_argument("--copies", type=positive, default=30)
    parser.add_argument("--reopen", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    try:
        state = args.state.resolve(strict=True)
        if not state.is_dir() or not re.fullmatch(r"/[A-Za-z0-9._/-]+", str(state)):
            raise ValueError("invalid edge state directory")
        project = args.compose_project
        if project is not None and not re.fullmatch(r"[a-z0-9][a-z0-9_-]*", project):
            raise ValueError("invalid Compose project name")
        if args.reopen:
            if project is None:
                raise ValueError("reopen mode requires the Compose project")
            reopen_compose(state, project)
            return
        if project:
            command = [sys.executable, "-B", str(Path(__file__).resolve()), "--state", str(state),
                       "--compose-project", project, "--reopen"]
        else:
            command = ["/usr/sbin/nginx", "-c", str(state / "nginx.conf"), "-s", "reopen"]
        print(f"""{state}/nginx-access.jsonl {state}/nginx-error.log {{
    daily
    maxsize {args.max_bytes}
    rotate {args.copies}
    maxage {args.keep_days}
    missingok
    ifempty
    nodateext
    compress
    delaycompress
    nocopytruncate
    create
    sharedscripts
    postrotate
        {shlex.join(command)}
    endscript
}}""")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
