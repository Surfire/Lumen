#!/usr/bin/env python3
"""Sign Lumen update manifests and build/publish the signed update-feed branch.

Pure Python 3 standard library + `openssl` CLI (compatible with macOS LibreSSL
and Linux OpenSSL 3.x). Zero third-party Python dependencies.

Detached `.sig` contract (shared byte-for-byte with macOS & Windows clients):
  UTF-8 ASCII Base64 (with trailing '\\n') of the 64-byte raw IEEE P1363
  ECDSA-P256-SHA256 signature (`r(32-byte big-endian) || s(32-byte big-endian)`)
  computed over the exact raw bytes of the corresponding JSON file.
"""

from __future__ import annotations

import argparse
import base64
from dataclasses import dataclass
from datetime import datetime, timezone
import hmac
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.error
import urllib.parse
import urllib.request


# Hardcoded Lumen update signing public key (matches LUMEN_UPDATE_SIGNING_KEY_PEM).
DEFAULT_EXPECTED_PUBKEY_B64 = (
    "BCnxfVqwqDBabQ+UkCd/sHLYGkk2NGVBlyBCzZ8UGrbGymUoaCD/ZFjfieSBeVd7RtxhqT/kz3QxLQjHACZbVuo="
)
CONTRACT_SPKI_PEM = (
    "-----BEGIN PUBLIC KEY-----\n"
    "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEKfF9WrCoMFptD5SQJ3+wctgaSTY0\n"
    "ZUGXIELNnxQatsbKZShoIP9kWN+J5IF5V3tG3GGpP+TPdDEtCMcAJltW6g==\n"
    "-----END PUBLIC KEY-----\n"
)

# Standard ASN.1 DER SubjectPublicKeyInfo prefix for ECDSA P-256 (prime256v1)
# uncompressed 65-byte X9.63 public key (total SPKI length = 26 + 65 = 91 bytes).
P256_SPKI_PREFIX = bytes.fromhex(
    "3059301306072a8648ce3d020106082a8648ce3d030107034200"
)
P256_ORDER = 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551

DEFAULT_GITHUB_MIRRORS = [
    "https://gh-proxy.org/",
    "https://ghfast.top/",
    "https://gh-proxy.com/",
    "https://hk.gh-proxy.com/",
]

DEFAULT_REPO = "Surfire/Lumen"
DEFAULT_BRANCH = "update-feed"
ASSET_MANIFESTS = ("lumen-update.json", "lumen-update-windows.json")
MANAGED_FEED_JSONS = (
    "macos-stable.json",
    "macos-prerelease.json",
    "windows-stable.json",
    "windows-prerelease.json",
    "mirrors.json",
)

_SEMVER_RE = re.compile(
    r"^v?(?P<major>0|[1-9]\d*)\.(?P<minor>0|[1-9]\d*)\.(?P<patch>0|[1-9]\d*)"
    r"(?:-(?P<pre>[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?"
    r"(?:\+(?P<build>[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$"
)


def _find_openssl() -> str:
    return shutil.which("openssl") or "/usr/bin/openssl"


def _run_openssl(args: list[str], *, check: bool = True) -> subprocess.CompletedProcess[bytes]:
    cmd = [_find_openssl(), *args]
    proc = subprocess.run(cmd, capture_output=True)
    if check and proc.returncode != 0:
        stderr = proc.stderr.decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"openssl {' '.join(args)} failed (exit {proc.returncode}): {stderr}")
    return proc


@dataclass(frozen=True)
class SemVer:
    major: int
    minor: int
    patch: int
    prerelease: tuple[str, ...]
    raw: str

    @property
    def is_prerelease(self) -> bool:
        return bool(self.prerelease)

    @property
    def normalized(self) -> str:
        base = f"{self.major}.{self.minor}.{self.patch}"
        if self.prerelease:
            return f"{base}-{'.'.join(self.prerelease)}"
        return base

    def _cmp(self, other: SemVer) -> int:
        if not isinstance(other, SemVer):
            return NotImplemented
        a_core = (self.major, self.minor, self.patch)
        b_core = (other.major, other.minor, other.patch)
        if a_core != b_core:
            return -1 if a_core < b_core else 1
        if not self.prerelease and not other.prerelease:
            return 0
        # SemVer 2.0.0: normal release has higher precedence than pre-release.
        if not self.prerelease:
            return 1
        if not other.prerelease:
            return -1
        for a_id, b_id in zip(self.prerelease, other.prerelease):
            if a_id == b_id:
                continue
            a_num = a_id.isdigit()
            b_num = b_id.isdigit()
            if a_num and b_num:
                ai, bi = int(a_id), int(b_id)
                if ai != bi:
                    return -1 if ai < bi else 1
            elif a_num != b_num:
                # Numeric identifiers always have lower precedence than non-numeric.
                return -1 if a_num else 1
            else:
                return -1 if a_id < b_id else 1
        if len(self.prerelease) != len(other.prerelease):
            return -1 if len(self.prerelease) < len(other.prerelease) else 1
        return 0

    def __lt__(self, other: object) -> bool:
        if not isinstance(other, SemVer):
            return NotImplemented
        return self._cmp(other) < 0

    def __le__(self, other: object) -> bool:
        if not isinstance(other, SemVer):
            return NotImplemented
        return self._cmp(other) <= 0

    def __gt__(self, other: object) -> bool:
        if not isinstance(other, SemVer):
            return NotImplemented
        return self._cmp(other) > 0

    def __ge__(self, other: object) -> bool:
        if not isinstance(other, SemVer):
            return NotImplemented
        return self._cmp(other) >= 0

    def __eq__(self, other: object) -> bool:
        if not isinstance(other, SemVer):
            return NotImplemented
        return self._cmp(other) == 0


