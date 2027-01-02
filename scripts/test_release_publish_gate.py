#!/usr/bin/env python3
"""Offline regression tests for Lumen release dry-run isolation and dual-signature publish gate.

All tests run strictly inside temporary directories using ephemeral ECDSA P-256 keys and
fake external command shims (gh, git, curl, notarytool, security). Zero network access,
zero production credentials, zero Keychain/TCC/app mutations.
"""

from __future__ import annotations

import hashlib
import importlib.util
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import unittest

try:
    import yaml
except ModuleNotFoundError:
    yaml = None

REPO_ROOT = pathlib.Path(__file__).resolve().parents[1]
WORKFLOWS_DIR = REPO_ROOT / ".github/workflows"
WORKFLOW_PATH = WORKFLOWS_DIR / "release.yml"
PAGES_WORKFLOW_PATH = WORKFLOWS_DIR / "pages.yml"
READINESS_SCRIPT = REPO_ROOT / "scripts/check-release-readiness.py"
FEED_SCRIPT = REPO_ROOT / "scripts/publish-update-feed.py"
PACKAGE_SCRIPT = REPO_ROOT / "scripts/package-release.sh"
# Only these jobs may request write scopes. An omitted job policy inherits
# the workflow default, while an explicit job policy replaces it entirely.
JOB_WRITES = {
    ("pages.yml", "deploy"): {"pages", "id-token"},
    ("release.yml", "publish"): {"contents", "id-token", "attestations"},
}


def check_workflow_permissions(name: str, text: str) -> list[str]:
    workflow = yaml.safe_load(text)
    errors = []
    default = workflow.get("permissions")

    def check(where: str, permissions: object, required: set[str]) -> None:
        if not isinstance(permissions, dict):
            errors.append(f"{name}/{where}: expected explicit permission scopes, got {permissions!r}")
            return
        writes = {k for k, v in permissions.items() if v == "write"}
        if writes != required:
            errors.append(f"{name}/{where}: expected writes {sorted(required)}, got {sorted(writes)}")
        for scope, level in permissions.items():
            if level not in ("none", "read", "write"):
                errors.append(f"{name}/{where}: invalid permission {scope}: {level}")

    check("workflow", default, set())
    for job, config in workflow["jobs"].items():
        check(job, config.get("permissions", default), JOB_WRITES.get((name, job), set()))
    return errors


