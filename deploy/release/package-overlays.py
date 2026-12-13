#!/usr/bin/env python3
"""Verify signed Debian inputs and apply them to digest-pinned local images."""
import argparse
from datetime import datetime, timezone
from email.utils import parsedate_to_datetime
import hashlib
import json
import lzma
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile

KEYRING = Path("/usr/share/keyrings/debian-archive-keyring.gpg")
INDEX_PATH = "main/binary-amd64/Packages.xz"
DOCKERFILE = """FROM verified-base
ARG UPDATE_INPUT
LABEL org.audiobook.debian-security-input=${UPDATE_INPUT}
RUN --mount=type=bind,source=packages,target=/run/updates,ro \\
    (cd /run/updates && sha256sum --quiet -c SHA256SUMS) && \\
    DEBIAN_FRONTEND=noninteractive apt-get -o Dir::Etc::sourcelist=/dev/null -o Dir::Etc::sourceparts=- \\
      install -y --no-install-recommends /run/updates/*.deb
"""


def digest(path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def command(*args, **kwargs):
    return subprocess.run(list(map(str, args)), text=True, check=True, **kwargs)


def fields(paragraph):
    result = {}
    for line in paragraph.splitlines():
        name, separator, value = line.partition(": ")
        if separator and not line.startswith(" "):
            result[name] = value
    return result


def checked_inputs(directory, release, manifest, as_of, output):
    signed = directory / f"{release}.InRelease"
    require(digest(signed) == manifest["InRelease_sha256"], f"{release}: unexpected InRelease")
    cleartext = output / f"{release}.Release"
    verifies = command("sqv", "--keyring", KEYRING, "--output", cleartext, "--cleartext", signed, capture_output=True)
    metadata = cleartext.read_text()
    headers = fields(metadata)
    published = parsedate_to_datetime(headers["Date"])
    valid_until = parsedate_to_datetime(headers["Valid-Until"])
    require(headers["Codename"] == release + "-security" and headers["Origin"] == "Debian" and
            published <= as_of <= valid_until, f"{release}: signed release/certification time differs")
    authenticated_sha = metadata.split("\nSHA256:\n", 1)[1]
    index_choice = next((line.split() for line in authenticated_sha.splitlines()
                         if line.startswith(" ") and line.split()[-1] == INDEX_PATH), None)
    require(index_choice, f"{release}: missing signed Packages index")
    package_index = directory / f"{release}.Packages.xz"
    require(index_choice[0] == manifest["Packages_sha256"] == digest(package_index) and
            int(index_choice[1]) == package_index.stat().st_size, f"{release}: incorrect Packages index")
    entries = {}
    with lzma.open(package_index, "rt") as source:
        for paragraph in source.read().split("\n\n"):
            entry = fields(paragraph)
            if "Package" in entry:
                entries[entry["Package"], entry["Version"], entry["SHA256"]] = entry
    require(not manifest["missing"] and manifest["packages"], f"{release}: incomplete bundle")
    checked = {}
    for package in manifest["packages"]:
        source = directory / package["path"]
        require(source.parent == directory / release and source.suffix == ".deb" and source.is_file(),
                f"{release}: invalid package member")
        name, version, expected = (package[key] for key in ("package", "version", "sha256"))
        entry = entries.get((name, version, expected))
        require(entry and entry["Architecture"] in ("amd64", "all") and name not in checked and
                source.stat().st_size == int(entry["Size"]) and digest(source) == expected and
                source.name == Path(entry["Filename"]).name, f"{release}: unexpected {name} package")
        package_fields = fields(command("dpkg-deb", "-f", source, "Package", "Version", "Architecture",
                                        capture_output=True).stdout)
        require(package_fields == {"Package": name, "Version": version, "Architecture": entry["Architecture"]},
                f"{release}: control fields differ for {name}")
        checked[name] = (version, expected, source)
    proof = {"codename": headers["Codename"], "InRelease": digest(signed), "Packages": digest(package_index),
             "signature_log": (verifies.stdout + verifies.stderr).strip(), "date": published.isoformat(),
             "valid_until": valid_until.isoformat(), "verified_as_of": as_of.isoformat(), "keyring": digest(KEYRING)}
    return proof, checked


def inspect(image):
    require(re.fullmatch(r"[\w./:-]+@sha256:[a-f0-9]{64}", image), "Image must be a named immutable digest")
    found = command("docker", "image", "inspect", image, capture_output=True)
    result, = json.loads(found.stdout)
    require(result["Architecture"] == "amd64" and result["Os"] == "linux", "Unexpected base architecture")
    return result


def package_versions(image):
    data = command("docker", "run", "--rm", "--network=none", "--pull=never", "--entrypoint", "dpkg-query",
                   image, "-W", "-f=${Package}\t${Version}\n", capture_output=True).stdout
    return dict(line.split("\t") for line in data.splitlines())


def export_base(base, layout):
    # BuildKit otherwise resolves named references using a registry even
    # when the Docker daemon already has that image and --pull=false is set.
    with subprocess.Popen(["docker", "image", "save", base], stdout=subprocess.PIPE) as archive:
        with tarfile.open(fileobj=archive.stdout, mode="r|") as contents:
            contents.extractall(layout, filter="data")
        if archive.wait() != 0:
            raise RuntimeError(f"Could not export immutable local base {base}")
    declared = base.rsplit("@", 1)[1]
    index = json.loads((layout / "index.json").read_text())
    require(any(entry["digest"] == declared for entry in index["manifests"]),
            f"Local OCI export does not include {declared}")
    return f"oci-layout://{layout}@{declared}"


def build(output, release, base, tag, checked, proof):
    parent = inspect(base)
    before = package_versions(base)
    require(checked.keys() <= before.keys(), f"{release}: overlay must update existing packages")
    for package, (version, *_) in checked.items():
        command("dpkg", "--compare-versions", version, "gt", before[package])
    context = output / release
    packages = context / "packages"
    packages.mkdir(parents=True)
    sha_file = packages / "SHA256SUMS"
    sha_file.write_text("".join(f"{sha}  {source.name}\n" for _, sha, source in checked.values()))
    for _, _, source in checked.values():
        shutil.copyfile(source, packages / source.name)
    (context / "Dockerfile").write_text(DOCKERFILE)
    with tempfile.TemporaryDirectory(prefix="local-base-", dir=output) as temp, (output / f"{release}-build.log").open("w") as log:
        local = export_base(base, Path(temp).resolve())
        command("docker", "build", "--platform=linux/amd64", "--pull=false", "--network=none", "--provenance=false",
                "--build-context", f"verified-base={local}", "--build-arg", f"UPDATE_INPUT={digest(sha_file)}",
                "--build-arg", f"SOURCE_DATE_EPOCH={int(datetime.fromisoformat(proof['verified_as_of']).timestamp())}",
                "--iidfile", output / f"{release}-image.id", "--tag", tag, context, stdout=log, stderr=subprocess.STDOUT)
    image_id = (output / f"{release}-image.id").read_text().strip()
    image = tag.rsplit(":", 1)[0] + "@" + image_id
    result = inspect(image)
    after = package_versions(image)
    expected = before | {name: version[0] for name, version in checked.items()}
    require(after == expected, f"{release}: unexpected package changes")
    for field in ("Entrypoint", "Cmd", "User", "Env", "WorkingDir", "Volumes", "ExposedPorts"):
        require(result["Config"].get(field) == parent["Config"].get(field), f"{release}: changed image config: {field}")
    return {"base": base, "base_id": parent["Id"], "image": image, "image_id": result["Id"],
            "tag": tag, "signature": proof,
            "changes": {name: {"before": before[name], "after": after[name], "deb_sha256": data[1]}
                        for name, data in checked.items()}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--application-base", required=True)
    parser.add_argument("--postgres-base", required=True)
    parser.add_argument("--tag", required=True, help="Local candidate tag suffix for both images")
    parser.add_argument("--as-of", help="UTC verification time; default is now")
    args = parser.parse_args()
    as_of = datetime.fromisoformat(args.as_of) if args.as_of else datetime.now(timezone.utc)
    require(as_of.tzinfo is not None, "Verification time must specify a timezone")
    manifest = json.loads((args.bundle / "debian-manifest.json").read_text())
    args.out.mkdir(parents=True)
    plan = {"trixie": ("AB_IMAGE", args.application_base, "audiobook-platform"),
            "bookworm": ("POSTGRES_IMAGE", args.postgres_base, "audiobook-postgres")}
    prepared = {release: checked_inputs(args.bundle, release, manifest[release], as_of, args.out) for release in plan}
    results = {}
    for release, (key, base, name) in plan.items():
        proof, packages = prepared[release]
        results[key] = build(args.out, release, base, name + ":" + args.tag, packages, proof)
    (args.out / "candidate-images.env").write_text("".join(f"{key}={value['image']}\n" for key, value in results.items()))
    (args.out / "candidate-images.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
