#!/usr/bin/env python3
"""Install a verified local media package on an immutable release image."""
import argparse
from hashlib import file_digest
import json
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tempfile


HERE = Path(__file__).resolve().parent
REMOVED = {"ffmpeg", "libavcodec61", "libavdevice61", "libavfilter10", "libavformat61",
           "libavutil59", "libpostproc58", "libswresample5", "libswscale8"}
VERSION = "7:7.1.5-0+deb13u1+ab1"
BASE_VERSION = "7:7.1.5-0+deb13u1"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base_images", type=Path)
    parser.add_argument("package", type=Path)
    parser.add_argument("expected_sha256")
    parser.add_argument("output", type=Path)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--no-cache", action="store_true", help="rebuild the media overlay without the Docker layer cache")
    args = parser.parse_args()
    helpers = runpy.run_path(str(HERE / "package-overlays.py"))
    base = dict(line.split("=", 1) for line in args.base_images.read_text().splitlines() if line)
    for image in base.values():
        if not re.fullmatch(r"[\w./:-]+@sha256:[a-f0-9]{64}", image):
            parser.error("Use immutable local image references")
    if base.keys() != {"AB_IMAGE", "POSTGRES_IMAGE"}:
        parser.error("Supply AB_IMAGE and POSTGRES_IMAGE")
    with args.package.open("rb") as source:
        package_sha = file_digest(source, "sha256").hexdigest()
    if package_sha != args.expected_sha256:
        parser.error("Media package SHA-256 differs from the release input")
    fields = subprocess.check_output(["dpkg-deb", "-f", args.package, "Package", "Version", "Architecture"], text=True)
    if fields.splitlines() != ["Package: audiobook-ffmpeg", f"Version: {VERSION}", "Architecture: amd64"]:
        parser.error("Unexpected media package identity")
    output = args.output.resolve()
    output.mkdir()
    context = output / "context"
    context.mkdir()
    shutil.copyfile(args.package, context / "audiobook-ffmpeg.deb")
    shutil.copyfile(HERE / "Dockerfile.ffmpeg-backport", context / "Dockerfile")
    original = base["AB_IMAGE"]
    before = helpers["package_versions"](original)
    if any(before.get(package) != BASE_VERSION for package in REMOVED):
        raise ValueError("The fixed original image must contain the inventoried FFmpeg package versions")
    with tempfile.TemporaryDirectory(prefix="image-base-", dir=output) as temp, (output / "build.log").open("w") as log:
        base_context = helpers["export_base"](original, Path(temp))
        command = ["docker", "build", "--platform=linux/amd64", "--pull=false", "--network=none",
                   "--output=type=docker,rewrite-timestamp=true", "--provenance=false",
                   "--build-context", f"verified-base={base_context}",
                   "--build-arg", f"MEDIA_SHA256={package_sha}", "--build-arg", "SOURCE_DATE_EPOCH=1796408649",
                   "--iidfile", output / "image.id", "--tag", args.tag]
        if args.no_cache:
            command.append("--no-cache")
        subprocess.run([*command, context], check=True, stdout=log, stderr=subprocess.STDOUT)
    image = args.tag.rsplit(":", 1)[0] + "@" + (output / "image.id").read_text().strip()
    after = helpers["package_versions"](image)
    expected = {key: value for key, value in before.items() if key not in REMOVED}
    if after != expected | {"audiobook-ffmpeg": VERSION}:
        raise ValueError(f"Unexpected image package changes: {sorted(after.keys() ^ expected.keys())}")
    before_cfg = helpers["inspect"](original)["Config"]
    after_cfg = helpers["inspect"](image)["Config"]
    if any(before_cfg.get(field) != after_cfg.get(field)
           for field in ("Entrypoint", "Cmd", "User", "WorkingDir", "Volumes", "ExposedPorts")):
        raise ValueError("The media overlay changed the release entry point or service config")
    (output / "candidate-images.env").write_text(f"AB_IMAGE={image}\nPOSTGRES_IMAGE={base['POSTGRES_IMAGE']}\n")
    result = {"base": original, "candidate": image, "postgres": base["POSTGRES_IMAGE"], "package_sha256": package_sha,
              "removed": sorted(before.keys() - after.keys()), "package_version": VERSION,
              "toolchain_revision": package_sha, "unchanged_packages": len(expected)}
    for report, payload in (("image.json", result), ("packages-before.json", before), ("packages-after.json", after)):
        (output / report).write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n")
    print(image)


if __name__ == "__main__":
    main()
