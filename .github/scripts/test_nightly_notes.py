import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).resolve().with_name("nightly_notes.py")


class NightlyNotesTest(unittest.TestCase):
    def test_release_boundaries(self):
        with tempfile.TemporaryDirectory() as directory:
            def git(*args):
                return subprocess.check_output(["git", *args], cwd=directory, text=True).strip()

            def notes(tag):
                return subprocess.check_output(
                    [sys.executable, SCRIPT, tag, git("rev-parse", "HEAD")],
                    cwd=directory,
                    env=dict(os.environ, GITHUB_SERVER_URL="https://example.org", GITHUB_REPOSITORY="org/repo"),
                    text=True,
                )

            shutil.copy(SCRIPT.parents[2] / "release-please-config.json", directory)
            git("init", "-q")
            git("config", "user.name", "Test")
            git("config", "user.email", "test@example.org")
            git("commit", "--allow-empty", "-qm", "feat(app): first feature")
            self.assertIn("first feature", notes("nightly-first"))
            git("tag", "v1.0.0")
            git("commit", "--allow-empty", "-qm", "fix(app): first correction")
            git("tag", "nightly-first")
            first = notes("nightly-first")
            self.assertIn("Changes since v1.0.0]", first)
            self.assertIn("### Bug Fixes", first)
            self.assertNotIn("first feature", first)
            git("commit", "--allow-empty", "-qm", "perf(app): faster loading")
            second = notes("nightly-second")
            self.assertIn("Changes since nightly-first]", second)
            self.assertIn("### Performance Improvements", second)
            self.assertNotIn("first correction", second)