def parse_semver(value: str) -> SemVer:
    text = value.strip()
    match = _SEMVER_RE.fullmatch(text)
    if not match:
        raise ValueError(f"Invalid semantic version: {value!r}")
    pre_raw = match.group("pre")
    pre_parts: tuple[str, ...] = ()
    if pre_raw:
        parts = tuple(pre_raw.split("."))
        for ident in parts:
            if ident.isdigit() and len(ident) > 1 and ident.startswith("0"):
                raise ValueError(f"Numeric SemVer prerelease identifier has leading zero: {value!r}")
        pre_parts = parts
    return SemVer(
        major=int(match.group("major")),
        minor=int(match.group("minor")),
        patch=int(match.group("patch")),
        prerelease=pre_parts,
        raw=text,
    )


def x963_to_spki_pem(x963_bytes: bytes) -> str:
    if len(x963_bytes) != 65 or x963_bytes[0] != 0x04:
        raise ValueError(
            f"Expected 65-byte uncompressed P-256 X9.63 public key starting with 0x04, "
            f"got {len(x963_bytes)} bytes"
        )
    spki_der = P256_SPKI_PREFIX + x963_bytes
    b64 = base64.b64encode(spki_der).decode("ascii")
    lines = [b64[i : i + 64] for i in range(0, len(b64), 64)]
    return "-----BEGIN PUBLIC KEY-----\n" + "\n".join(lines) + "\n-----END PUBLIC KEY-----\n"


def decode_expected_pubkey_b64(pubkey_b64: str) -> bytes:
    cleaned = "".join(pubkey_b64.split())
    try:
        raw = base64.b64decode(cleaned, validate=True)
    except Exception as exc:
        raise ValueError(f"Invalid base64 expected public key: {exc}") from exc
    if len(raw) != 65 or raw[0] != 0x04:
        raise ValueError(
            f"Expected 65-byte uncompressed P-256 X9.63 public key (leading 0x04), "
            f"got {len(raw)} bytes"
        )
    return raw


def derive_p256_pubkey(
    key_file: Path, expected_pubkey_b64: str | None = None
) -> tuple[bytes, str]:
    if not key_file.is_file():
        raise FileNotFoundError(f"Private key file not found: {key_file}")
    proc = _run_openssl(["pkey", "-in", str(key_file), "-pubout", "-outform", "DER"])
    spki_der = proc.stdout
    if (
        len(spki_der) != len(P256_SPKI_PREFIX) + 65
        or not spki_der.startswith(P256_SPKI_PREFIX)
        or spki_der[len(P256_SPKI_PREFIX)] != 0x04
    ):
        raise ValueError(
            "Private key is not an uncompressed ECDSA P-256 (prime256v1) key "
            f"(derived SPKI DER length={len(spki_der)})."
        )
    x963 = spki_der[len(P256_SPKI_PREFIX) :]
    derived_b64 = base64.b64encode(x963).decode("ascii")
    if expected_pubkey_b64:
        expected_x963 = decode_expected_pubkey_b64(expected_pubkey_b64)
        if not hmac.compare_digest(x963, expected_x963):
            expected_clean = base64.b64encode(expected_x963).decode("ascii")
            raise ValueError(
                "Signing key public-key mismatch! "
                f"Expected {expected_clean}, but key file derived {derived_b64}."
            )
    return x963, x963_to_spki_pem(x963)


def _read_der_tlv(buf: bytes, offset: int, expected_tag: int) -> tuple[bytes, int]:
    if offset >= len(buf):
        raise ValueError("Unexpected end of ASN.1 DER buffer")
    tag = buf[offset]
    if tag != expected_tag:
        raise ValueError(f"Expected ASN.1 tag 0x{expected_tag:02x}, got 0x{tag:02x}")
    offset += 1
    if offset >= len(buf):
        raise ValueError("Truncated ASN.1 DER length")
    first_len = buf[offset]
    offset += 1
    if first_len < 0x80:
        length = first_len
    else:
        num_octets = first_len & 0x7F
        if num_octets == 0 or num_octets > 2 or offset + num_octets > len(buf):
            raise ValueError("Invalid ASN.1 DER long-form length")
        length = int.from_bytes(buf[offset : offset + num_octets], "big")
        if length < 0x80 or buf[offset] == 0x00:
            raise ValueError("Non-canonical ASN.1 DER length encoding")
        offset += num_octets
    end = offset + length
    if end > len(buf):
        raise ValueError("ASN.1 DER value extends past buffer end")
    return buf[offset:end], end


def _der_integer_to_32bytes(val_bytes: bytes, label: str) -> bytes:
    if not val_bytes:
        raise ValueError(f"Empty ASN.1 DER INTEGER for {label}")
    if val_bytes[0] & 0x80:
        raise ValueError(f"Negative ASN.1 DER INTEGER for {label}")
    if len(val_bytes) > 1 and val_bytes[0] == 0x00 and not (val_bytes[1] & 0x80):
        raise ValueError(f"Non-canonical leading zero in ASN.1 DER INTEGER for {label}")
    trimmed = val_bytes[1:] if val_bytes[0] == 0x00 else val_bytes
    if len(trimmed) > 32:
        raise ValueError(f"ECDSA {label} exceeds 32 bytes ({len(trimmed)} bytes)")
    scalar = int.from_bytes(trimmed, "big")
    if scalar <= 0 or scalar >= P256_ORDER:
        raise ValueError(f"ECDSA {label} out of P-256 scalar range")
    return trimmed.rjust(32, b"\x00")


