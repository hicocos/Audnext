"""从仓库内的 Markdown 和 OpenAPI 构建可离线打开的五篇开发文档。"""
import argparse
from html import escape, unescape
import json
from pathlib import Path
import re
import shutil
from string import Template
import unicodedata

import markdown

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SECTIONS = ("api", "playback", "audiobookshelf", "plugins", "reference")
SPECS = ("openapi.json", "audiobookshelf.openapi.json")
DOWNLOADS = {
    "api/openapi.json": ("specs/openapi.json", "原生 OpenAPI"),
    "api/audiobookshelf.openapi.json": ("specs/audiobookshelf.openapi.json", "ABS OpenAPI"),
    "api/examples/app.py": ("examples/app.py", "Python 联调示例"),
    "docs/plugins/catalog-export.abplugin.json": ("specs/catalog-export.abplugin.json", "书目插件示例"),
}
BASE = "../../../"


def slug(text, separator):
    text = unicodedata.normalize("NFC", text.lower())
    return re.sub(r"\s+", separator, re.sub(r"[^\w\s-]", "", text))


def link(match):
    href = unescape(match[1])
    if href.startswith(("https://", "#")):
        return match[0]
    raw, sep, anchor = href.partition("#")
    path = (HERE / raw).resolve()
    if not path.is_file():
        raise ValueError(f"文档链接不存在 {href}")
    target = path.relative_to(ROOT).as_posix()
    if path.parent == HERE and path.stem in SECTIONS:
        url = f"../{path.stem}/index.html"
    elif target in DOWNLOADS:
        url = BASE + DOWNLOADS[target][0]
    else:
        url = f"https://github.com/hicocos/Audnext/blob/main/{target}"
    return f'href="{escape(url + sep + anchor)}"'


def operations(specs):
    routes = {}
    seen = set()
    for spec in specs:
        prefix = spec["servers"][0]["url"].rstrip("/")
        for path, methods in spec["paths"].items():
            for method, op in methods.items():
                if not isinstance(op, dict) or "operationId" not in op:
                    continue
                name = op["operationId"]
                route = f"{method.upper()} {prefix}{path}"
                if name in seen or route in routes:
                    raise ValueError(f"接口或操作名重复 {route} {name}")
                routes[route] = name
                seen.add(name)
    return routes


def render(slug_name, source, routes, payload):
    def operation(match):
        text = unescape(match[1])
        route = text.partition("?")[0]
        route = re.sub(r"^((?:GET|HEAD) /extensions/)[a-z0-9-]+/[a-z0-9-]+$", r"\1{id}/{endpoint}", route)
        if route not in routes:
            raise ValueError(f"{slug_name}.md 的接口未在契约中找到 {route}")
        return f'<a class="route" href="../reference/index.html#op-{routes[route]}">{match[0]}</a>'

    converter = markdown.Markdown(
        extensions=["fenced_code", "tables", "toc", "sane_lists"],
        extension_configs={"toc": {"slugify": slug, "toc_depth": "2-3"}},
    )
    content = converter.convert(source)
    content = re.sub(r'href="([^"]+)"', link, content)
    content = re.sub(r"<code>((?:GET|POST|HEAD|PATCH|DELETE|PUT) /[^<]+)</code>", operation, content)
    content = content.replace("<table>", '<div class="table-wrap"><table>').replace("</table>", "</table></div>")
    if slug_name == "reference":
        search = (HERE / "site/search.html").read_text(encoding="utf-8")
        content = content.replace("<!-- operation-index -->", search + payload)
    return content, converter.toc


def build(out):
    pages = {name: (HERE / (name + ".md")).read_text(encoding="utf-8") for name in SECTIONS}
    titles = {name: escape(text.splitlines()[0].removeprefix("# ")) for name, text in pages.items()}
    specs = [json.loads((ROOT / "api" / filename).read_text(encoding="utf-8")) for filename in SPECS]
    routes = operations(specs)
    data = json.dumps(specs, ensure_ascii=False, separators=(",", ":")).replace("<", r"\u003c")
    payload = f'<script id="specs" type="application/json">{data}</script>'
    template = Template((HERE / "site/page.html").read_text(encoding="utf-8"))
    files = "".join(f'<a download href="{BASE}{url}">{label}</a>' for url, label in DOWNLOADS.values())
    for name, text in pages.items():
        content, toc = render(name, text, routes, payload)
        nav = []
        for section, title in titles.items():
            active = ' aria-current="page"' if name == section else ""
            nav.append(f'<a{active} href="../{section}/index.html">{title}</a>')
        adjacent = []
        for offset, label in [(-1, "上一篇"), (1, "下一篇")]:
            i = SECTIONS.index(name) + offset
            if 0 <= i < len(SECTIONS):
                other = SECTIONS[i]
                adjacent.append(f'<a href="../{other}/index.html"><small>{label}</small>{titles[other]}</a>')
        page = template.substitute(title=titles[name], nav="".join(nav), toc=toc, content=content,
                                   files=files, adjacent="".join(adjacent), name=name)
        folder = out / "docs/develop" / name
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "index.html").write_text(page, encoding="utf-8")
    for src, (dest, _) in DOWNLOADS.items():
        (out / dest).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / src, out / dest)
    for asset in ("guide.css", "guide.js", "reference.js"):
        shutil.copyfile(HERE / "site" / asset, out / "docs/develop" / asset)
    for asset in ("icon.png", "logo.png", "apple-touch-icon.png"):
        shutil.copyfile(ROOT / "web/public" / asset, out / "docs/develop" / asset)
    for folder, start in [(out, "docs/develop/api/index.html"), (out / "docs/develop", "api/index.html")]:
        (folder / "index.html").write_text(
            '<!doctype html><html lang="zh-CN"><meta charset="utf-8"><title>Audnext 开发与接入</title>'
            f'<meta http-equiv="refresh" content="0;url={start}"><a href="{start}">原生 API 入门</a></html>',
            encoding="utf-8")
    print(f"已生成 {len(pages)} 篇文档、{len(routes)} 个接口 · {out / 'index.html'}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="静态站点输出目录")
    build(parser.parse_args().output.resolve())
