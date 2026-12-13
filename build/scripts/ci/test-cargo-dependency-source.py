#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later

import importlib.util
from pathlib import Path
import unittest
import sys
from unittest.mock import patch

sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("source_policy", Path(__file__).with_name("verify-cargo-dependency-source.py"))
policy = importlib.util.module_from_spec(spec)
spec.loader.exec_module(policy)


class SourcePolicyTests(unittest.TestCase):
    def test_chrono_pin_rejects_source_drift_and_archive_support(self):
        pin = {"git": policy.CHRONO_GIT, "rev": policy.CHRONO_REV}
        legacy = dict(pin, version="=" + policy.CHRONO_BRIDGE_VERSION.split("+")[0])
        direct = dict(pin, version="=" + policy.CHRONO_FORK_VERSION)
        manifest = {"workspace": {"dependencies": {"chrono": direct}}, "patch": {"crates-io": {"chrono": legacy}}}
        core = {"name": "chrono", "version": policy.CHRONO_FORK_VERSION, "source": policy.CHRONO_SOURCE}
        bridge = dict(core, version=policy.CHRONO_BRIDGE_VERSION, dependencies=["chrono " + core["version"]])
        registry = dict(core, source="registry+https://github.com/rust-lang/crates.io-index")
        pair = [core, bridge]
        policy.verify_chrono(manifest, {"package": pair})
        for packages in ([core], [bridge], [registry, bridge], [*pair, registry],
                         [core, dict(bridge, dependencies=[])], [core, dict(bridge, source="git+elsewhere")],
                         [core, dict(bridge, dependencies=[*bridge["dependencies"], "other"])],
                         [*pair, {"name": "rkyv"}]):
            with self.subTest(packages=packages), self.assertRaises(ValueError):
                policy.verify_chrono(manifest, {"package": packages})
        for spec in (direct, legacy):
            with self.subTest(version=spec["version"]), self.assertRaises(ValueError):
                with patch.dict(spec, {"rev": "a" * 40}):
                    policy.verify_chrono(manifest, {"package": pair})

    def test_osv_uses_registry_ancestor_for_a_reachable_chrono_fork(self):
        graph = {"resolve": {"nodes": [{"id": "fork"}]}, "packages": [
            {"id": "fork", "name": "chrono", "version": policy.CHRONO_FORK_VERSION, "source": policy.CHRONO_SOURCE}]}
        graph["packages"].append(dict(graph["packages"][0], id="bridge", version=policy.CHRONO_BRIDGE_VERSION))
        graph["resolve"]["nodes"].append({"id": "bridge"})
        advisory = {"id": "GHSA-test-test-test", "affected": [
            {"package": {"name": "chrono", "ecosystem": "crates.io"}}]}
        with patch.object(policy, "metadata", return_value=graph), patch.object(policy, "osv") as osv:
            osv.return_value = {"results": [{"vulns": [{"id": advisory["id"]}]}]}
            _, findings = policy.verify_security_targets([Path("Cargo.toml")], [advisory])
            self.assertEqual(osv.call_args.args[1]["queries"], [
                {"package": {"name": "chrono", "ecosystem": "crates.io"},
                 "version": policy.CHRONO_UPSTREAM_VERSION}])
            self.assertTrue(findings)
            graph["packages"][0]["source"] = "git+https://example.org/unreviewed"
            with self.assertRaises(ValueError):
                policy.verify_security_targets([Path("Cargo.toml")], [advisory])

    def test_target_build_dev_and_renamed_consumers(self):
        manifest = {"dependencies": {"renamed": {"workspace": True}, "local": "1"},
                    "dev-dependencies": {"test": {"workspace": True}},
                    "target": {"cfg(windows)": {"build-dependencies": {"win": {"workspace": True}}}}}
        self.assertEqual(policy.inherited_names(manifest), {"renamed", "test", "win"})

    def test_security_fix_uses_resolved_version_and_excludes_unreachable_lock_metadata(self):
        graph = {"resolve": {"nodes": [{"id": "selected"}]}, "packages": [
            {"id": "selected", "name": "jwt", "version": "10.4.0", "source": "registry+crates.io"},
            {"id": "optional", "name": "jwt", "version": "9.3.1", "source": "registry+crates.io"}]}
        advisories = [{"id": "GHSA-test-test-test", "affected": [
            {"package": {"name": "jwt", "ecosystem": "crates.io"}}]}]
        with patch.object(policy, "metadata", return_value=graph), patch.object(policy, "osv") as osv:
            osv.return_value = {"results": [{}]}
            packages, findings = policy.verify_security_targets([Path("Cargo.toml")], advisories)
            self.assertEqual(packages, [("jwt", "10.4.0")])
            self.assertEqual(findings, [])
            self.assertEqual(osv.call_args.args[1]["queries"][0]["version"], "10.4.0")
            osv.return_value = {"results": [{"vulns": [{"id": "GHSA-test-test-test"}]}]}
            self.assertEqual(len(policy.verify_security_targets([Path("Cargo.toml")], advisories)[1]), 1)
            osv.return_value = {"results": []}
            with self.assertRaises(ValueError):
                policy.verify_security_targets([Path("Cargo.toml")], advisories)


if __name__ == "__main__":
    unittest.main()