def _load_module(name: str, path: pathlib.Path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


READINESS = _load_module("test_release_readiness_mod", READINESS_SCRIPT)
FEED = _load_module("test_publish_feed_mod", FEED_SCRIPT)


def _extract_step_block(workflow_text: str, step_name: str) -> str:
    """Extract a single step block (starting at `- name: <step_name>`) from release.yml."""
    marker = f"      - name: {step_name}\n"
    start = workflow_text.find(marker)
    if start < 0:
        raise AssertionError(f"Step not found in release.yml: {step_name!r}")
    rest = workflow_text[start + len(marker) :]
    m_next = re.search(r"(?m)^(?:      - name: |  [a-zA-Z0-9_-]+:)", rest)
    return workflow_text[start : start + len(marker) + (m_next.start() if m_next else len(rest))]


def _extract_step_run(workflow_text: str, step_name: str) -> str:
    block = _extract_step_block(workflow_text, step_name)
    m = re.search(r"(?ms)^        run:\s*\|\n(.*)", block)
    if not m:
        raise AssertionError(f"Step {step_name!r} has no multiline run block")
    lines = m.group(1).splitlines()
    dedented: list[str] = []
    for line in lines:
        if line.startswith("          "):
            dedented.append(line[10:])
        elif line == "":
            dedented.append("")
        else:
            break
    return "\n".join(dedented) + "\n"


def _extract_step_if(workflow_text: str, step_name: str) -> str:
    block = _extract_step_block(workflow_text, step_name)
    m = re.search(r"(?m)^        if:\s*(.+)$", block)
    if not m:
        raise AssertionError(f"Step {step_name!r} has no if: condition")
    return m.group(1).strip()


def _extract_job_header(workflow_text: str, job_name: str) -> str:
    marker = f"\n  {job_name}:\n"
    start = workflow_text.find(marker)
    if start < 0:
        raise AssertionError(f"Job not found in release.yml: {job_name!r}")
    rest = workflow_text[start + len(marker) :]
    m_steps = re.search(r"(?m)^    steps:\s*$", rest)
    return rest[: m_steps.start()] if m_steps else rest


def _eval_gh_if(expr: str, *, event_name: str, allow_unsigned: bool, signed: bool = False) -> bool:
    """Evaluate the narrow GitHub Actions boolean expressions used in release.yml."""
    raw = expr.strip()
    if raw.startswith("${{") and raw.endswith("}}"):
        raw = raw[3:-2].strip()
    raw = raw.replace("github.event_name", repr(event_name))
    raw = raw.replace("inputs.allow_unsigned_update_feed", "True" if allow_unsigned else "False")
    raw = raw.replace("steps.meta.outputs.signed", repr("true" if signed else "false"))
    raw = raw.replace("&&", " and ").replace("||", " or ")
    raw = re.sub(r"!(?!=)", " not ", raw)
    return bool(eval(raw, {"__builtins__": {}}, {"always": lambda: True}))


def _write_sha256sums(assets_dir: pathlib.Path, names: list[str] | None = None) -> None:
    if names is None:
        targets = sorted(
            (p for p in assets_dir.iterdir() if p.name != "SHA256SUMS.txt" and p.is_file() and not p.is_symlink()),
            key=lambda p: p.name,
        )
    else:
        targets = [assets_dir / n for n in names]
    lines = []
    for p in targets:
        digest = hashlib.sha256(p.read_bytes()).hexdigest()
        lines.append(f"{digest}  {p.name}\n")
    (assets_dir / "SHA256SUMS.txt").write_text("".join(lines), encoding="utf-8")


def _install_write_shims(bin_dir: pathlib.Path, log_file: pathlib.Path) -> None:
    bin_dir.mkdir(parents=True, exist_ok=True)
    for tool in ("gh", "git", "curl", "notarytool", "xcrun", "security"):
        shim = bin_dir / tool
        shim.write_text(
            "#!/usr/bin/env python3\n"
            "import json, sys\n"
            f"with open({str(log_file)!r}, 'a', encoding='utf-8') as fh:\n"
            f"    fh.write(json.dumps({{'tool': {tool!r}, 'args': sys.argv[1:]}}) + '\\n')\n"
            "sys.exit(0)\n",
            encoding="utf-8",
        )
        shim.chmod(0o755)
    shasum_shim = bin_dir / "shasum"
    shasum_shim.write_text(
        "#!/usr/bin/env python3\n"
        "import hashlib, pathlib, sys\n"
        "if '-c' in sys.argv:\n"
        "    sums = pathlib.Path(sys.argv[sys.argv.index('-c') + 1]).read_text(encoding='utf-8').splitlines()\n"
        "    for line in sums:\n"
        "        digest, name = line.split('  ', 1)\n"
        "        actual = hashlib.sha256(pathlib.Path(name).read_bytes()).hexdigest()\n"
        "        if actual != digest:\n"
        "            sys.exit(1)\n"
        "sys.exit(0)\n",
        encoding="utf-8",
    )
    shasum_shim.chmod(0o755)


def _read_shim_calls(log_file: pathlib.Path) -> list[dict[str, object]]:
    if not log_file.exists():
        return []
    return [json.loads(line) for line in log_file.read_text(encoding="utf-8").splitlines() if line.strip()]


class ReleasePublishGateTests(unittest.TestCase):
    def setUp(self) -> None:
        self.workflow = WORKFLOW_PATH.read_text(encoding="utf-8")
        self.tmp = tempfile.TemporaryDirectory(prefix="lumen-pubgate-test-")
        self.addCleanup(self.tmp.cleanup)
        self.root = pathlib.Path(self.tmp.name)

        self.good_key = self.root / "good-p256.pem"
        self.other_key = self.root / "other-p256.pem"
        FEED._run_openssl(["ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", str(self.good_key)])
        FEED._run_openssl(["ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", str(self.other_key)])
        _, self.good_pub = FEED.derive_p256_pubkey(self.good_key)
        _, self.other_pub = FEED.derive_p256_pubkey(self.other_key)

    def _make_signed_assets(
        self,
        subdir: str,
        *,
        mac_version: str = "0.14.0-rc.1",
        win_version: str = "0.14.0-rc.1",
        key_file: pathlib.Path | None = None,
        pubkey_pem: str | None = None,
    ) -> pathlib.Path:
        assets_dir = self.root / subdir
        assets_dir.mkdir(parents=True, exist_ok=True)
        key = key_file or self.good_key
        pub = pubkey_pem or self.good_pub

        mac_manifest = {
            "version": mac_version,
            "build": "87",
            "sha256": "a" * 64,
            "url": f"https://github.com/Surfire/Lumen/releases/download/v{mac_version}/Lumen-macos-universal.zip",
            "notes": f"Lumen v{mac_version}",
        }
        win_manifest = {
            "version": win_version,
            "build": "87",
            "url": f"https://github.com/Surfire/Lumen/releases/download/v{win_version}/Lumen-{win_version}-win64-setup.exe",
            "sha256": "b" * 64,
            "size": 123456,
            "notes": f"Lumen {win_version} for Windows",
            "portable": {
                "url": f"https://github.com/Surfire/Lumen/releases/download/v{win_version}/Lumen-{win_version}-win64-portable.zip",
                "sha256": "c" * 64,
                "size": 654321,
            },
        }
        mac_bytes = (json.dumps(mac_manifest, indent=2) + "\n").encode("utf-8")
        win_bytes = (json.dumps(win_manifest, indent=2) + "\n").encode("utf-8")
        (assets_dir / "lumen-update.json").write_bytes(mac_bytes)
        (assets_dir / "lumen-update.json.sig").write_text(FEED.sign_bytes(mac_bytes, key, pub), encoding="utf-8")
        (assets_dir / "lumen-update-windows.json").write_bytes(win_bytes)
        (assets_dir / "lumen-update-windows.json.sig").write_text(FEED.sign_bytes(win_bytes, key, pub), encoding="utf-8")
        _write_sha256sums(assets_dir)
        return assets_dir

    def test_workflow_permissions_and_contract_checks(self) -> None:
        self.assertEqual(READINESS.check_update_signing_contract(workflow_text=self.workflow), [])

        top = self.workflow.split("\njobs:", 1)[0]
        self.assertIn("contents: read", top)
        self.assertNotIn("contents: write", top)

        mac_header = _extract_job_header(self.workflow, "build-macos")
        win_header = _extract_job_header(self.workflow, "build-windows")
        pub_header = _extract_job_header(self.workflow, "publish")
        self.assertNotIn("contents: write", mac_header)
        self.assertNotIn("contents: write", win_header)
        self.assertIn("contents: write", pub_header)
        self.assertEqual(
            re.search(r"(?m)^    if:\s*(.+)$", pub_header).group(1).strip(),
            "${{ github.event_name != 'workflow_dispatch' || !inputs.allow_unsigned_update_feed }}",
        )

        # Mutated workflows MUST be caught by check_update_signing_contract().
        bad_top_perm = self.workflow.replace("  contents: read\n", "  contents: write\n", 1)
        self.assertTrue(any("top-level permissions" in e for e in READINESS.check_update_signing_contract(workflow_text=bad_top_perm)))

        bad_pub_if = self.workflow.replace(
            "  publish:\n    if: ${{ github.event_name != 'workflow_dispatch' || !inputs.allow_unsigned_update_feed }}\n",
            "  publish:\n",
            1,
        )
        self.assertTrue(any("dry-run exclusion" in e for e in READINESS.check_update_signing_contract(workflow_text=bad_pub_if)))

        bad_pub_perm = self.workflow.replace("    permissions:\n      contents: write\n", "", 1)
        self.assertTrue(any("contents: write" in e for e in READINESS.check_update_signing_contract(workflow_text=bad_pub_perm)))

        bad_order = self.workflow.replace(
            "      - name: Verify signed release manifests before publishing\n",
            "      - name: Verify signed release manifests before publishing\n        continue-on-error: true\n",
            1,
        )
        self.assertTrue(any("continue-on-error" in e for e in READINESS.check_update_signing_contract(workflow_text=bad_order)))

    @unittest.skipIf(yaml is None, "PyYAML not installed")
    def test_provenance_covers_verified_assets_and_same_source_builds_only(self) -> None:
        jobs = yaml.safe_load(self.workflow)["jobs"]
        for name in ("build-macos", "build-windows"):
            job = jobs[name]
            self.assertEqual(job["outputs"]["source_sha"], "${{ steps.source.outputs.commit }}")
            checkout = next(s for s in job["steps"] if s.get("id") == "source")
            self.assertTrue(checkout["uses"].startswith("actions/checkout@"))

        steps = jobs["publish"]["steps"]
        names = [step["name"] for step in steps]
        verify = names.index("Verify signed release manifests before publishing")
        attest = names.index("Generate build provenance attestations")
        self.assertLess(verify, attest)
        self.assertLess(attest, names.index("Publish GitHub Release"))
        self.assertRegex(steps[attest]["uses"], r"^actions/attest@[0-9a-f]{40}$")
        self.assertEqual(steps[attest]["with"], {"subject-path": "release-assets/*"})

        guard = names.index("Verify release source commits")
        self.assertLess(guard, names.index("Sign update manifests (ECDSA P-256)"))
        for i in (guard, attest):
            self.assertNotIn("if", steps[i])
            self.assertNotIn("continue-on-error", steps[i])
        for mac, win, valid in (("a", "a", True), ("b", "a", False), ("a", "b", False)):
            with self.subTest(mac=mac, win=win):
                env = dict(GITHUB_SHA="a", MAC_SHA=mac, WIN_SHA=win)
                proc = subprocess.run(["bash", "-eu", "-c", steps[guard]["run"]], env=env, capture_output=True)
                self.assertEqual(proc.returncode, 0 if valid else 1)

    def test_dry_run_isolation_with_and_without_secrets(self) -> None:
        meta_script = _extract_step_run(self.workflow, "Prepare release notes and signing mode")
        pkg_script = _extract_step_run(self.workflow, "Package macOS release artifacts")
        import_if = _extract_step_if(self.workflow, "Import Developer ID certificate and setup notarytool (Path A)")
        cleanup_if = _extract_step_if(self.workflow, "Cleanup temporary signing material")
        upload_mac_if = _extract_step_if(self.workflow, "Upload macOS release artifacts")
        upload_win_if = _extract_step_if(self.workflow, "Upload Windows release artifacts")
        pub_header = _extract_job_header(self.workflow, "publish")
        pub_if = re.search(r"(?m)^    if:\s*(.+)$", pub_header).group(1).strip()

        # Verify package-release.sh strictly gates signing/notarytool behind ALLOW_UNSIGNED != 1.
        pkg_src = PACKAGE_SCRIPT.read_text(encoding="utf-8")
        self.assertIn("unset LUMEN_SIGN_IDENTITY LUMEN_SIGN_KEYCHAIN LUMEN_NOTARY_PROFILE", pkg_src)
        self.assertIn('if [ "$ALLOW_UNSIGNED" != "1" ] && [ -n "${LUMEN_NOTARY_PROFILE:-}" ]; then', pkg_src)

        for label, has_secrets in (("with_secrets", True), ("without_secrets", False)):
            with self.subTest(case=label):
                case_dir = self.root / f"dryrun-{label}"
                case_dir.mkdir(parents=True, exist_ok=True)
                gh_out = case_dir / "github_output"
                gh_out.write_text("", encoding="utf-8")
                bin_dir = case_dir / "bin"
                shim_log = case_dir / "shim.log"
                _install_write_shims(bin_dir, shim_log)

                secret_val = "true" if has_secrets else "false"
                env = {
                    "PATH": f"{bin_dir}:{os.environ.get('PATH', '')}",
                    "GITHUB_OUTPUT": str(gh_out),
                    "GITHUB_REF_NAME": "v0.14.0-rc.1",
                    "INPUT_TAG": "v0.14.0-rc.1",
                    "INPUT_NOTES": "Dry run",
                    "EVENT_NAME": "workflow_dispatch",
                    "ALLOW_UNSIGNED_UPDATE_FEED": "true",
                    "HAS_CERT": secret_val,
                    "HAS_PASS": secret_val,
                    "HAS_ID": secret_val,
                    "HAS_MANIFEST_KEY": secret_val,
                    "HAS_HOMEBREW_TAP_TOKEN": secret_val,
                }
                proc = subprocess.run(["bash", "-eu", "-c", meta_script], env=env, capture_output=True, text=True)
                self.assertEqual(proc.returncode, 0, proc.stderr)
                outputs = dict(
                    line.split("=", 1) for line in gh_out.read_text(encoding="utf-8").splitlines() if "=" in line
                )
                self.assertEqual(outputs["signed"], "false")

                # Every signing, notarization, artifact upload, and publish gate MUST evaluate False.
                for name, expr in (
                    ("import-cert", import_if),
                    ("cleanup-signing", cleanup_if),
                    ("upload-macos", upload_mac_if),
                    ("upload-windows", upload_win_if),
                    ("publish-job", pub_if),
                ):
                    self.assertFalse(
                        _eval_gh_if(expr, event_name="workflow_dispatch", allow_unsigned=True, signed=has_secrets),
                        f"{name} unexpectedly enabled on dry-run ({label})",
                    )

                # Run Package macOS release artifacts step with a stubbed package-release.sh.
                fake_repo = case_dir / "repo"
                (fake_repo / "scripts").mkdir(parents=True)
                (fake_repo / "dist").mkdir(parents=True)
                (fake_repo / "dist/SHA256SUMS.txt").write_text("", encoding="utf-8")
                pkg_env_log = case_dir / "pkg_env.json"
                fake_pkg = fake_repo / "scripts/package-release.sh"
                fake_pkg.write_text(
                    "#!/usr/bin/env python3\n"
                    "import json, os, sys\n"
                    f"with open({str(pkg_env_log)!r}, 'w', encoding='utf-8') as fh:\n"
                    "    json.dump({\n"
                    "        'LUMEN_ALLOW_UNSIGNED': os.environ.get('LUMEN_ALLOW_UNSIGNED'),\n"
                    "        'LUMEN_SIGN_IDENTITY': os.environ.get('LUMEN_SIGN_IDENTITY'),\n"
                    "        'LUMEN_SIGN_KEYCHAIN': os.environ.get('LUMEN_SIGN_KEYCHAIN'),\n"
                    "        'LUMEN_NOTARY_PROFILE': os.environ.get('LUMEN_NOTARY_PROFILE'),\n"
                    "        'args': sys.argv[1:],\n"
                    "    }, fh)\n",
                    encoding="utf-8",
                )
                fake_pkg.chmod(0o755)
                pkg_script_rendered = pkg_script.replace("${{ steps.meta.outputs.signed }}", "true" if has_secrets else "false")
                pkg_env = {
                    "PATH": f"{bin_dir}:{os.environ.get('PATH', '')}",
                    "EVENT_NAME": "workflow_dispatch",
                    "ALLOW_UNSIGNED_UPDATE_FEED": "true",
                    "LUMEN_SIGN_IDENTITY": "Developer ID Application: Test" if has_secrets else "",
                    "LUMEN_SIGN_KEYCHAIN": "/tmp/fake.keychain-db" if has_secrets else "",
                    "LUMEN_NOTARY_PROFILE": "lumen-notary" if has_secrets else "",
                }
                proc_pkg = subprocess.run(
                    ["bash", "-eu", "-c", pkg_script_rendered],
                    cwd=str(fake_repo),
                    env=pkg_env,
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(proc_pkg.returncode, 0, proc_pkg.stderr)
                captured = json.loads(pkg_env_log.read_text(encoding="utf-8"))
                self.assertEqual(captured["LUMEN_ALLOW_UNSIGNED"], "1")
                self.assertIsNone(captured["LUMEN_SIGN_IDENTITY"])
                self.assertIsNone(captured["LUMEN_SIGN_KEYCHAIN"])
                self.assertIsNone(captured["LUMEN_NOTARY_PROFILE"])
                self.assertEqual(_read_shim_calls(shim_log), [])

        # Confirm formal release events still enable upload and publish.
        for event_name, allow in (("push", False), ("push", True), ("workflow_dispatch", False)):
            self.assertTrue(_eval_gh_if(upload_mac_if, event_name=event_name, allow_unsigned=allow))
            self.assertTrue(_eval_gh_if(upload_win_if, event_name=event_name, allow_unsigned=allow))
            self.assertTrue(_eval_gh_if(pub_if, event_name=event_name, allow_unsigned=allow))

    def test_formal_missing_signing_key_fails_hard_with_zero_external_calls(self) -> None:
        sign_script = _extract_step_run(self.workflow, "Sign update manifests (ECDSA P-256)")
        feed_script = _extract_step_run(self.workflow, "Publish signed update-feed branch and purge jsDelivr CDN")

        bin_dir = self.root / "missing-key-bin"
        shim_log = self.root / "missing-key-shims.log"
        _install_write_shims(bin_dir, shim_log)

        for step_label, script, expected_msg in (
            ("sign-assets", sign_script, "Refusing to publish unsigned update manifests"),
            ("publish-feed", feed_script, "Refusing to skip signed update-feed publish"),
        ):
            for key_label, key_val in (("unset", None), ("empty", ""), ("whitespace", "  \n\t ")):
                with self.subTest(step=step_label, key=key_label):
                    env = {
                        "PATH": f"{bin_dir}:{os.environ.get('PATH', '')}",
                        "EVENT_NAME": "workflow_dispatch",
                        "ALLOW_UNSIGNED_UPDATE_FEED": "true",
                        "TAG": "v0.14.0-rc.1",
                        "VERSION": "0.14.0-rc.1",
                    }
                    if key_val is not None:
                        env["LUMEN_UPDATE_SIGNING_KEY_PEM"] = key_val
                    proc = subprocess.run(["bash", "-eu", "-c", script], env=env, capture_output=True, text=True)
                    self.assertNotEqual(proc.returncode, 0, f"{step_label} must fail when key is {key_label}")
                    self.assertIn(expected_msg, proc.stdout + proc.stderr)
                    self.assertEqual(_read_shim_calls(shim_log), [])

    def test_assets_dir_gate_matrix_and_zero_external_writes_on_failure(self) -> None:
        version = "0.14.0-rc.1"

        # 1. Valid dual-signed assets pass cleanly.
        valid_dir = self._make_signed_assets("valid-assets", mac_version=version, win_version=version)
        self.assertEqual(
            READINESS.check_release_assets_dir(valid_dir, version, pubkey_pem=self.good_pub),
            [],
        )

        # 2. Failure matrix: each must return non-zero errors AND prevent external publish shims from running.
        def make_case(name: str, mutate) -> None:
            with self.subTest(case=name):
                case_dir = self._make_signed_assets(f"case-{name}", mac_version=version, win_version=version)
                mutate(case_dir)
                errs = READINESS.check_release_assets_dir(case_dir, version, pubkey_pem=self.good_pub)
                self.assertTrue(errs, f"Expected failure for case {name!r}, got 0 errors")

                # Simulate the exact release.yml gate boundary before `gh release`.
                bin_dir = self.root / f"shim-bin-{name}"
                shim_log = self.root / f"shim-log-{name}.jsonl"
                _install_write_shims(bin_dir, shim_log)
                if not errs:
                    subprocess.run([str(bin_dir / "gh"), "release", "create", f"v{version}"], check=True)
                self.assertEqual(_read_shim_calls(shim_log), [])

        make_case("missing_mac_sig", lambda d: (d / "lumen-update.json.sig").unlink())
        make_case("missing_win_sig", lambda d: (d / "lumen-update-windows.json.sig").unlink())
        make_case("empty_mac_sig", lambda d: ((d / "lumen-update.json.sig").write_bytes(b""), _write_sha256sums(d)))
        make_case("whitespace_win_sig", lambda d: ((d / "lumen-update-windows.json.sig").write_text("   \n", encoding="utf-8"), _write_sha256sums(d)))
        make_case("non_utf8_sig", lambda d: ((d / "lumen-update.json.sig").write_bytes(b"\xff\xfe\x00\n"), _write_sha256sums(d)))
        make_case("corrupt_b64_sig", lambda d: ((d / "lumen-update-windows.json.sig").write_text("not-valid-b64!!!\n", encoding="utf-8"), _write_sha256sums(d)))
        make_case("missing_trailing_nl_sig", lambda d: ((d / "lumen-update.json.sig").write_text((d / "lumen-update.json.sig").read_text(encoding="utf-8").rstrip("\n"), encoding="utf-8"), _write_sha256sums(d)))

        def tamper_mac(d: pathlib.Path) -> None:
            raw = (d / "lumen-update.json").read_bytes().replace(b"Lumen v0.14.0-rc.1", b"Lumen v0.14.0-rc.X")
            (d / "lumen-update.json").write_bytes(raw)
            _write_sha256sums(d)

        def tamper_win(d: pathlib.Path) -> None:
            raw = (d / "lumen-update-windows.json").read_bytes().replace(b"123456", b"123457")
            (d / "lumen-update-windows.json").write_bytes(raw)
            _write_sha256sums(d)

        def swap_sigs(d: pathlib.Path) -> None:
            mac_sig = (d / "lumen-update.json.sig").read_bytes()
            win_sig = (d / "lumen-update-windows.json.sig").read_bytes()
            (d / "lumen-update.json.sig").write_bytes(win_sig)
            (d / "lumen-update-windows.json.sig").write_bytes(mac_sig)
            _write_sha256sums(d)

        def symlink_sig(d: pathlib.Path) -> None:
            target = d / "real.sig"
            (d / "lumen-update.json.sig").rename(target)
            (d / "lumen-update.json.sig").symlink_to(target)

        def dir_as_sig(d: pathlib.Path) -> None:
            (d / "lumen-update-windows.json.sig").unlink()
            (d / "lumen-update-windows.json.sig").mkdir()

        def omit_from_sums(d: pathlib.Path) -> None:
            _write_sha256sums(d, ["lumen-update.json", "lumen-update-windows.json", "lumen-update-windows.json.sig"])

        def digest_mismatch_sums(d: pathlib.Path) -> None:
            text = (d / "SHA256SUMS.txt").read_text(encoding="utf-8")
            lines = text.splitlines()
            first = lines[0].split("  ", 1)
            wrong = ("0" if first[0][0] != "0" else "1") + first[0][1:]
            lines[0] = f"{wrong}  {first[1]}"
            (d / "SHA256SUMS.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")

        def duplicate_sums(d: pathlib.Path) -> None:
            text = (d / "SHA256SUMS.txt").read_text(encoding="utf-8")
            (d / "SHA256SUMS.txt").write_text(text + text.splitlines()[0] + "\n", encoding="utf-8")

        make_case("tampered_mac_manifest", tamper_mac)
        make_case("tampered_win_manifest", tamper_win)
        make_case("swapped_sigs", swap_sigs)
        make_case("symlink_sig", symlink_sig)
        make_case("dir_as_sig", dir_as_sig)
        make_case("missing_sha256sums", lambda d: (d / "SHA256SUMS.txt").unlink())
        make_case("omit_mac_sig_from_sha256sums", omit_from_sums)
        make_case("digest_mismatch_sha256sums", digest_mismatch_sums)
        make_case("duplicate_sha256sums_entry", duplicate_sums)

        # Wrong signing key (even though signatures are internally valid for other_key).
        wrong_key_dir = self._make_signed_assets(
            "case-wrong-key", mac_version=version, win_version=version, key_file=self.other_key, pubkey_pem=self.other_pub
        )
        wrong_errs = READINESS.check_release_assets_dir(wrong_key_dir, version, pubkey_pem=self.good_pub)
        self.assertTrue(any("ECDSA P-256" in e for e in wrong_errs), wrong_errs)

        # Version mismatch on either macOS or Windows manifest (validly signed with good_key).
        mac_ver_dir = self._make_signed_assets("case-mac-ver-mismatch", mac_version="0.14.0-rc.2", win_version=version)
        self.assertTrue(
            any("manifest version" in e for e in READINESS.check_release_assets_dir(mac_ver_dir, version, pubkey_pem=self.good_pub))
        )
        win_ver_dir = self._make_signed_assets("case-win-ver-mismatch", mac_version=version, win_version="0.13.1")
        self.assertTrue(
            any("manifest version" in e for e in READINESS.check_release_assets_dir(win_ver_dir, version, pubkey_pem=self.good_pub))
        )

    def test_cli_assets_dir_enforces_hardcoded_contract_pubkey(self) -> None:
        version = "0.14.0-rc.1"
        ephemeral_dir = self._make_signed_assets("cli-ephemeral", mac_version=version, win_version=version)
        bin_dir = self.root / "cli-shim-bin"
        shim_log = self.root / "cli-shim-log.jsonl"
        _install_write_shims(bin_dir, shim_log)

        # CLI must reject manifests signed with an ephemeral key instead of CONTRACT_SPKI_PEM.
        proc = subprocess.run(
            [sys.executable, "-B", str(READINESS_SCRIPT), "--version", version, "--assets-dir", str(ephemeral_dir)],
            capture_output=True,
            text=True,
        )
        self.assertEqual(proc.returncode, 1, proc.stdout + proc.stderr)
        self.assertIn("ECDSA P-256", proc.stderr)
        self.assertEqual(_read_shim_calls(shim_log), [])

        # Missing --assets-dir must fail non-zero.
        missing_proc = subprocess.run(
            [sys.executable, "-B", str(READINESS_SCRIPT), "--version", version, "--assets-dir", str(self.root / "nope")],
            capture_output=True,
            text=True,
        )
        self.assertEqual(missing_proc.returncode, 1)

        # Mutually exclusive flags must fail with exit code 2.
        excl_proc = subprocess.run(
            [
                sys.executable,
                "-B",
                str(READINESS_SCRIPT),
                "--version",
                version,
                "--assets-dir",
                str(ephemeral_dir),
                "--post-release",
            ],
            capture_output=True,
            text=True,
        )
        self.assertEqual(excl_proc.returncode, 2)

    def test_windows_packager_resolves_launcher_build_and_assets_gate_checks_build(self) -> None:
        ps_src = (REPO_ROOT / "scripts/build-win-installer.ps1").read_text(encoding="utf-8")
        state_src = (REPO_ROOT / "windows/src/shell/state.rs").read_text(encoding="utf-8")
        self.assertNotIn("rev-list --count", ps_src)
        pattern_match = re.search(r"if \(\$state -match '([^']+)'\)", ps_src)
        self.assertIsNotNone(pattern_match, "Resolve-BuildNumber must parse LUMEN_BUILD_NUMBER from state.rs")
        build_match = re.search(pattern_match.group(1), state_src)
        self.assertIsNotNone(build_match, "Resolve-BuildNumber regex did not match windows/src/shell/state.rs")
        expected_build = build_match.group(1)
        mac_build_match = re.search(
            r"<key>CFBundleVersion</key><string>(\d+)</string>",
            (REPO_ROOT / "scripts/build-app.sh").read_text(encoding="utf-8"),
        )
        self.assertIsNotNone(mac_build_match)
        self.assertEqual(expected_build, mac_build_match.group(1))

        # Verify check_release_assets_dir enforces expected_build when provided.
        version = "0.15.0-rc.1"
        assets_dir = self._make_signed_assets("case-build-check", mac_version=version, win_version=version)
        actual_build = json.loads((assets_dir / "lumen-update.json").read_text(encoding="utf-8"))["build"]
        self.assertEqual(
            READINESS.check_release_assets_dir(assets_dir, version, pubkey_pem=self.good_pub, expected_build=actual_build),
            [],
        )
        mismatches = READINESS.check_release_assets_dir(
            assets_dir, version, pubkey_pem=self.good_pub, expected_build="9999"
        )
        self.assertTrue(any("manifest build" in err for err in mismatches), mismatches)

    @unittest.skipIf(yaml is None, "PyYAML not installed")
    def test_release_macos_arch_resolution_and_packaging_guard(self) -> None:
        wf = yaml.safe_load(self.workflow)
        on_block = wf.get("on") or wf[True]
        inputs = on_block["workflow_dispatch"]["inputs"]
        self.assertIn("macos_arch", inputs)
        self.assertEqual(inputs["macos_arch"]["type"], "choice")
        self.assertEqual(inputs["macos_arch"]["default"], "auto")
        self.assertEqual(inputs["macos_arch"]["options"], ["auto", "universal", "arm64"])

        arch_script = _extract_step_run(self.workflow, "Resolve macOS build architecture")
        cases = [
            ("v0.18.0", "auto", "universal", "aarch64-apple-darwin, x86_64-apple-darwin"),
            ("v0.18.0", "", "universal", "aarch64-apple-darwin, x86_64-apple-darwin"),
            ("v0.18.0-rc.1", "auto", "arm64", "aarch64-apple-darwin"),
            ("v0.18.0-rc.1", "", "arm64", "aarch64-apple-darwin"),
            ("v0.18.0-rc.1", "universal", "universal", "aarch64-apple-darwin, x86_64-apple-darwin"),
            ("v0.18.0", "arm64", "arm64", "aarch64-apple-darwin"),
        ]
        for tag, input_arch, exp_arch, exp_targets in cases:
            with self.subTest(tag=tag, input_arch=input_arch):
                gh_out = self.root / f"arch-out-{tag}-{input_arch or 'empty'}"
                gh_out.write_text("", encoding="utf-8")
                env = {
                    "PATH": os.environ.get("PATH", ""),
                    "GITHUB_OUTPUT": str(gh_out),
                    "GITHUB_REF_NAME": tag,
                    "INPUT_TAG": "",
                    "INPUT_MACOS_ARCH": input_arch,
                }
                proc = subprocess.run(["bash", "-eu", "-c", arch_script], env=env, capture_output=True, text=True)
                self.assertEqual(proc.returncode, 0, proc.stderr)
                outputs = dict(
                    line.split("=", 1) for line in gh_out.read_text(encoding="utf-8").splitlines() if "=" in line
                )
                self.assertEqual(outputs["macos_arch"], exp_arch)
                self.assertEqual(outputs["rust_targets"], exp_targets)

        bad_env = {
            "PATH": os.environ.get("PATH", ""),
            "GITHUB_OUTPUT": str(self.root / "arch-out-bad"),
            "GITHUB_REF_NAME": "v0.18.0",
            "INPUT_TAG": "",
            "INPUT_MACOS_ARCH": "x86_64",
        }
        bad_proc = subprocess.run(["bash", "-eu", "-c", arch_script], env=bad_env, capture_output=True, text=True)
        self.assertNotEqual(bad_proc.returncode, 0)

        pkg_src = PACKAGE_SCRIPT.read_text(encoding="utf-8")
        self.assertIn('PACKAGE_ARCH="${LUMEN_ARCH:-universal}"', pkg_src)
        self.assertIn('if [ "$PACKAGE_ARCH" = "universal" ]; then', pkg_src)

        # Ensure Resolve macOS build architecture exists only in build-macos and build-windows keeps fetch-depth: 0.
        mac_steps = wf["jobs"]["build-macos"]["steps"]
        win_steps = wf["jobs"]["build-windows"]["steps"]
        self.assertEqual(sum(1 for s in mac_steps if s.get("name") == "Resolve macOS build architecture"), 1)
        self.assertEqual(sum(1 for s in win_steps if s.get("name") == "Resolve macOS build architecture"), 0)
        win_checkout = next(s for s in win_steps if s.get("id") == "source")
        self.assertEqual(win_checkout["with"].get("fetch-depth"), 0)


@unittest.skipIf(yaml is None, "PyYAML not installed")
class WorkflowPermissionTests(unittest.TestCase):
    def test_all_workflows_enforce_least_privilege_permissions(self) -> None:
        for path in WORKFLOWS_DIR.iterdir():
            if path.suffix in (".yml", ".yaml"):
                with self.subTest(workflow=path.name):
                    self.assertEqual(check_workflow_permissions(path.name, path.read_text(encoding="utf-8")), [])

    def test_pages_build_and_deploy_are_separate(self) -> None:
        jobs = yaml.safe_load(PAGES_WORKFLOW_PATH.read_text(encoding="utf-8"))["jobs"]
        self.assertIn(jobs["deploy"]["needs"], ("build", ["build"]))
        self.assertTrue(any(s.get("uses", "").startswith("actions/upload-pages-artifact@") for s in jobs["build"]["steps"]))
        self.assertEqual(len(jobs["deploy"]["steps"]), 1)
        self.assertTrue(jobs["deploy"]["steps"][0]["uses"].startswith("actions/deploy-pages@"))

    def test_missing_default_and_unapproved_writes_are_rejected(self) -> None:
        jobs = "jobs: {build: {steps: []}}"
        for default in ("", "permissions: write-all", "permissions: {contents: write}",
                        "permissions: &default\n  contents: read\n  pages: write"):
            with self.subTest(default=default):
                self.assertTrue(check_workflow_permissions("ci.yml", default + "\n" + jobs))
        pages = PAGES_WORKFLOW_PATH.read_text(encoding="utf-8")
        for policy in ("write-all", "{'contents': 'write'}", "{id-token: write}"):
            with self.subTest(override=policy):
                bad = pages.replace("  build:\n", f"  build:\n    permissions: {policy}\n")
                self.assertTrue(check_workflow_permissions("pages.yml", bad))


if __name__ == "__main__":
    unittest.main()
