#!/usr/bin/env python3
"""Verify Lumen localization integrity across installer, Winget manifests, and app catalogs."""
import json
from pathlib import Path
import re
import sys

REPO_ROOT = Path(__file__).resolve().parent.parent
SUPPORTED_LOCALES = ("en", "zh-Hans", "zh-Hant", "ja", "ko", "fr", "de", "es")
ISS_LANGUAGES = ("en", "zh_Hans", "zh_Hant", "ja", "ko", "fr", "de", "es")
ISS_CUSTOM_KEYS = (
    "StartupGroup",
    "LaunchOnLogin",
    "UninstallLumen",
    "WebView2MissingLine1",
    "WebView2MissingLine2",
)
WINGET_LOCALES = ("en-US", "zh-CN", "zh-TW", "ja-JP", "ko-KR", "fr-FR", "de-DE", "es-ES")
PLACEHOLDER_RE = re.compile(r"\{([a-zA-Z0-9_]+)\}")


def check_inno_installer(errors: list[str]) -> None:
    iss_path = REPO_ROOT / "windows" / "installer" / "lumen.iss"
    raw = iss_path.read_bytes()
    if not raw.startswith(b"\xef\xbb\xbf"):
        errors.append(f"{iss_path.relative_to(REPO_ROOT)}: must start with UTF-8 BOM for Inno Setup 6 Unicode messages")
    text = raw.decode("utf-8-sig")

    if "LanguageDetectionMethod=uilanguage" not in text:
        errors.append("lumen.iss: missing LanguageDetectionMethod=uilanguage")
    if "ShowLanguageDialog=no" not in text:
        errors.append("lumen.iss: missing ShowLanguageDialog=no")

    lang_matches = re.findall(r'^Name:\s*"([^"]+)";\s*MessagesFile:\s*"([^"]+)"', text, flags=re.MULTILINE)
    lang_names = tuple(name for name, _ in lang_matches)
    if lang_names != ISS_LANGUAGES:
        errors.append(f"lumen.iss: [Languages] expected {ISS_LANGUAGES}, got {lang_names}")
    for name, msg_file in lang_matches:
        if not msg_file.lower().startswith("compiler:"):
            rel = msg_file.replace("\\", "/")
            isl_path = iss_path.parent / rel
            if not isl_path.is_file():
                errors.append(f"lumen.iss: missing local MessagesFile for {name}: {isl_path.relative_to(REPO_ROOT)}")
            elif not isl_path.read_bytes().startswith(b"\xef\xbb\xbf"):
                errors.append(f"{isl_path.relative_to(REPO_ROOT)}: must start with UTF-8 BOM for Inno Setup 6 Unicode messages")

    custom_entries = set(
        re.findall(r"^([a-zA-Z_]+)\.([A-Za-z0-9_]+)=", text, flags=re.MULTILINE)
    )
    for lang in ISS_LANGUAGES:
        for key in ISS_CUSTOM_KEYS:
            if (lang, key) not in custom_entries:
                errors.append(f"lumen.iss: missing [CustomMessages] entry {lang}.{key}")

    if 'Description: "Launch Lumen' in text or 'Name: "{group}\\Uninstall Lumen"' in text:
        errors.append("lumen.iss: found unlocalized hardcoded task/icon string")
    if "Microsoft Edge WebView2 Evergreen Runtime was not detected" in text.split("[Code]", 1)[-1]:
        errors.append("lumen.iss: [Code] section still contains hardcoded WebView2 message")


def check_winget_manifests(errors: list[str]) -> None:
    occupied = REPO_ROOT / "windows" / "installer" / "winget" / "manifests" / "l" / "Lumen" / "Lumen"
    if occupied.exists():
        errors.append(
            "winget: occupied PackageIdentifier 'Lumen.Lumen' must not be present "
            "(taken in microsoft/winget-pkgs); remove until a verified unique ID is adopted"
        )
        return
    manifests_root = REPO_ROOT / "windows" / "installer" / "winget" / "manifests"
    if not manifests_root.is_dir():
        return
    installer_files = sorted(manifests_root.rglob("*.installer.yaml"))
    if not installer_files:
        return
    latest_installer = installer_files[-1]
    latest = latest_installer.parent
    pkg_id = latest_installer.name.removesuffix(".installer.yaml")
    if pkg_id.lower() == "lumen.lumen":
        errors.append("winget: occupied PackageIdentifier 'Lumen.Lumen' must not be used")
        return
    installer_yaml = latest_installer.read_text(encoding="utf-8")
    if re.search(r"InstallerSha256:\s*0{64}", installer_yaml):
        errors.append(f"winget: {latest.name}/{latest_installer.name} has placeholder all-zero SHA-256")
    for locale in WINGET_LOCALES:
        path = latest / f"{pkg_id}.locale.{locale}.yaml"
        if not path.is_file():
            errors.append(f"winget: missing locale manifest {path.relative_to(REPO_ROOT)}")
            continue
        content = path.read_text(encoding="utf-8")
        if f"PackageLocale: {locale}" not in content:
            errors.append(f"winget: {path.name} does not declare PackageLocale: {locale}")
        if f"PackageVersion: {latest.name}" not in content:
            errors.append(f"winget: {path.name} does not match PackageVersion: {latest.name}")


