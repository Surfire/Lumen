"""Exercise the installed hook without touching the developer's Git configuration."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class PreCommitTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="lumen-hook-")
        self.addCleanup(tmp.cleanup)
        self.repo = Path(tmp.name)
        # Hooks inherit the caller's index and Git directory, including during commit.
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        self.env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        self.run_ok("git", "init", "-q")
        for path in (".githooks/pre-commit", "scripts/install-hooks.sh"):
            (self.repo / path).parent.mkdir()
            shutil.copy2(Path(__file__).resolve().parents[1] / path, self.repo / path)
        self.run_ok("git", "add", ".")
        self.commit()

    def invoke(self, *argv):
        return subprocess.run(argv, cwd=self.repo, env=self.env, text=True, capture_output=True)

    def run_ok(self, *argv):
        result = self.invoke(*argv)
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout.strip()

    def commit(self):
        return self.run_ok("git", "-c", "user.name=Test", "-c", "user.email=test@example.org",
                           "commit", "-qm", "test")

    def test_partial_commit_checks_index_and_preserves_unstaged_changes(self):
        self.run_ok("sh", "scripts/install-hooks.sh")
        self.run_ok("sh", "scripts/install-hooks.sh")
        self.assertEqual(self.run_ok("git", "config", "--get", "core.hooksPath"), ".githooks")
        path = self.repo / "scripts" / "two words.sh"
        path.write_text("if\n")
        self.run_ok("git", "add", str(path))
        path.write_text("true\n")
        self.assertNotEqual(self.invoke("git", "hook", "run", "pre-commit").returncode, 0)
        self.assertEqual(path.read_text(), "true\n")
        self.assertEqual(self.run_ok("git", "show", ":scripts/two words.sh"), "if")
        self.run_ok("git", "add", str(path))
        path.write_text("if\n")
        self.commit()
        self.assertEqual(path.read_text(), "if\n")
        (self.repo / "docs.md").write_text("docs only\n")
        self.run_ok("git", "add", "docs.md")
        self.commit()

    def test_install_preserves_existing_hooks(self):
        hook = self.repo / ".git/hooks/pre-commit"
        hook.parent.mkdir(exist_ok=True)
        hook.write_text("#!/bin/sh\nexit 0\n")
        hook.chmod(0o755)
        self.assertNotEqual(self.invoke("sh", "scripts/install-hooks.sh").returncode, 0)
        self.assertEqual(self.invoke("git", "config", "--get", "core.hooksPath").returncode, 1)
        self.run_ok("git", "config", "--local", "core.hooksPath", "other-hooks")
        self.assertNotEqual(self.invoke("sh", "scripts/install-hooks.sh").returncode, 0)
        self.assertEqual(self.run_ok("git", "config", "--get", "core.hooksPath"), "other-hooks")
