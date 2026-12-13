#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Classify unfiltered cargo-audit output for the full server lock (Python 3.11+)."""

from datetime import UTC, date, datetime
import json
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tomllib

SERVER = Path(__file__).resolve().parents[3] / "server"
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
IDENTITY = ("id", "category", "package", "version")
REVIEW_DAYS = {"unmaintained": 90, "vulnerability": 14}
SOURCE = runpy.run_path(str(Path(__file__).with_name("verify-cargo-dependency-source.py")))
CHRONO_BASELINE = {
    "name": "chrono", "version": SOURCE["CHRONO_UPSTREAM_VERSION"], "source": CRATES_IO,
    "checksum": "5431821880927e54cba8ee9780c01a498b96e7ae3e8fc9916bdd85c073c1e8cb",
}


def audit_chrono_baseline():
    # RustSec matches by source URL. Query the published ancestor separately so
    # new crates.io advisories remain visible even after both locks move to Git.
    probe = "version = 3\n\n[[package]]\n" + "".join(
        f"{key} = {json.dumps(value)}\n" for key, value in CHRONO_BASELINE.items())
    scan = subprocess.run(["cargo", "audit", "--file", "-", "--json"], cwd=SERVER,
                          input=probe, text=True, stdout=subprocess.PIPE, timeout=180)
    return json.loads(scan.stdout), scan.returncode


def reviews(config):
    if set(config) - {"review"}:
        raise ValueError("only [[review]] entries are allowed in server/.cargo-audit.toml")
    result = {}
    for item in config.get("review", []):
        key = tuple(item[field] for field in IDENTITY)
        parents = item["parents"]
        if (set(item) != {*IDENTITY, "parents", "owner", "reason", "action", "reviewed", "expires"}
                or key in result or not re.fullmatch(r"RUSTSEC-\d{4}-\d{4}", item["id"])
                or item["category"] not in REVIEW_DAYS
                or not isinstance(parents, list) or not parents
                or not all(isinstance(p, str) and p.strip() for p in parents)
                or not all(isinstance(item[f], str) and item[f].strip()
                           for f in ("package", "version", "owner", "reason", "action"))
                or type(item["reviewed"]) is not date or type(item["expires"]) is not date
                or not 0 < (item["expires"] - item["reviewed"]).days <= REVIEW_DAYS[item["category"]]):
            raise ValueError(f"invalid or duplicate review for {key}")
        result[key] = item
    return result


def findings(report, status, package_count, today):
    database = report["database"]
    settings = report["settings"]
    vulnerabilities = report["vulnerabilities"]
    entries = vulnerabilities["list"]
    warnings = report["warnings"]
    if (not isinstance(entries, list) or not isinstance(warnings, dict) or type(vulnerabilities["count"]) is not int
            or vulnerabilities["found"] is not bool(entries) or vulnerabilities["count"] != len(entries)
            or status != int(bool(entries))):
        raise ValueError(f"incomplete cargo-audit output or unexpected scanner status {status}")
    # cargo-audit fetches on every scan and enforces RustSec's 90-day
    # freshness check. Reject stale or undated reports independently too.
    if not database["last-updated"] or not database["last-commit"]:
        raise ValueError("advisory database has no Git revision or date, a live fetch is required")
    updated = datetime.fromisoformat(database["last-updated"])
    if (type(database["advisory-count"]) is not int or database["advisory-count"] <= 0
            or not re.fullmatch(r"[a-f0-9]{40}", database["last-commit"])
            or updated.tzinfo is None or not 0 <= (today - updated.astimezone(UTC).date()).days <= 90
            or not package_count or report["lockfile"]["dependency-count"] != package_count):
        raise ValueError("stale or invalid advisory database or incomplete server lock coverage")
    if (settings["ignore"] != [] or settings["severity"] is not None
            or settings["target_arch"] != [] or settings["target_os"] != []
            or not isinstance(settings["informational_warnings"], list)
            or not {"unmaintained", "unsound", "notice"}.issubset(settings["informational_warnings"])):
        raise ValueError("filtered audit report, full server lock and all advisory categories required")
    for entry in entries:
        if entry["advisory"]["informational"] is not None:
            raise ValueError("unexpected vulnerability classification")
        yield "vulnerability", entry
    for category, group in warnings.items():
        if not isinstance(group, list) or category == "vulnerability":
            raise ValueError(f"invalid warning group {category}")
        for entry in group:
            if entry["kind"] != category or (entry.get("advisory") and entry["advisory"]["informational"] != category):
                raise ValueError(f"inconsistent warning category {category}")
            yield category, entry