def check_locale_catalogs(errors: list[str], repo_root: Path = REPO_ROOT) -> None:
    locales_dir = repo_root / "locales"
    if not locales_dir.is_dir():
        return
    en_path = locales_dir / "en.json"
    if not en_path.is_file():
        errors.append("locales: missing canonical locales/en.json")
        return
    en_data = json.loads(en_path.read_text(encoding="utf-8"))
    if not isinstance(en_data, dict) or not en_data:
        errors.append("locales/en.json: must be a non-empty JSON object")
        return
    en_keys = set(en_data.keys())
    en_placeholders = {k: sorted(PLACEHOLDER_RE.findall(str(v))) for k, v in en_data.items()}

    for locale in SUPPORTED_LOCALES:
        path = locales_dir / f"{locale}.json"
        if not path.is_file():
            errors.append(f"locales: missing {path.relative_to(repo_root)}")
            continue
        data = json.loads(path.read_text(encoding="utf-8"))
        if not isinstance(data, dict):
            errors.append(f"locales/{locale}.json: must be a JSON object")
            continue
        keys = set(data.keys())
        missing = sorted(en_keys - keys)
        extra = sorted(keys - en_keys)
        if missing:
            errors.append(f"locales/{locale}.json: missing {len(missing)} key(s): {', '.join(missing[:8])}")
        if extra:
            errors.append(f"locales/{locale}.json: {len(extra)} unknown key(s): {', '.join(extra[:8])}")
        for key in sorted(en_keys & keys):
            val = data[key]
            if not isinstance(val, str) or not val.strip():
                errors.append(f"locales/{locale}.json: key '{key}' must be a non-empty string")
                continue
            got = sorted(PLACEHOLDER_RE.findall(val))
            if got != en_placeholders[key]:
                errors.append(
                    f"locales/{locale}.json: placeholder mismatch for '{key}': expected {en_placeholders[key]}, got {got}"
                )

    # Scan Swift, Rust (Windows), and WebView2 UI code for static key references.
    used_keys: set[str] = set()
    scan_specs = [
        (repo_root / "app", "*.swift", re.compile(r'(?:\bL10n\.t|\btr)\(\s*"([^"]+)"')),
        (repo_root / "windows" / "src", "*.rs", re.compile(r'(?:i18n::t(?:_fmt)?\([^,]+,\s*|\bself\.t\(\s*)"([^"]+)"')),
        (repo_root / "windows" / "ui", "*.html", re.compile(r'data-i18n(?:-(?:aria|title|placeholder))?="([^"]+)"')),
        (repo_root / "windows" / "ui", "*.js", re.compile(r'\btKey\(\s*"([^"]+)"')),
    ]
    for root, glob_pat, regex in scan_specs:
        if not root.is_dir():
            continue
        for file_path in sorted(root.rglob(glob_pat)):
            if "tests" in file_path.relative_to(root).parts:
                continue
            text = file_path.read_text(encoding="utf-8")
            for match in regex.finditer(text):
                key = match.group(1)
                used_keys.add(key)
                if key not in en_keys:
                    errors.append(f"{file_path.relative_to(repo_root)}: references unknown i18n key '{key}'")

    # Reject legacy bilingual reverse-lookup helpers and attributes across all platforms.
    banned_specs = [
        (
            repo_root / "app",
            "*.swift",
            [
                (re.compile(r"\bL10n\.pick\s*\("), "L10n.pick() is forbidden; use keyed L10n.t()"),
                (re.compile(r"\bbyEnglish\b"), "byEnglish reverse-lookup map is forbidden"),
                (re.compile(r"(?<![A-Za-z0-9_])(?:model|launcher|self)\.t\s*\("), "bilingual .t(zh, en) call is forbidden; use .tr(key)"),
                (re.compile(r'(?<![A-Za-z0-9_.])t\s*\(\s*"[^"]*"\s*,\s*"'), "bilingual t(zh, en) call is forbidden; use keyed tr(key)"),
            ],
        ),
        (
            repo_root / "windows" / "src",
            "*.rs",
            [
                (re.compile(r"\bi18n::pick\s*\("), "i18n::pick() is forbidden; use keyed i18n::t()"),
                (re.compile(r"\bby_en\b"), "by_en reverse-lookup map is forbidden"),
            ],
        ),
        (
            repo_root / "windows" / "ui",
            "*.html",
            [
                (re.compile(r"\bdata-(?:i18n|aria|placeholder|title)-(?:zh|en)\s*="), "bilingual data-*-zh/en attribute is forbidden; use keyed data-i18n*"),
            ],
        ),
        (
            repo_root / "windows" / "ui",
            "*.js",
            [
                (re.compile(r"\bLumenI18n\.t\s*\("), "LumenI18n.t(zh, en) is forbidden; use LumenI18n.tKey(key)"),
                (re.compile(r"\bbyEn\b"), "byEn reverse-lookup map is forbidden"),
                (re.compile(r'(?<![A-Za-z0-9_.])t\s*\(\s*"[^"]*"\s*,\s*"'), "bilingual t(zh, en) call is forbidden; use tKey(key)"),
                (re.compile(r"\bdata-(?:i18n|aria|placeholder|title)-(?:zh|en)\b"), "bilingual data-*-zh/en attribute is forbidden; use keyed data-i18n*"),
            ],
        ),
    ]
    for root, glob_pat, rules in banned_specs:
        if not root.is_dir():
            continue
        for file_path in sorted(root.rglob(glob_pat)):
            if "tests" in file_path.relative_to(root).parts:
                continue
            text = file_path.read_text(encoding="utf-8")
            rel = file_path.relative_to(repo_root)
            for regex, msg in rules:
                m = regex.search(text)
                if m:
                    line_no = text.count("\n", 0, m.start()) + 1
                    errors.append(f"{rel}:{line_no}: {msg}")


def main() -> int:
    errors: list[str] = []
    check_inno_installer(errors)
    check_winget_manifests(errors)
    check_locale_catalogs(errors)
    if errors:
        print("i18n verification FAILED:", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1
    print("i18n verification OK (installer + Winget" + (" + 8 locale catalogs" if (REPO_ROOT / "locales").is_dir() else "") + ")")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
