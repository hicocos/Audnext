#!/usr/bin/env python3
"""Verify the frozen Debian source and headers used by the local media build."""
import argparse
from datetime import datetime
from email.parser import Parser
from email.utils import parsedate_to_datetime
from hashlib import file_digest
import json
import lzma
from pathlib import Path
import subprocess


KEYRING = Path("/usr/share/keyrings/debian-archive-keyring.gpg")
SOURCE_VERSION = "7:7.1.5-0+deb13u1"
CUTOFF = "2026-12-04T23:32:00+00:00"
DEPS = {
    "libmp3lame-dev": "3.100-6+b3",
    "libmp3lame0": "3.100-6+b3",
    "nasm": "2.16.03-1",
    "zlib1g-dev": "1:1.3.dfsg+really1.3.1-1+deb13u1",
    "zlib1g": "1:1.3.dfsg+really1.3.1-1+deb13u1",
}


def digest(path):
    with path.open("rb") as source:
        return file_digest(source, "sha256").hexdigest()


def indexed_files(value):
    return {name: (checksum, int(size)) for checksum, size, name in
            (line.split() for line in value.splitlines() if line.strip())}


def check(path, expected):
    actual = (digest(path), path.stat().st_size)
    if actual != expected:
        raise ValueError(f"{path.name}: size or SHA-256 differs from signed index")
    return dict(zip(("sha256", "bytes"), actual, strict=True))


def signed_index(directory, output, stem, suite, filename, index):
    signed = directory / f"{stem}.InRelease"
    clear = output / f"{stem}.Release"
    sig = subprocess.run(["sqv", "--keyring", KEYRING, "--cleartext", "--output", clear, signed],
                         capture_output=True, check=True, text=True)
    fields = Parser().parsestr(clear.read_text())
    cutoff = datetime.fromisoformat(CUTOFF)
    if (fields["Codename"] != suite or fields["Origin"] != "Debian" or parsedate_to_datetime(fields["Date"]) > cutoff
            or (fields["Valid-Until"] and parsedate_to_datetime(fields["Valid-Until"]) < cutoff)):
        raise ValueError(f"{signed.name}: release scope or observation date differs")
    return {"InRelease_sha256": digest(signed), "keyring_sha256": digest(KEYRING), "signers": sig.stdout.split(),
            "date": fields["Date"], "valid_until": fields["Valid-Until"], "checked_as_of": CUTOFF,
            "index": filename, **check(directory / filename, indexed_files(fields["SHA256"])[index])}


def paragraphs(data, package_names):
    for block in data.split("\n\n"):
        if block.partition("\n")[0].removeprefix("Package: ") in package_names:
            yield Parser().parsestr(block)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("sources", "dependencies", "output"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    source = signed_index(args.sources, args.output, "trixie", "trixie-security", "trixie.Sources.xz",
                          "main/source/Sources.xz")
    dependencies = signed_index(args.dependencies, args.output, "trixie-main", "trixie", "trixie-main.Packages",
                                "main/binary-amd64/Packages")
    with lzma.open(args.sources / "trixie.Sources.xz", "rt") as index:
        stanza, = (row for row in paragraphs(index.read(), {"ffmpeg"}) if row["Version"] == SOURCE_VERSION)
    source["version"] = SOURCE_VERSION
    files = indexed_files(stanza["Checksums-Sha256"])
    source["files"] = {name: check(args.sources / name, expected) for name, expected in files.items()}
    records = {row["Package"]: row for row in paragraphs((args.dependencies / "trixie-main.Packages").read_text(), DEPS)
               if row["Version"] == DEPS[row["Package"]]}
    selected = {}
    for name, version in DEPS.items():
        row = records[name]
        deb, = args.dependencies.glob(name + "_*.deb")
        proof = check(deb, (row["SHA256"], int(row["Size"])))
        fields = Parser().parsestr(subprocess.check_output(
            ["dpkg-deb", "-f", deb, "Package", "Version", "Architecture"], text=True))
        if (fields["Package"], fields["Version"], fields["Architecture"]) != (name, version, "amd64"):
            raise ValueError(f"{deb.name}: unexpected package metadata")
        selected[name] = proof | {"version": version, "file": deb.name}
    print(json.dumps({"source": source, "dependencies": dependencies | {"files": selected}}, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