def der_sig_to_raw_p1363(der: bytes) -> bytes:
    seq_body, next_off = _read_der_tlv(der, 0, 0x30)
    if next_off != len(der):
        raise ValueError("Trailing bytes after ASN.1 DER ECDSA signature SEQUENCE")
    r_bytes, pos = _read_der_tlv(seq_body, 0, 0x02)
    s_bytes, pos = _read_der_tlv(seq_body, pos, 0x02)
    if pos != len(seq_body):
        raise ValueError("Trailing bytes inside ASN.1 DER ECDSA signature SEQUENCE")
    r_32 = _der_integer_to_32bytes(r_bytes, "r")
    s_32 = _der_integer_to_32bytes(s_bytes, "s")
    return r_32 + s_32


def _encode_der_positive_integer(raw_32: bytes, label: str) -> bytes:
    if len(raw_32) != 32:
        raise ValueError(f"Expected 32-byte raw {label}, got {len(raw_32)}")
    scalar = int.from_bytes(raw_32, "big")
    if scalar <= 0 or scalar >= P256_ORDER:
        raise ValueError(f"ECDSA {label} out of P-256 scalar range")
    trimmed = raw_32.lstrip(b"\x00")
    if trimmed[0] & 0x80:
        trimmed = b"\x00" + trimmed
    return bytes([0x02, len(trimmed)]) + trimmed


def raw_p1363_to_der_sig(raw64: bytes) -> bytes:
    if len(raw64) != 64:
        raise ValueError(f"Expected 64-byte raw IEEE P1363 signature, got {len(raw64)} bytes")
    r_der = _encode_der_positive_integer(raw64[:32], "r")
    s_der = _encode_der_positive_integer(raw64[32:], "s")
    body = r_der + s_der
    return bytes([0x30, len(body)]) + body


def decode_sig_text(sig_text: str) -> bytes:
    if not sig_text.endswith("\n"):
        raise ValueError("Signature file must end with a trailing newline")
    stripped = sig_text.strip()
    if not stripped or any(ch.isspace() for ch in stripped):
        raise ValueError("Signature file must contain a single-line ASCII Base64 string")
    try:
        raw = base64.b64decode(stripped.encode("ascii"), validate=True)
    except Exception as exc:
        raise ValueError(f"Invalid Base64 signature: {exc}") from exc
    if len(raw) != 64:
        raise ValueError(f"Decoded signature must be exactly 64 bytes, got {len(raw)} bytes")
    return raw


def verify_bytes(data: bytes, sig_text: str, pubkey_pem: str) -> None:
    raw64 = decode_sig_text(sig_text)
    der = raw_p1363_to_der_sig(raw64)
    with tempfile.TemporaryDirectory(prefix="lumen-verify-") as tmp:
        tdp = Path(tmp)
        payload_path = tdp / "payload.bin"
        sig_path = tdp / "sig.der"
        pub_path = tdp / "pub.pem"
        payload_path.write_bytes(data)
        sig_path.write_bytes(der)
        pub_path.write_text(pubkey_pem, encoding="utf-8")
        proc = _run_openssl(
            [
                "dgst",
                "-sha256",
                "-verify",
                str(pub_path),
                "-signature",
                str(sig_path),
                str(payload_path),
            ],
            check=False,
        )
        stdout = proc.stdout.decode("utf-8", errors="replace").strip()
        stderr = proc.stderr.decode("utf-8", errors="replace").strip()
        if proc.returncode != 0 or "Verified OK" not in stdout:
            raise ValueError(
                f"ECDSA-P256-SHA256 verification failed (exit {proc.returncode}): "
                f"{stdout or stderr}"
            )


def sign_bytes(data: bytes, key_file: Path, pubkey_pem: str) -> str:
    with tempfile.TemporaryDirectory(prefix="lumen-sign-") as tmp:
        tdp = Path(tmp)
        payload_path = tdp / "payload.bin"
        sig_path = tdp / "sig.der"
        payload_path.write_bytes(data)
        _run_openssl(
            [
                "dgst",
                "-sha256",
                "-sign",
                str(key_file),
                "-out",
                str(sig_path),
                str(payload_path),
            ]
        )
        raw64 = der_sig_to_raw_p1363(sig_path.read_bytes())
    sig_text = base64.b64encode(raw64).decode("ascii") + "\n"
    verify_bytes(data, sig_text, pubkey_pem)
    return sig_text


def validate_windows_portable_entry(obj: dict[str, object], label: str) -> None:
    if "portable" not in obj or obj["portable"] is None:
        return
    portable = obj["portable"]
    if not isinstance(portable, dict):
        raise ValueError(f"{label} 'portable' must be a JSON object")
    url = portable.get("url")
    if not isinstance(url, str) or not url.startswith("https://") or not url.lower().endswith(".zip"):
        raise ValueError(f"{label} portable.url must be an https:// .zip URL, got {url!r}")
    sha = portable.get("sha256")
    if not isinstance(sha, str) or not re.fullmatch(r"[0-9a-fA-F]{64}", sha):
        raise ValueError(f"{label} portable.sha256 must be 64 hex characters, got {sha!r}")
    size = portable.get("size")
    if not isinstance(size, int) or isinstance(size, bool) or size <= 0:
        raise ValueError(f"{label} portable.size must be a positive integer, got {size!r}")


def read_manifest_version(data: bytes, label: str) -> SemVer:
    try:
        obj = json.loads(data.decode("utf-8"))
    except Exception as exc:
        raise ValueError(f"{label} is not valid UTF-8 JSON: {exc}") from exc
    if not isinstance(obj, dict):
        raise ValueError(f"{label} must be a JSON object")
    ver_val = obj.get("version")
    if not isinstance(ver_val, str) or not ver_val.strip():
        raise ValueError(f"{label} is missing a non-empty string 'version' field")
    validate_windows_portable_entry(obj, label)
    return parse_semver(ver_val)