def direct_parents(packages, name, version):
    # Cargo.lock omits the version when a package name is unique.
    return sorted({p["name"] for p in packages for edge in p.get("dependencies", [])
                   if edge == name or edge.split()[:2] == [name, version]})


def classify(report, status, packages, config, today, baseline=None):
    pending = reviews(config)
    result = {"monitored": [], "blocked": [], "retired": []}
    entries = [(category, entry, False) for category, entry in findings(report, status, len(packages), today)]
    if baseline is not None:
        upstream, code = baseline
        entries.extend((category, entry, True) for category, entry in findings(upstream, code, 1, today))
    elif any(p["name"] == "chrono" for p in packages):
        raise ValueError("Chrono requires an upstream baseline scan")
    for category, entry, is_baseline in entries:
        pkg = entry["package"]
        name, version = pkg["name"], pkg["version"]
        advisory = entry.get("advisory") or {}
        key = (advisory.get("id"), category, name, version)
        item = dict(zip(IDENTITY, key))
        # Reviews and checksums identify the scanned release. Consumer edges
        # belong to the separately verified Git package in the actual lock.
        if is_baseline:
            item["upstream_baseline_for"] = SOURCE["CHRONO_SOURCE"]
            item["fork_version"] = SOURCE["CHRONO_FORK_VERSION"]
            item["bridge_version"] = SOURCE["CHRONO_BRIDGE_VERSION"]
            # Treat the type bridge as an internal edge. Its external consumers
            # still count toward the upstream review and cannot disappear.
            consumers = set(direct_parents(packages, name, item["fork_version"]))
            consumers.update(direct_parents(packages, name, item["bridge_version"]))
            item["parents"] = sorted(consumers - {name})
        else:
            item["parents"] = direct_parents(packages, name, version)
        scanned = [CHRONO_BASELINE] if is_baseline else packages
        review = pending.pop(key, None)
        if not review:
            item["error"] = "Unreviewed finding. Upgrade the dependency or assess its exposure."
        elif (advisory["package"] != name or pkg["source"] != CRATES_IO
              or not any(p["name"] == name and p["version"] == version
                         and p.get("source") == CRATES_IO and p["checksum"] == pkg["checksum"]
                         for p in scanned)):
            item["error"] = "Finding does not match the reviewed crates.io package in the scanned input."
        elif not item["parents"] or set(item["parents"]) - set(review["parents"]):
            item["error"] = "Dependency path changed. Review the direct consumers."
        elif not review["reviewed"] <= today < review["expires"]:
            item["error"] = f"Review outside its validity window. Reassess with {review['owner']}."
        if review:
            item.update({k: review[k] for k in ("owner", "reason", "action", "reviewed", "expires")})
        result["blocked" if "error" in item else "monitored"].append(item)
    # Rebuild the live inventory from the current scan. A fixed advisory cannot
    # fail a later audit just because its historical review has expired.
    result["retired"] = [dict(zip(IDENTITY, key)) for key in pending]
    return result


def main(raw, status, output):
    lock = tomllib.loads((SERVER / "Cargo.lock").read_text())
    SOURCE["verify_chrono"](tomllib.loads((SERVER / "Cargo.toml").read_text()), lock)
    report = json.loads(Path(raw).read_text())
    baseline = audit_chrono_baseline()
    result = classify(report, int(status), lock["package"],
                      tomllib.loads((SERVER / ".cargo-audit.toml").read_text()), datetime.now(UTC).date(), baseline)
    if output:
        Path(output).write_text(json.dumps(result, indent=2, default=str) + "\n")
        Path(output).with_name("chrono-upstream-audit.json").write_text(json.dumps(baseline[0], indent=2) + "\n")
    for group, items in result.items():
        for item in items:
            print(f"Server Cargo {group}: {json.dumps(item, default=str)}")
    if result["blocked"]:
        print("Review server/.cargo-audit.toml and server/Cargo.lock.", file=sys.stderr)
        return 1
    print(f"Server Cargo audit passed, {len(result['monitored'])} monitored.")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(*sys.argv[1:]))
    except (OSError, KeyError, TypeError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"Server Cargo audit blocked. Invalid scanner output or policy: {error}")
