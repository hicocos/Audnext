"""Check the Rust workspace and local integrations without using an existing database."""
import argparse
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

from backend_support import FFMPEG, FFPROBE, REPO


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release", action="store_true", help="use optimized server binaries for integrations")
    parser.add_argument("--long", action="store_true", help="include large catalog, playback and scanner runs")
    parser.add_argument("--skip-edge", action="store_true", help="omit only the Nginx HTTPS test")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Python assertions must be enabled")
    if not FFMPEG or not FFPROBE:
        parser.error("set AB_FFMPEG and AB_FFPROBE or add ffmpeg and ffprobe to PATH")
    if not args.skip_edge and not all(shutil.which(tool) for tool in ("nginx", "openssl")):
        parser.error("nginx and openssl are required for HTTPS coverage. Use --skip-edge to omit it.")
    os.chdir(REPO)
    env = os.environ.copy()
    env.pop("SCAN_LONG_TRACKS", None)
    if args.long:
        env["SCAN_LONG_TRACKS"] = "4096"
        env.setdefault("SCAN_SOURCE_TRACKS", "10001")
        env.setdefault("SCAN_EXTRA_ENTRIES", "200001")
    target = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version=1"]))["target_directory"]
    env["SCAN_TEST_BIN"] = str(Path(target) / ("release" if args.release else "debug"))

    def check(*command):
        print("+", *command, flush=True)
        subprocess.run(command, env=env, check=True)

    check("cargo", "fmt", "--all", "--", "--check")
    check("cargo", "clippy", "--locked", "--workspace", "--all-targets", "--", "-D", "warnings")
    check("cargo", "build", "--locked", "--workspace", *(["--release"] if args.release else []))
    suites = ["database", "http_runtime", "supervisor", "worker", "operations", "job_history", "geetest", "email_filter", "membership_rewards",
              "catalog", "entity_avatars", "plugin_packages", "telegram", "telegram_community", "abs_reader", "abs_compat", "playback", "derived_media", "abs_import", "scan_recognition", "thumbnails", "library_limits", "source_scan", "scan_resilience", "scan_automation"]
    if not args.skip_edge:
        suites.append("media_edge")
    large = {"library_limits": ["--long"], "telegram": ["--long"],
             "catalog": ["--books", "12000", "--tracks", "6", "--runs", "9", "--clients", "4", "--mixed"],
             "abs_import": ["--books", "880"],
             "playback": ["--tracks", "20001", "--runs", "9", "--open-runs", "4"]}
    for suite in suites:
        options = large.get(suite, []) if args.long else []
        check(sys.executable, Path(__file__).with_name(suite + ".py"), *options)
    print(f"Backend checks passed ({len(suites)} suites)")


if __name__ == "__main__":
    main()