def validate_mirrors_bytes(data: bytes, label: str) -> None:
    try:
        obj = json.loads(data.decode("utf-8"))
    except Exception as exc:
        raise ValueError(f"{label} is not valid UTF-8 JSON: {exc}") from exc
    if not isinstance(obj, dict):
        raise ValueError(f"{label} must be a JSON object")
    if not isinstance(obj.get("version"), int) or isinstance(obj.get("version"), bool):
        raise ValueError(f"{label} must have an integer 'version' field")
    mirrors = obj.get("github_mirrors")
    if not isinstance(mirrors, list) or not mirrors:
        raise ValueError(f"{label} must have a non-empty 'github_mirrors' list")
    for idx, entry in enumerate(mirrors):
        if not isinstance(entry, str) or not entry.startswith("https://"):
            raise ValueError(
                f"{label} github_mirrors[{idx}] must be an https:// URL, got {entry!r}"
            )


def default_mirrors_bytes() -> bytes:
    payload = {
        "version": 1,
        "updated_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "github_mirrors": list(DEFAULT_GITHUB_MIRRORS),
    }
    return (json.dumps(payload, ensure_ascii=False, indent=2) + "\n").encode("utf-8")


def _try_reuse_sig(
    existing_dir: Path, filename: str, data: bytes, pubkey_pem: str
) -> str | None:
    sig_path = existing_dir / f"{filename}.sig"
    if not sig_path.is_file():
        return None
    try:
        sig_text = sig_path.read_text(encoding="utf-8")
        verify_bytes(data, sig_text, pubkey_pem)
        return sig_text
    except Exception:
        return None


def sign_assets(
    assets_dir: Path, key_file: Path, expected_pubkey_b64: str | None = None
) -> list[Path]:
    _, pubkey_pem = derive_p256_pubkey(key_file, expected_pubkey_b64=expected_pubkey_b64)
    if not assets_dir.is_dir():
        raise FileNotFoundError(f"Assets directory not found: {assets_dir}")

    signed_paths: list[Path] = []
    for name in ASSET_MANIFESTS:
        manifest_path = assets_dir / name
        if not manifest_path.is_file():
            raise FileNotFoundError(f"Required release manifest missing: {manifest_path}")
        raw_bytes = manifest_path.read_bytes()
        ver = read_manifest_version(raw_bytes, str(manifest_path))
        sig_text = sign_bytes(raw_bytes, key_file, pubkey_pem)
        sig_path = assets_dir / f"{name}.sig"
        sig_path.write_text(sig_text, encoding="utf-8")
        # Re-read from disk to confirm exact persisted bytes verify cleanly.
        verify_bytes(manifest_path.read_bytes(), sig_path.read_text(encoding="utf-8"), pubkey_pem)
        signed_paths.append(sig_path)
        print(f"Signed & verified {name} (v{ver.normalized}) -> {sig_path.name}")
    return signed_paths


