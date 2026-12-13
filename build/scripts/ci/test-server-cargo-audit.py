#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Exercise the actual server policy offline, independent of the current advisory feed."""

from datetime import date
from pathlib import Path
import runpy
import unittest

policy = runpy.run_path(str(Path(__file__).with_name("verify-server-cargo-audit.py")))


class ServerAuditTests(unittest.TestCase):
    def setUp(self):
        self.package = {"name": "example", "version": "1.0.0", "checksum": "a" * 64, "source": policy["CRATES_IO"]}
        self.packages = [self.package, {"name": "reader", "dependencies": ["example 1.0.0"]},
                         {"name": "other", "dependencies": ["example 2.0.0"]}]
        self.review = {"id": "RUSTSEC-2026-0001", "category": "unmaintained", "package": "example",
                       "version": "1.0.0", "parents": ["reader"], "owner": "pdf-export",
                       "reason": "Bundled document tables", "action": "Upgrade reader",
                       "reviewed": date(2026, 12, 1), "expires": date(2027, 1, 1)}
        self.entry = {"kind": "unmaintained", "package": self.package,
                      "advisory": {"id": self.review["id"], "package": "example", "informational": "unmaintained"}}
        self.vulnerability = {"package": self.package, "advisory": dict(self.entry["advisory"], informational=None)}
        self.report = {
            "database": {"advisory-count": 10, "last-commit": "b" * 40, "last-updated": "2026-12-01T04:30:00Z"},
            "settings": {"target_arch": [], "target_os": [], "severity": None, "ignore": [],
                         "informational_warnings": ["unmaintained", "unsound", "notice"]},
            "lockfile": {"dependency-count": len(self.packages)},
            "vulnerabilities": {"found": False, "count": 0, "list": []},
            "warnings": {"unmaintained": [self.entry]},
        }

    def classify(self, status=0, today=date(2026, 12, 2)):
        return policy["classify"](self.report, status, self.packages, {"review": [self.review]}, today)

    def test_exact_review_and_new_consumers(self):
        self.assertEqual(self.classify()["monitored"][0]["parents"], ["reader"])
        self.package["version"] = "2.0.0"
        self.assertTrue(self.classify()["blocked"])
        self.package["version"] = "1.0.0"
        self.packages[-1]["dependencies"] = ["example"]
        self.assertIn("other", self.classify()["blocked"][0]["parents"])

    def test_maintenance_review_cannot_cover_a_security_finding(self):
        self.report["vulnerabilities"] = {"found": True, "count": 1, "list": [self.vulnerability]}
        result = self.classify(status=1)
        self.assertEqual(result["blocked"][0]["category"], "vulnerability")
        self.assertEqual(len(result["monitored"]), 1)

    def test_git_fork_keeps_upstream_reviews_and_new_advisories_visible(self):
        baseline = policy["CHRONO_BASELINE"]
        source = policy["SOURCE"]
        git = {"name": "chrono", "version": source["CHRONO_FORK_VERSION"], "source": source["CHRONO_SOURCE"]}
        self.assertEqual(baseline["version"], source["CHRONO_UPSTREAM_VERSION"])
        bridge = dict(git, version=source["CHRONO_BRIDGE_VERSION"], dependencies=["chrono " + git["version"]])
        packages = [git, bridge, {"name": "reader", "dependencies": [f"chrono {git['version']} ({git['source']})"]},
                    {"name": "legacy", "dependencies": ["chrono " + bridge["version"]]}]
        review = dict(self.review, package="chrono", version=baseline["version"], parents=["legacy", "reader"])
        entry = dict(self.entry, package=baseline, advisory=dict(self.entry["advisory"], package="chrono"))
        raw = dict(self.report, warnings={}, lockfile={"dependency-count": len(packages)})
        upstream = dict(self.report, warnings={"unmaintained": [entry]}, lockfile={"dependency-count": 1})
        result = policy["classify"](raw, 0, packages, {"review": [review]}, date(2026, 12, 2), (upstream, 0))
        self.assertEqual(result["monitored"][0]["upstream_baseline_for"], git["source"])
        self.assertEqual(result["monitored"][0]["version"], baseline["version"])
        self.assertEqual(result["monitored"][0]["fork_version"], git["version"])
        self.assertFalse(result["retired"])
        self.assertEqual(result["monitored"][0]["parents"], ["legacy", "reader"])
        self.assertEqual(result["monitored"][0]["bridge_version"], bridge["version"])
        vulnerability = {"package": baseline, "advisory": dict(entry["advisory"], informational=None)}
        upstream["vulnerabilities"] = {"found": True, "count": 1, "list": [vulnerability]}
        result = policy["classify"](raw, 0, packages, {"review": [review]}, date(2026, 12, 2), (upstream, 1))
        self.assertEqual(result["blocked"][0]["category"], "vulnerability")

    def test_review_expires_until_fixed(self):
        self.review["category"] = "vulnerability"
        self.report["warnings"] = {}
        self.report["vulnerabilities"] = {"found": True, "count": 1, "list": [self.vulnerability]}
        with self.assertRaises(ValueError):
            self.classify(status=1)
        self.review["expires"] = date(2026, 12, 15)
        self.assertTrue(self.classify(status=1)["monitored"])
        self.assertTrue(self.classify(status=1, today=self.review["expires"])["blocked"])
        self.report["vulnerabilities"] = {"found": False, "count": 0, "list": []}
        result = self.classify(today=self.review["expires"])
        self.assertFalse(result["blocked"] or result["monitored"])
        self.assertEqual(result["retired"][0]["id"], self.review["id"])

    def test_scanner_errors_and_filtered_reports_block_even_with_known_warnings(self):
        with self.assertRaises(ValueError):
            self.classify(status=1)
        with self.assertRaises(ValueError):
            self.classify(today=date(2027, 4, 1))
        self.report["database"]["advisory-count"] = 0
        with self.assertRaises(ValueError):
            self.classify()
        self.report["database"]["advisory-count"] = 10
        self.report["settings"]["ignore"] = [self.review["id"]]
        with self.assertRaises(ValueError):
            self.classify()


if __name__ == "__main__":
    unittest.main()
