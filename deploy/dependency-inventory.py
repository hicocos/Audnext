#!/usr/bin/env python3
"""Generate the Rust release dependency/notice inventory for the toolchain host."""
import json
from pathlib import Path
import subprocess
import tomllib


def cargo(*args):
    return subprocess.check_output(["cargo", *args], text=True)


def main():
    rust = subprocess.check_output(["rustc", "-Vv"], text=True)
    host = next(line.removeprefix("host: ") for line in rust.splitlines() if line.startswith("host: "))
    tree = cargo("tree", "--locked", "--workspace", "--target", host, "--edges", "normal,build",
                 "--prefix", "none", "--format", "{p}")
    used = {(fields[0], fields[1][1:]) for line in tree.splitlines() if len(fields := line.split()) >= 2}
    metadata = json.loads(cargo("metadata", "--locked", "--format-version", "1", "--filter-platform", host))
    package_list = tomllib.loads(Path("Cargo.lock").read_text())["package"]
    checksums = {(p["name"], p["version"]): p["checksum"] for p in package_list if "checksum" in p}
    print(f"# cargo tree --edges normal,build --target {host}; pinned crate SHA-256 from Cargo.lock")
    print("crate\tversion\tlicense\tregistry_source\tsha256")
    for package in sorted(metadata["packages"], key=lambda p: (p["name"], p["version"])):
        key = (package["name"], package["version"])
        if key in checksums and key in used:
            name, version = key
            license_name = package["license"] or f"see {package['license_file']}"
            print(f"{name}\t{version}\t{license_name}\thttps://crates.io/crates/{name}/{version}\t{checksums[key]}")


if __name__ == "__main__":
    main()
