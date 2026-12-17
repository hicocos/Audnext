"""Package the Vite React application onto one origin with immutable hashed assets."""
from hashlib import sha256
import json
from pathlib import Path
import re
import shutil
import sys
import tempfile

HERE = Path(__file__).resolve().parent
INVENTORY = "web-build.json"
ASSET_VERSION = re.compile(r"[a-f0-9]{32}")


def digest(path: Path) -> str:
    return sha256(path.read_bytes()).hexdigest()


def assemble(source: Path, staging: Path) -> None:
    files = {path.relative_to(source): path for path in source.rglob("*") if path.is_file()}
    identity = {path.as_posix(): digest(original) for path, original in files.items()}
    identity["retire-sw.js"] = digest(HERE / "retire-sw.js")
    release = sha256(json.dumps(identity, sort_keys=True).encode()).hexdigest()[:32]
    root = f"/assets/{release}/"
    target = staging / root.lstrip("/")
    target.mkdir(parents=True)

    for path, original in files.items():
        if path == Path("index.html"):
            continue
        asset = target / path
        asset.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(original, asset)

    # Some clients probe the origin directly, ignoring the versioned links.
    for name in ("favicon.ico", "apple-touch-icon.png"):
        shutil.copyfile(target / name, staging / name)

    index = (source / "index.html").read_text(encoding="utf-8")
    index = (
        index.replace('href="./', f'href="{root}').replace('src="./', f'src="{root}')
        .replace('href="/app-icon.svg"', f'href="{root}app-icon.svg"')
        .replace('href="/fonts/chinese.css"', f'href="{root}fonts/chinese.css"')
        .replace('src="/invite-link.js"', f'src="{root}invite-link.js"')
        .replace("WEB_RELEASE", release)
    )

    (staging / "index.html").write_text(index, encoding="utf-8")
    (target / "index.html").write_text(index, encoding="utf-8")
    (staging / "app").mkdir()
    (staging / "app/index.html").write_text(index, encoding="utf-8")

    manifest = {
        root + path.relative_to(target).as_posix(): digest(path)
        for path in sorted(target.rglob("*"))
        if path.is_file()
    }
    (target / "shell.json").write_text(json.dumps(manifest, sort_keys=True) + "\n", encoding="utf-8")
    worker = (HERE / "retire-sw.js").read_text(encoding="utf-8").replace("WEB_ASSET_MANIFEST", root + "shell.json")
    (staging / "sw.js").write_text(worker, encoding="utf-8")


def publish(staging: Path, output: Path) -> None:
    output.mkdir(parents=True, exist_ok=True)
    files = {path.relative_to(staging) for path in staging.rglob("*") if path.is_file()}
    inventory = output / INVENTORY
    previous: set[Path] = set()
    if inventory.is_file():
        for name in json.loads(inventory.read_text(encoding="utf-8")):
            path = Path(name)
            if path.is_absolute() or ".." in path.parts:
                raise ValueError(f"invalid previous Web build path: {path}")
            previous.add(path)
    assets = output / "assets"
    if assets.is_dir():
        for path in assets.iterdir():
            if ASSET_VERSION.fullmatch(path.name) and (path / "shell.json").is_file():
                previous.update(child.relative_to(output) for child in path.rglob("*") if child.is_file())

    for path in sorted(previous - files, reverse=True):
        target = output / path
        target.unlink(missing_ok=True)
        for directory in target.parents:
            if directory == output:
                break
            try:
                directory.rmdir()
            except OSError:
                break
    for path in sorted(files):
        target = output / path
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(staging / path, target)
        target.chmod(0o644)
    for directory in [output, *(p for p in output.rglob("*") if p.is_dir())]:
        directory.chmod(0o755)
    inventory.write_text(json.dumps(sorted(path.as_posix() for path in files)) + "\n", encoding="utf-8")
    inventory.chmod(0o644)


def main() -> None:
    source, output = map(Path, sys.argv[1:])
    try:
        with tempfile.TemporaryDirectory() as work:
            staging = Path(work)
            assemble(source, staging)
            publish(staging, output)
    except (OSError, ValueError) as error:
        raise SystemExit(f"Web build failed: {error}") from error


if __name__ == "__main__":
    main()
