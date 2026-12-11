#!/usr/bin/env python3
"""Resolve the amd64 runtime packages from signed Debian snapshot indexes."""
import hashlib
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

SNAPSHOT = "20261203T000000Z"
PACKAGES = ("ca-certificates", "ffmpeg", "nginx", "python3")


def main(output, base):
    output.mkdir()
    with tempfile.TemporaryDirectory(prefix="ab-image-apt-") as temp:
        state = Path(temp)
        state.chmod(0o755)
        for name in ("lists", "archives"):
            (state / name).mkdir()
        (state / "status").write_bytes(subprocess.check_output([
            "docker", "run", "--rm", "--platform", "linux/amd64", base, "cat", "/var/lib/dpkg/status",
        ]))
        sources = state / "sources.list"
        key = "/usr/share/keyrings/debian-archive-keyring.pgp"
        source = f"deb [arch=amd64 check-valid-until=no signed-by={key}]"
        sources.write_text(
            f"{source} https://snapshot.debian.org/archive/debian/{SNAPSHOT}/ trixie main\n"
            f"{source} https://snapshot.debian.org/archive/debian-security/{SNAPSHOT}/ trixie-security main\n"
        )
        apt = ["apt-get", "-o", f"Dir::Etc::sourcelist={sources}", "-o", "Dir::Etc::sourceparts=-",
               "-o", f"Dir::State::status={state / 'status'}", "-o", f"Dir::State::lists={state / 'lists'}",
               "-o", f"Dir::Cache::archives={state / 'archives'}", "-o", f"Dir::Cache::pkgcache={state / 'pkgcache.bin'}",
               "-o", f"Dir::Cache::srcpkgcache={state / 'srcpkgcache.bin'}", "-o", "APT::Architecture=amd64",
               "-o", "Acquire::Retries=2", "-o", "Acquire::Languages=none"]
        subprocess.run([*apt, "-o", "APT::Update::Error-Mode=any", "update"], check=True)
        subprocess.run([*apt, "--download-only", "--no-install-recommends", "-y", "install", *PACKAGES], check=True)
        with (output / "SHA256SUMS").open("w") as manifest:
            for path in sorted((state / "archives").glob("*.deb")):
                shutil.move(path, output / path.name)
                with (output / path.name).open("rb") as handle:
                    print(hashlib.file_digest(handle, "sha256").hexdigest(), "", path.name, file=manifest)


if __name__ == "__main__":
    main(Path(sys.argv[1]), sys.argv[2])