def build_feed(
    assets_dir: Path,
    output_dir: Path,
    key_file: Path,
    version: str,
    existing_feed_dir: Path | None = None,
    mirrors_json: Path | None = None,
    expected_pubkey_b64: str | None = None,
) -> list[str]:
    _, pubkey_pem = derive_p256_pubkey(key_file, expected_pubkey_b64=expected_pubkey_b64)
    new_ver = parse_semver(version)

    platform_sources: dict[str, bytes] = {}
    for platform, asset_name in (
        ("macos", "lumen-update.json"),
        ("windows", "lumen-update-windows.json"),
    ):
        asset_path = assets_dir / asset_name
        if not asset_path.is_file():
            raise FileNotFoundError(f"Required release manifest missing: {asset_path}")
        raw_bytes = asset_path.read_bytes()
        asset_ver = read_manifest_version(raw_bytes, str(asset_path))
        if asset_ver.normalized != new_ver.normalized:
            raise ValueError(
                f"{asset_name} version '{asset_ver.normalized}' does not match "
                f"--version '{new_ver.normalized}'"
            )
        platform_sources[platform] = raw_bytes

    # Plan all output files in memory first (safe even if output_dir == existing_feed_dir).
    planned: dict[str, tuple[bytes, str]] = {}

    for platform, new_bytes in platform_sources.items():
        # 1. Stable channel
        stable_name = f"{platform}-stable.json"
        existing_stable_path = (
            existing_feed_dir / stable_name if existing_feed_dir is not None else None
        )
        has_existing_stable = bool(existing_stable_path and existing_stable_path.is_file())

        if new_ver.is_prerelease:
            if has_existing_stable and existing_stable_path is not None and existing_feed_dir is not None:
                prev_bytes = existing_stable_path.read_bytes()
                prev_ver = read_manifest_version(prev_bytes, str(existing_stable_path))
                sig_text = _try_reuse_sig(existing_feed_dir, stable_name, prev_bytes, pubkey_pem)
                if sig_text is None:
                    sig_text = sign_bytes(prev_bytes, key_file, pubkey_pem)
                planned[stable_name] = (prev_bytes, sig_text)
                print(
                    f"Preserved {stable_name} (v{prev_ver.normalized}; "
                    f"incoming v{new_ver.normalized} is prerelease)"
                )
            else:
                print(
                    f"Skipped {stable_name} (no existing stable feed; "
                    f"incoming v{new_ver.normalized} is prerelease)"
                )
        else:
            keep_existing = False
            if has_existing_stable and existing_stable_path is not None and existing_feed_dir is not None:
                prev_bytes = existing_stable_path.read_bytes()
                prev_ver = read_manifest_version(prev_bytes, str(existing_stable_path))
                if prev_ver > new_ver:
                    sig_text = _try_reuse_sig(existing_feed_dir, stable_name, prev_bytes, pubkey_pem)
                    if sig_text is None:
                        sig_text = sign_bytes(prev_bytes, key_file, pubkey_pem)
                    planned[stable_name] = (prev_bytes, sig_text)
                    keep_existing = True
                    print(
                        f"Preserved {stable_name} (existing v{prev_ver.normalized} > "
                        f"incoming v{new_ver.normalized})"
                    )
            if not keep_existing:
                sig_text = sign_bytes(new_bytes, key_file, pubkey_pem)
                planned[stable_name] = (new_bytes, sig_text)
                print(f"Updated {stable_name} -> v{new_ver.normalized}")

        # 2. Prerelease channel
        pre_name = f"{platform}-prerelease.json"
        existing_pre_path = (
            existing_feed_dir / pre_name if existing_feed_dir is not None else None
        )
        keep_existing_pre = False
        if existing_pre_path and existing_pre_path.is_file() and existing_feed_dir is not None:
            prev_bytes = existing_pre_path.read_bytes()
            prev_ver = read_manifest_version(prev_bytes, str(existing_pre_path))
            if prev_ver > new_ver:
                sig_text = _try_reuse_sig(existing_feed_dir, pre_name, prev_bytes, pubkey_pem)
                if sig_text is None:
                    sig_text = sign_bytes(prev_bytes, key_file, pubkey_pem)
                planned[pre_name] = (prev_bytes, sig_text)
                keep_existing_pre = True
                print(
                    f"Preserved {pre_name} (existing v{prev_ver.normalized} > "
                    f"incoming v{new_ver.normalized})"
                )
        if not keep_existing_pre:
            sig_text = sign_bytes(new_bytes, key_file, pubkey_pem)
            planned[pre_name] = (new_bytes, sig_text)
            print(f"Updated {pre_name} -> v{new_ver.normalized}")

    # 3. Mirrors config
    mirrors_name = "mirrors.json"
    if mirrors_json is not None:
        if not mirrors_json.is_file():
            raise FileNotFoundError(f"Mirrors file not found: {mirrors_json}")
        mirrors_bytes = mirrors_json.read_bytes()
        validate_mirrors_bytes(mirrors_bytes, str(mirrors_json))
        mirrors_sig = sign_bytes(mirrors_bytes, key_file, pubkey_pem)
        planned[mirrors_name] = (mirrors_bytes, mirrors_sig)
        print(f"Updated {mirrors_name} from {mirrors_json}")
    elif existing_feed_dir is not None and (existing_feed_dir / mirrors_name).is_file():
        prev_mirrors_path = existing_feed_dir / mirrors_name
        mirrors_bytes = prev_mirrors_path.read_bytes()
        validate_mirrors_bytes(mirrors_bytes, str(prev_mirrors_path))
        mirrors_sig = _try_reuse_sig(existing_feed_dir, mirrors_name, mirrors_bytes, pubkey_pem)
        if mirrors_sig is None:
            mirrors_sig = sign_bytes(mirrors_bytes, key_file, pubkey_pem)
            print(f"Preserved {mirrors_name} (re-signed)")
        else:
            print(f"Preserved {mirrors_name} (existing signature verified)")
        planned[mirrors_name] = (mirrors_bytes, mirrors_sig)
    else:
        mirrors_bytes = default_mirrors_bytes()
        validate_mirrors_bytes(mirrors_bytes, "default mirrors.json")
        mirrors_sig = sign_bytes(mirrors_bytes, key_file, pubkey_pem)
        planned[mirrors_name] = (mirrors_bytes, mirrors_sig)
        print(f"Generated default {mirrors_name}")

    # Persist output files and remove stale managed files not in planned set.
    output_dir.mkdir(parents=True, exist_ok=True)
    for managed in MANAGED_FEED_JSONS:
        if managed not in planned:
            for suffix in ("", ".sig"):
                stale = output_dir / f"{managed}{suffix}"
                if stale.exists():
                    stale.unlink()

    written_files: list[str] = []
    for filename in sorted(planned.keys()):
        data_bytes, sig_text = planned[filename]
        data_path = output_dir / filename
        sig_path = output_dir / f"{filename}.sig"
        data_path.write_bytes(data_bytes)
        sig_path.write_text(sig_text, encoding="utf-8")
        written_files.extend([filename, f"{filename}.sig"])

    # Mandatory final verification pass over persisted output files.
    for filename in sorted(planned.keys()):
        data_path = output_dir / filename
        sig_path = output_dir / f"{filename}.sig"
        verify_bytes(data_path.read_bytes(), sig_path.read_text(encoding="utf-8"), pubkey_pem)

    print(f"Verified {len(planned)} signed feed manifest(s) in {output_dir}")
    return written_files


def purge_cdn(
    files: list[str],
    *,
    repo: str = DEFAULT_REPO,
    branch: str = DEFAULT_BRANCH,
    timeout: float = 10.0,
) -> None:
    for rel in files:
        clean = rel.strip().lstrip("/")
        if not clean:
            continue
        encoded = urllib.parse.quote(clean, safe="/")
        url = f"https://purge.jsdelivr.net/gh/{repo}@{branch}/{encoded}"
        req = urllib.request.Request(
            url,
            headers={"User-Agent": "Lumen-Update-Feed-Publisher/1.0"},
        )
        try:
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                status = getattr(resp, "status", resp.getcode())
                print(f"Purged CDN {clean}: HTTP {status}")
        except (urllib.error.URLError, TimeoutError, OSError) as exc:
            print(f"warning: best-effort CDN purge failed for {clean} ({url}): {exc}", file=sys.stderr)


