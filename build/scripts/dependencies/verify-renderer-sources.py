#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Reject parser drift before building. See docs/dev/dependencies-resolutions.md."""
import hashlib
from pathlib import Path
import tomllib

ROOT = Path(__file__).resolve().parents[3]
LOCK = tomllib.loads((ROOT / "server/Cargo.lock").read_text())["package"]
PATCHES = tomllib.loads((ROOT / "server/Cargo.toml").read_text())["patch"]["crates-io"]


def require(ok, detail):
    if not ok:
        raise SystemExit(f"Renderer dependencies: {detail}")


def package(name):
    matches = [p for p in LOCK if p["name"] == name]
    require(len(matches) == 1, f"expected one {name} in the lock")
    return matches[0]


def check_patch(name, directory, version, digest):
    path = ROOT / "vendor/cargo" / directory
    require(PATCHES[name] == {"path": f"../vendor/cargo/{directory}"}, f"{name} patch moved")
    pkg = package(name)
    require("source" not in pkg and pkg["version"] == version, f"{name} patch inactive")
    h = hashlib.sha256()
    require(not path.is_symlink(), f"unexpected symlink {path}")
    for file in sorted(path.rglob("*")):
        require(not file.is_symlink(), f"unexpected symlink {file}")
        if file.is_file():
            h.update(file.relative_to(path).as_posix().encode() + b"\0")
            h.update(hashlib.sha256(file.read_bytes()).digest())
    require(h.hexdigest() == digest, f"review {directory} source changes (digest {h.hexdigest()})")


# The specification, converter and parser must agree on every command.
for name, checksum in {
    "mitex": "81f1eb466efdd212fe624f8bf24083f21d582f2d08e3b879bc4a059b25969d6c",
    "mitex-parser": "1a42a2f86c46d250802262387dfb1d6bb18affd2d99328bbe4dbd12ce294c3a4",
    "mitex-glob": "c3074187856f137e3392e906daefa2fdc993175d1c7d55ff1348e3bb9321d415",
}.items():
    pkg = package(name)
    require(pkg["version"] == "0.2.4" and pkg.get("checksum") == checksum
            and pkg.get("source") == "registry+https://github.com/rust-lang/crates.io-index",
            f"requalify {name} with the command table")
check_patch("mitex-lexer", "mitex-lexer", "0.2.4",
            "9225ff0703241312ccfd1938b235a3afca4d60ad8270185c7e07cbf945c3b0ba")
check_patch("mitex-spec", "mitex-spec", "0.2.4",
            "cd90c1ec82ffd0f30a5dbbb4e4f3ff239401197f045152d3914d48287605f768")
check_patch("mitex-spec-gen", "mitex-spec-gen", "0.2.4",
            "a499f26d3de38598b1f1d9a2c51bbf559054bcf8f7748f8e3a9cd01cedb6bdde")
check_patch("syntect", "syntect", "5.3.0",
            "0c977d23166d9134109e8cb1df6435c527d7a58377128fb57778e5f81e09a72d")
check_patch("serde_yaml", "typst-yaml", "0.9.34+myoxus.1",
            "b8dc77a1a5e363e9e675d10229929f9c893a5d80bf4325f86d6d217d0c7109bb")
parents = {(p["name"], p["version"]) for p in LOCK if "serde_yaml" in p.get("dependencies", [])}
require(parents == {("hayagriva", "0.10.1"), ("typst-library", "0.15.1")},
        f"reassess YAML API compatibility and bridge retirement for {sorted(parents)}")
require(package("serde_yaml")["dependencies"] == ["yaml_serde"], "unexpected YAML implementation")
retired = {"unsafe-libyaml", "bincode", "fxhash", "rkyv", "chrono-tz"} & {p["name"] for p in LOCK}
require(not retired, f"retired dependencies returned: {sorted(retired)}")
print("Verified MiTeX and Syntect runtime sources, Typst YAML consumers and removed dependencies")
