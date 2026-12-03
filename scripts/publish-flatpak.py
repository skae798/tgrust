#!/usr/bin/env python3
"""Attach a verified bundle to its matching native release, without overwrites."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys


def gh(*args):
    return subprocess.run(
        ["gh", *args], check=True, text=True, capture_output=True,
    ).stdout


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bundle", type=Path)
    parser.add_argument("--source", required=True)
    parser.add_argument("--build", required=True, type=int)
    parser.add_argument("--repo", default=os.environ.get("GH_REPO", "skae798/tgrust"))
    args = parser.parse_args()
    if not re.fullmatch(r"[0-9a-f]{40}", args.source) or args.build <= 0:
        parser.error("Expected a full source SHA and a positive build number")
    bundle = args.bundle.resolve(strict=True)
    if not bundle.is_file() or bundle.suffix != ".flatpak":
        parser.error("Expected a verified .flatpak file")
    tag = f"native-fedora45-{args.build}-{args.source[:12]}"

    def release():
        result = json.loads(gh("api", f"repos/{args.repo}/releases/tags/{tag}"))
        if result["tag_name"] != tag or result["target_commitish"] != args.source:
            raise ValueError("The native release does not match the bundle's source")
        return {asset["name"]: asset for asset in result["assets"]}

    assets = release()
    checksum = bundle.with_name(bundle.name + ".sha256")
    contents = f"{digest(bundle)}  {bundle.name}\n"
    try:
        with checksum.open("x", encoding="utf-8") as stream:
            stream.write(contents)
    except FileExistsError:
        if checksum.read_text(encoding="utf-8") != contents:
            raise ValueError("Existing checksum differs; it was not overwritten") from None
    files = [bundle, checksum]

    def matches(path, asset):
        return (
            asset["size"] == path.stat().st_size
            and asset.get("digest") == "sha256:" + digest(path)
        )

    pending = []
    for path in files:
        asset = assets.get(path.name)
        if asset is None:
            pending.append(path)
        elif not matches(path, asset):
            raise ValueError(f"Published asset {path.name} differs; no overwrite attempted")
    if pending:
        gh("release", "upload", tag, "--repo", args.repo, *map(str, pending))
        assets = release()
    for path in files:
        if path.name not in assets or not matches(path, assets[path.name]):
            raise ValueError(f"Published asset {path.name} failed size/SHA-256 verification")
    print(f"Verified Flatpak and checksum in {tag}.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        print(f"Flatpak publication failed: {error}", file=sys.stderr)
        raise SystemExit(1) from None