def _make_mock_assets(assets_dir: Path, version: str) -> None:
    assets_dir.mkdir(parents=True, exist_ok=True)
    mac_manifest = {
        "version": version,
        "build": "100",
        "sha256": "a" * 64,
        "url": f"https://github.com/Surfire/Lumen/releases/download/v{version}/Lumen-macos-universal.zip",
        "notes": f"Lumen v{version} macOS",
    }
    win_manifest = {
        "version": version,
        "build": "100",
        "url": f"https://github.com/Surfire/Lumen/releases/download/v{version}/Lumen-{version}-win64-setup.exe",
        "sha256": "b" * 64,
        "size": 12345678,
        "notes": f"Lumen {version} for Windows",
        "portable": {
            "url": f"https://github.com/Surfire/Lumen/releases/download/v{version}/Lumen-{version}-win64-portable.zip",
            "sha256": "c" * 64,
            "size": 9876543,
        },
    }
    (assets_dir / "lumen-update.json").write_text(
        json.dumps(mac_manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    (assets_dir / "lumen-update-windows.json").write_text(
        json.dumps(win_manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )


def _assert_feed_verified(feed_dir: Path, expected_files: set[str], pubkey_pem: str) -> None:
    actual_jsons = {p.name for p in feed_dir.glob("*.json")}
    assert actual_jsons == expected_files, f"Expected {expected_files}, got {actual_jsons}"
    for name in sorted(expected_files):
        data_path = feed_dir / name
        sig_path = feed_dir / f"{name}.sig"
        assert sig_path.is_file(), f"Missing signature file {sig_path}"
        sig_text = sig_path.read_text(encoding="utf-8")
        raw64 = decode_sig_text(sig_text)
        assert len(raw64) == 64
        verify_bytes(data_path.read_bytes(), sig_text, pubkey_pem)


def run_self_test() -> None:
    # 1. Verify hardcoded contract public key X9.63 Base64 matches SPKI PEM byte-for-byte.
    contract_x963 = decode_expected_pubkey_b64(DEFAULT_EXPECTED_PUBKEY_B64)
    assert x963_to_spki_pem(contract_x963) == CONTRACT_SPKI_PEM, (
        "Hardcoded X9.63 public key does not match CONTRACT_SPKI_PEM"
    )

    # 1b. Deterministic ASN.1 DER <-> raw 64-byte IEEE P1363 boundary round-trips
    #     (leading 0x00 with MSB 0, leading 0x00 with MSB 1, full 32-byte MSB 1).
    for r_raw, s_raw in (
        (b"\x00\x12" + b"\x34" * 30, b"\x00\x80" + b"\x56" * 30),
        (b"\x80" + b"\xab" * 31, b"\x00\x00\x01" + b"\x00" * 29),
    ):
        raw64 = r_raw + s_raw
        der = raw_p1363_to_der_sig(raw64)
        assert der_sig_to_raw_p1363(der) == raw64, "DER <-> P1363 round-trip mismatch"

    # 2. Verify SemVer precedence edge cases.
    ordered = [
        "0.9.1",
        "0.10.0-alpha",
        "0.10.0-alpha.1",
        "0.10.0-alpha.beta",
        "0.10.0-beta.2",
        "0.10.0-beta.11",
        "0.10.0-rc.1",
        "0.10.0-rc.2",
        "0.10.0-rc.10",
        "0.10.0",
        "0.10.1",
        "0.11.0-rc.1",
    ]
    parsed = [parse_semver(v) for v in ordered]
    for i in range(len(parsed) - 1):
        assert parsed[i] < parsed[i + 1], f"Expected {parsed[i].raw} < {parsed[i + 1].raw}"

    # 2b. Validate optional Windows portable ZIP entry (legacy manifests without portable remain valid).
    validate_windows_portable_entry({"version": "0.13.1"}, "legacy-win")
    validate_windows_portable_entry(
        {
            "version": "0.13.1",
            "portable": {
                "url": "https://github.com/Surfire/Lumen/releases/download/v0.13.1/Lumen-0.13.1-win64-portable.zip",
                "sha256": "c" * 64,
                "size": 1024,
            },
        },
        "dual-win",
    )
    for bad_portable in (
        {"url": "http://example.com/a.zip", "sha256": "c" * 64, "size": 1024},
        {"url": "https://example.com/a.exe", "sha256": "c" * 64, "size": 1024},
        {"url": "https://example.com/a.zip", "sha256": "xyz", "size": 1024},
        {"url": "https://example.com/a.zip", "sha256": "c" * 64, "size": 0},
        "not-an-object",
    ):
        try:
            validate_windows_portable_entry({"version": "0.13.1", "portable": bad_portable}, "bad-win")
        except ValueError:
            pass
        else:
            raise AssertionError(f"Expected ValueError for invalid portable metadata: {bad_portable!r}")

    with tempfile.TemporaryDirectory(prefix="lumen-feed-selftest-") as tmp:
        root = Path(tmp)
        key_file = root / "ephemeral-p256.pem"
        _run_openssl(["ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", str(key_file)])
        x963, pubkey_pem = derive_p256_pubkey(key_file)
        ephemeral_b64 = base64.b64encode(x963).decode("ascii")

        # 3. Mismatched expected public key MUST fail loudly.
        try:
            derive_p256_pubkey(key_file, expected_pubkey_b64=DEFAULT_EXPECTED_PUBKEY_B64)
        except ValueError:
            pass
        else:
            raise AssertionError("Expected ValueError on mismatched expected_pubkey_b64")

        # 4. sign-assets produces valid 64-byte raw r||s base64 signatures.
        assets_091 = root / "assets-0.9.1"
        _make_mock_assets(assets_091, "0.9.1")
        sign_assets(assets_091, key_file, expected_pubkey_b64=ephemeral_b64)
        for name in ASSET_MANIFESTS:
            sig_text = (assets_091 / f"{name}.sig").read_text(encoding="utf-8")
            assert len(decode_sig_text(sig_text)) == 64
            verify_bytes((assets_091 / name).read_bytes(), sig_text, pubkey_pem)

        # 5. Initial RC-only feed must NOT fabricate stable manifests.
        assets_rc0 = root / "assets-0.9.0-rc.1"
        _make_mock_assets(assets_rc0, "0.9.0-rc.1")
        feed_rc0 = root / "feed-rc0"
        build_feed(
            assets_rc0, feed_rc0, key_file, "0.9.0-rc.1", expected_pubkey_b64=ephemeral_b64
        )
        _assert_feed_verified(
            feed_rc0,
            {"macos-prerelease.json", "windows-prerelease.json", "mirrors.json"},
            pubkey_pem,
        )

        # 6. GA 0.9.1 initializes both stable and prerelease + default mirrors.json.
        feed_ga1 = root / "feed-0.9.1"
        build_feed(
            assets_091, feed_ga1, key_file, "0.9.1", expected_pubkey_b64=ephemeral_b64
        )
        all_five = set(MANAGED_FEED_JSONS)
        _assert_feed_verified(feed_ga1, all_five, pubkey_pem)
        for channel in ("macos-stable.json", "macos-prerelease.json", "windows-stable.json", "windows-prerelease.json"):
            assert read_manifest_version((feed_ga1 / channel).read_bytes(), channel).normalized == "0.9.1"
        mirrors_obj = json.loads((feed_ga1 / "mirrors.json").read_text(encoding="utf-8"))
        assert mirrors_obj["github_mirrors"] == DEFAULT_GITHUB_MIRRORS
        orig_mirrors_bytes = (feed_ga1 / "mirrors.json").read_bytes()

        # 7. RC 0.10.0-rc.1 preserves 0.9.1 stable, updates prerelease to 0.10.0-rc.1, preserves mirrors.json.
        assets_rc1 = root / "assets-0.10.0-rc.1"
        _make_mock_assets(assets_rc1, "0.10.0-rc.1")
        feed_rc1 = root / "feed-0.10.0-rc.1"
        build_feed(
            assets_rc1,
            feed_rc1,
            key_file,
            "0.10.0-rc.1",
            existing_feed_dir=feed_ga1,
            expected_pubkey_b64=ephemeral_b64,
        )
        _assert_feed_verified(feed_rc1, all_five, pubkey_pem)
        assert read_manifest_version((feed_rc1 / "macos-stable.json").read_bytes(), "macos-stable").normalized == "0.9.1"
        assert read_manifest_version((feed_rc1 / "windows-stable.json").read_bytes(), "windows-stable").normalized == "0.9.1"
        assert read_manifest_version((feed_rc1 / "macos-prerelease.json").read_bytes(), "macos-prerelease").normalized == "0.10.0-rc.1"
        assert read_manifest_version((feed_rc1 / "windows-prerelease.json").read_bytes(), "windows-prerelease").normalized == "0.10.0-rc.1"
        assert (feed_rc1 / "mirrors.json").read_bytes() == orig_mirrors_bytes

        # 8. RC 0.10.0-rc.10 advances prerelease; older RC 0.10.0-rc.2 must NOT downgrade it.
        assets_rc10 = root / "assets-0.10.0-rc.10"
        _make_mock_assets(assets_rc10, "0.10.0-rc.10")
        feed_rc10 = root / "feed-0.10.0-rc.10"
        build_feed(
            assets_rc10,
            feed_rc10,
            key_file,
            "0.10.0-rc.10",
            existing_feed_dir=feed_rc1,
            expected_pubkey_b64=ephemeral_b64,
        )
        _assert_feed_verified(feed_rc10, all_five, pubkey_pem)
        assert read_manifest_version((feed_rc10 / "macos-prerelease.json").read_bytes(), "macos-prerelease").normalized == "0.10.0-rc.10"

        assets_rc2 = root / "assets-0.10.0-rc.2"
        _make_mock_assets(assets_rc2, "0.10.0-rc.2")
        feed_rc2_check = root / "feed-rc2-check"
        build_feed(
            assets_rc2,
            feed_rc2_check,
            key_file,
            "0.10.0-rc.2",
            existing_feed_dir=feed_rc10,
            expected_pubkey_b64=ephemeral_b64,
        )
        _assert_feed_verified(feed_rc2_check, all_five, pubkey_pem)
        assert read_manifest_version((feed_rc2_check / "macos-prerelease.json").read_bytes(), "macos-prerelease").normalized == "0.10.0-rc.10"
        assert read_manifest_version((feed_rc2_check / "macos-stable.json").read_bytes(), "macos-stable").normalized == "0.9.1"

        # 9. GA 0.10.0 upgrades BOTH stable (0.9.1 -> 0.10.0) AND prerelease (0.10.0-rc.10 -> 0.10.0).
        assets_0100 = root / "assets-0.10.0"
        _make_mock_assets(assets_0100, "0.10.0")
        feed_0100 = root / "feed-0.10.0"
        build_feed(
            assets_0100,
            feed_0100,
            key_file,
            "0.10.0",
            existing_feed_dir=feed_rc10,
            expected_pubkey_b64=ephemeral_b64,
        )
        _assert_feed_verified(feed_0100, all_five, pubkey_pem)
        for channel in ("macos-stable.json", "macos-prerelease.json", "windows-stable.json", "windows-prerelease.json"):
            assert read_manifest_version((feed_0100 / channel).read_bytes(), channel).normalized == "0.10.0"

        # 10. Hotfix GA 0.10.1 after 0.11.0-rc.1: updates stable to 0.10.1, preserves prerelease 0.11.0-rc.1.
        assets_0110_rc1 = root / "assets-0.11.0-rc.1"
        _make_mock_assets(assets_0110_rc1, "0.11.0-rc.1")
        feed_0110_rc1 = root / "feed-0.11.0-rc.1"
        build_feed(
            assets_0110_rc1,
            feed_0110_rc1,
            key_file,
            "0.11.0-rc.1",
            existing_feed_dir=feed_0100,
            expected_pubkey_b64=ephemeral_b64,
        )
        assets_0101 = root / "assets-0.10.1"
        _make_mock_assets(assets_0101, "0.10.1")
        feed_0101 = root / "feed-0.10.1"
        custom_mirrors = root / "custom-mirrors.json"
        custom_mirrors.write_text(
            json.dumps(
                {
                    "version": 1,
                    "updated_at": "2026-01-01T00:00:00Z",
                    "github_mirrors": ["https://gh-proxy.org/"],
                },
                indent=2,
            )
            + "\n",
            encoding="utf-8",
        )
        build_feed(
            assets_0101,
            feed_0101,
            key_file,
            "0.10.1",
            existing_feed_dir=feed_0110_rc1,
            mirrors_json=custom_mirrors,
            expected_pubkey_b64=ephemeral_b64,
        )
        _assert_feed_verified(feed_0101, all_five, pubkey_pem)
        assert read_manifest_version((feed_0101 / "macos-stable.json").read_bytes(), "macos-stable").normalized == "0.10.1"
        assert read_manifest_version((feed_0101 / "windows-stable.json").read_bytes(), "windows-stable").normalized == "0.10.1"
        assert read_manifest_version((feed_0101 / "macos-prerelease.json").read_bytes(), "macos-prerelease").normalized == "0.11.0-rc.1"
        assert read_manifest_version((feed_0101 / "windows-prerelease.json").read_bytes(), "windows-prerelease").normalized == "0.11.0-rc.1"
        assert (feed_0101 / "mirrors.json").read_bytes() == custom_mirrors.read_bytes()

        # 11. 1-bit payload tampering MUST fail verification.
        target_data = bytearray((feed_0100 / "macos-stable.json").read_bytes())
        target_sig = (feed_0100 / "macos-stable.json.sig").read_text(encoding="utf-8")
        target_data[0] ^= 0x01
        try:
            verify_bytes(bytes(target_data), target_sig, pubkey_pem)
        except ValueError:
            pass
        else:
            raise AssertionError("Expected verification failure after 1-bit payload tamper")

        # 12. 1-bit signature tampering MUST fail verification.
        sig_raw = bytearray(decode_sig_text(target_sig))
        sig_raw[0] ^= 0x01
        tampered_sig = base64.b64encode(bytes(sig_raw)).decode("ascii") + "\n"
        try:
            verify_bytes((feed_0100 / "macos-stable.json").read_bytes(), tampered_sig, pubkey_pem)
        except ValueError:
            pass
        else:
            raise AssertionError("Expected verification failure after 1-bit signature tamper")

    print("self-test OK: all ECDSA-P256-SHA256 signing, verification, SemVer channel transitions, and tamper checks passed.")


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Sign Lumen update manifests and build/publish the update-feed branch."
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Alias for the `self-test` subcommand.",
    )
    sub = parser.add_subparsers(dest="command")

    p_sign = sub.add_parser(
        "sign-assets",
        help="Sign lumen-update.json and lumen-update-windows.json inside --assets-dir.",
    )
    p_sign.add_argument("--assets-dir", type=Path, required=True)
    p_sign.add_argument("--key-file", type=Path, required=True)
    p_sign.add_argument("--expected-pubkey-b64", default=None)

    p_feed = sub.add_parser(
        "build-feed",
        help="Build signed update-feed directory with SemVer channel preservation.",
    )
    p_feed.add_argument("--assets-dir", type=Path, required=True)
    p_feed.add_argument("--output-dir", type=Path, required=True)
    p_feed.add_argument("--key-file", type=Path, required=True)
    p_feed.add_argument("--version", required=True)
    p_feed.add_argument("--existing-feed-dir", type=Path, default=None)
    p_feed.add_argument("--mirrors-json", type=Path, default=None)
    p_feed.add_argument("--expected-pubkey-b64", default=None)

    p_purge = sub.add_parser(
        "purge-cdn",
        help="Best-effort purge jsDelivr cache for published update-feed files.",
    )
    p_purge.add_argument("--files", nargs="+", required=True)
    p_purge.add_argument("--repo", default=DEFAULT_REPO)
    p_purge.add_argument("--branch", default=DEFAULT_BRANCH)
    p_purge.add_argument("--timeout", type=float, default=10.0)

    sub.add_parser(
        "self-test",
        help="Run end-to-end cryptographic and SemVer channel transition self-tests.",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = _build_parser()
    args = parser.parse_args(argv)

    if args.self_test or args.command == "self-test":
        run_self_test()
        return 0
    if args.command == "sign-assets":
        sign_assets(
            args.assets_dir,
            args.key_file,
            expected_pubkey_b64=args.expected_pubkey_b64,
        )
        return 0
    if args.command == "build-feed":
        build_feed(
            assets_dir=args.assets_dir,
            output_dir=args.output_dir,
            key_file=args.key_file,
            version=args.version,
            existing_feed_dir=args.existing_feed_dir,
            mirrors_json=args.mirrors_json,
            expected_pubkey_b64=args.expected_pubkey_b64,
        )
        return 0
    if args.command == "purge-cdn":
        purge_cdn(
            args.files,
            repo=args.repo,
            branch=args.branch,
            timeout=args.timeout,
        )
        return 0

    parser.print_help(sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
