"""Scheduler manifest regressions; run with Python 3.11+ without Cargo."""

from pathlib import Path
import tomllib
import unittest


MANIFEST = Path(__file__).resolve().parents[1] / "Cargo.toml"


class SchedulerFeatureBoundary(unittest.TestCase):
    def setUp(self):
        self.manifest = tomllib.loads(MANIFEST.read_text())

    def test_no_legacy_features(self):
        dream = tomllib.loads((MANIFEST.parent.parent / "dream/Cargo.toml").read_text())
        for data in (self.manifest, dream):
            with self.subTest(package=data["package"]["name"]):
                self.assertFalse({"standalone", "dream", "napcat"}.intersection(data.get("features", {})))

    def test_no_compatibility_targets(self):
        targets = {target["name"] for target in self.manifest.get("test", [])}
        self.assertNotIn("dream_compatibility", targets)
        for path in ("tests/dream_compatibility.rs", "src/dream_service.rs",
                     "src/consolidator.rs", "../dream/src/standalone.rs"):
            self.assertFalse((MANIFEST.parent / path).exists(), path)


if __name__ == "__main__":
    unittest.main()
