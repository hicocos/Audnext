"""Package the online application and an optional public design on one origin."""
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
STATIC_NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]*")
LICENSE_NOTICE = re.compile(r"(?:OFL|LICENSE|NOTICE)(?:-[A-Za-z0-9_-]+)?\.txt")
PUBLIC_ASSETS = {".avif", ".gif", ".jpeg", ".jpg", ".png", ".svg", ".webp", ".woff", ".woff2", ".ttf", ".otf"}
DOCK_ASSETS = (Path("dock.css"), Path("dock.js"))


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def design_files(name):
    if name not in ("", "b"):
        raise ValueError("AB_WEB_DESIGN must be empty or b")
    design = HERE / "designs" / "shared"
    required = ("theme.css", "index.html", "design.js", "public.css", "catalog.js") if name else ("theme.css",)
    missing = [str(file) for file in (*required, *DOCK_ASSETS) if not (design / file).is_file()]
    if missing:
        raise ValueError(f"shared design is incomplete: {', '.join(missing)}")
    files = [Path(file) for file in required]
    assets = sorted((design / "assets").rglob("*")) if name else ()
    for path in assets:
        if path.suffix not in PUBLIC_ASSETS and not LICENSE_NOTICE.fullmatch(path.name):
            continue
        relative = path.relative_to(design)
        if not all(STATIC_NAME.fullmatch(part) for part in relative.parts):
            continue
        if ASSET_VERSION.fullmatch(relative.parts[1]):
            raise ValueError(f"reserved Web asset version path: {relative}")
        if path.is_file():
            files.append(relative)
    for file in (*files, *DOCK_ASSETS):
        if any((design / part).is_symlink() for part in (file, *file.parents)):
            raise ValueError(f"symbolic link in shared design path: {file}")
    return design, files


def assemble(source, staging, variant, name, design, preview):
    files = {path.relative_to(source): path for path in source.rglob("*") if path.is_file()}
    files.update((path, design / path) for path in DOCK_ASSETS)
    identity = {path.as_posix(): digest(original) for path, original in files.items()}
    identity["retire-sw.js"] = digest(HERE / "retire-sw.js")
    identity["design"] = {path.as_posix(): digest(design / path) for path in preview}
    release = sha256(json.dumps([identity, variant, name], sort_keys=True).encode()).hexdigest()[:32]
    root = f"/assets/{release}/"
    target = staging / root.lstrip("/")
    target.mkdir(parents=True)
    for path, original in files.items():
        if path != Path("index.html"):
            asset = target / path
            asset.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(original, asset)
    index = (source / "index.html").read_text().replace("/ASSETS/", root).replace("WEB_RELEASE", release)
    index = index.replace("<!-- DESIGN_THEME -->", '<link rel="stylesheet" href="/theme.css">')
    if variant == "review-preview":
        index = index.replace("<!-- REVIEW_PREVIEW -->", '<meta name="review-preview" content="true">')
    if name:
        index = index.replace('<html lang="zh-CN">', f'<html lang="zh-CN" data-design="{name}">')
    for path in preview:
        public_file = staging / path
        public_file.parent.mkdir(parents=True, exist_ok=True)
        if path == Path("index.html"):
            template = (design / path).read_text()
            public_file.write_text(template.replace("/ASSETS/", root))
        else:
            shutil.copyfile(design / path, public_file)
    if not name:
        (staging / "index.html").write_text(index)
    (target / "index.html").write_text(index)
    (staging / "app").mkdir()
    (staging / "app/index.html").write_text(index)
    manifest = {
        root + path.relative_to(target).as_posix(): digest(path)
        for path in sorted(target.rglob("*")) if path.is_file()
    }
    (target / "shell.json").write_text(json.dumps(manifest, sort_keys=True) + "\n")
    worker = (HERE / "retire-sw.js").read_text().replace("WEB_ASSET_MANIFEST", root + "shell.json")
    (staging / "sw.js").write_text(worker)


def publish(staging, output):
    output.mkdir(parents=True, exist_ok=True)
    files = {path.relative_to(staging) for path in staging.rglob("*") if path.is_file()}
    inventory = output / INVENTORY
    previous = set()
    if inventory.is_file():
        for name in json.loads(inventory.read_text()):
            path = Path(name)
            if path.is_absolute() or ".." in path.parts:
                raise ValueError(f"invalid previous Web build path: {path}")
            previous.add(path)
    assets = output / "assets"
    if assets.is_dir():
        # Outputs from the old player predate the inventory.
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
    inventory.write_text(json.dumps(sorted(path.as_posix() for path in files)) + "\n")


def main():
    source, output = map(Path, sys.argv[1:3])
    variant, name = sys.argv[3:5]
    try:
        design, preview = design_files(name)
        with tempfile.TemporaryDirectory() as work:
            staging = Path(work)
            assemble(source, staging, variant, name, design, preview)
            publish(staging, output)
    except (OSError, ValueError) as error:
        raise SystemExit(f"Web build failed: {error}") from error


if __name__ == "__main__":
    main()
