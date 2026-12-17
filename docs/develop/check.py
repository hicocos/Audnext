"""Validate the published contract examples, cross-page links and playback walkthrough."""
import hashlib
import json
from pathlib import Path
import re
import runpy
import tempfile
import unittest
from unittest.mock import Mock, patch
from urllib.parse import unquote, urlsplit

from jsonschema import Draft202012Validator, FormatChecker
from openapi_spec_validator import validate

from build import DOWNLOADS, HERE, ROOT, SPECS, build, operations


def snippets(slug):
    source = (HERE / f"{slug}.md").read_text(encoding="utf-8")
    return [json.loads(block) for block in re.findall(r"```json\n(.+?)\n```", source, re.S)]


def bodies(spec):
    for path in spec["paths"].values():
        for operation in path.values():
            if not isinstance(operation, dict) or "operationId" not in operation:
                continue
            for role, body in [("request", operation.get("requestBody", {})), *operation["responses"].items()]:
                if "$ref" in body:
                    body = spec["components"]["responses"][body["$ref"].split("/")[-1]]
                data = body.get("content", {}).get("application/json")
                if data:
                    yield operation["operationId"], role, data


class DeveloperGuide(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.specs = [json.loads((ROOT / "api" / name).read_text(encoding="utf-8")) for name in SPECS]
        cls.routes = operations(cls.specs)
        cls.json = {(name, role): data for spec in cls.specs for name, role, data in bodies(spec)}

    def test_openapi_and_examples(self):
        for spec in self.specs:
            validate(spec)
            validator = Draft202012Validator(spec, format_checker=FormatChecker())
            for name, role, data in bodies(spec):
                examples = dict(data.get("examples", {}))
                if "example" in data:
                    examples["default"] = {"value": data["example"]}
                for label, example in examples.items():
                    with self.subTest(operation=name, role=role, example=label):
                        validator.evolve(schema=data["schema"]).validate(example["value"])

    def test_guides_match_contract(self):
        login, = snippets("api")
        self.assertEqual(login, self.json["login", "request"]["example"])
        play, report = snippets("audiobookshelf")
        self.assertEqual(play, self.json["postAbsPlay", "request"]["example"])
        self.assertEqual(report, self.json["postAbsSync", "request"]["example"])
        manifest, = snippets("plugins")
        raw = self.json["inspectPluginPackage", "request"]["example"]["package"]
        self.assertEqual(manifest, json.loads(raw))
        example = ROOT / "docs/plugins/catalog-export.abplugin.json"
        spec = self.specs[0]
        schema = spec["components"]["schemas"]["PluginPackageManifest"]
        validator = Draft202012Validator(spec).evolve(schema=schema)
        for package in (manifest, json.loads(example.read_text(encoding="utf-8"))):
            validator.validate(package)
            self.assertLessEqual(len(json.dumps(package, ensure_ascii=False).encode()), 16384)

    def test_first_batch(self):
        command, position, batch = snippets("playback")
        opened = self.json["createPlaybackSession", "201"]["examples"]["twoTracks"]["value"]
        self.assertEqual(position, opened["position"])
        self.assertIn(command, [ex["value"] for ex in self.json["createPlaybackSession", "request"]["examples"].values()])
        session = opened["session"]
        event, = batch["events"]
        for key in ("device_id", "session_id", "item_id", "media_version_id"):
            self.assertEqual(event[key], session[key])
        self.assertEqual(command["device_id"], self.json["login", "200"]["example"]["device"]["device_id"])
        self.assertEqual(batch["branch_id"], session["branch_id"])
        self.assertEqual(batch["base_revision"], session["initial_base_revision"])
        self.assertEqual(event["interval_start"], session["start_position"])
        self.assertEqual(event["sequence"], 1)
        for pos in (position, event["position"]):
            tracks = opened["timeline"]["tracks"]
            track = next(t for t in reversed(tracks) if t["offset_ms"] <= pos["book_ms"])
            self.assertEqual(pos["track_id"], track["track_id"])
            self.assertEqual(pos["track_ms"] + track["offset_ms"], pos["book_ms"])
        self.assertEqual(batch, self.json["commitBatch", "request"]["examples"]["firstListen"]["value"])
        receipt = self.json["commitBatch", "200"]["examples"]["firstListen"]["value"]
        self.assertEqual(receipt, self.json["getBatchReceipt", "200"]["examples"]["firstListen"]["value"])
        digest = hashlib.sha256(json.dumps(batch, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
        self.assertEqual(receipt["request_sha256"], digest)
        self.assertEqual(receipt["event_ids"], [event["event_id"]])
        self.assertEqual(receipt["position"], event["position"])
        self.assertEqual(receipt["next_base_revision"], batch["base_revision"] + 1)

    def test_app_recovery(self):
        client = runpy.run_path(str(ROOT / "api/examples/app.py"))
        auth = self.json["login", "200"]["example"]
        book = self.json["getItem", "200"]["examples"]["app"]["value"]
        opened = self.json["createPlaybackSession", "201"]["examples"]["twoTracks"]["value"]
        site, app = Mock(), Mock()
        app.request.side_effect = [book, TimeoutError(), None]
        with self.assertRaises(TimeoutError):
            client["check_playback"](site, app, auth, book["item_id"], False)
        _, create, cancel = app.request.call_args_list
        self.assertEqual(cancel.args[0], create.args[0] + "/cancel-creation")
        self.assertEqual(cancel.kwargs, create.kwargs)

        # Losing a submission response should query its receipt first. An
        # unrelated receipt must never confirm this batch, even during close.
        app.request.reset_mock()
        app.request.side_effect = [book, opened, None, None]
        receipt = self.json["getBatchReceipt", "200"]["examples"]["firstListen"]["value"]
        site.request.side_effect = [ConnectionResetError(), receipt]
        with patch("builtins.print"), self.assertRaisesRegex(RuntimeError, "回执"):
            client["check_playback"](site, app, auth, book["item_id"], True)
        submit, lookup = site.request.call_args_list
        self.assertEqual(lookup.args[0], submit.args[0] + "/" + submit.kwargs["body"]["batch_id"])
        self.assertEqual(app.request.call_args_list[2].args[0], opened["resources"][1]["url"])
        self.assertTrue(app.request.call_args.args[0].endswith("/close"))

    def test_offline_links(self):
        with tempfile.TemporaryDirectory() as temp:
            out = Path(temp)
            build(out)
            for source, (target, _) in DOWNLOADS.items():
                self.assertEqual((ROOT / source).read_bytes(), (out / target).read_bytes())
            for html in out.rglob("*.html"):
                for href in re.findall(r'href="([^"]+)"', html.read_text(encoding="utf-8")):
                    link = urlsplit(href)
                    if link.scheme == "https":
                        continue
                    path = (html.parent / link.path).resolve() if link.path else html
                    self.assertTrue(path.is_relative_to(out) and path.is_file(), (html, href))
                    fragment = unquote(link.fragment)
                    if fragment.startswith("op-"):
                        self.assertIn(fragment[3:], self.routes.values())
                        self.assertEqual(path.parent.name, "reference")
                    elif fragment:
                        self.assertIn(f'id="{fragment}"', path.read_text(encoding="utf-8"), (html, href))


if __name__ == "__main__":
    unittest.main()
