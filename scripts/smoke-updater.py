#!/usr/bin/env python3
"""Run the real updater against a loopback-only signed release, with isolated app copies."""

import base64
from functools import partial
import hashlib
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import json
import os
from pathlib import Path
import plistlib
import socket
import subprocess
import sys
import tempfile
from threading import Thread
from unittest.mock import patch
import zipfile

sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location('fixtures', Path(__file__).with_name('smoke-install-app.py'))
fixtures = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixtures)
command = fixtures.command
BUILT = Path(__file__).resolve().parents[1] / 'target/Lumen.app'


def info(app):
    return plistlib.loads((app / 'Contents/Info.plist').read_bytes())


def build_copy(app, version, build, signer, keychain):
    command('/usr/bin/ditto', BUILT, app)
    metadata = app / 'Contents/Info.plist'
    plist = info(app)
    plist.update(CFBundleVersion=build, CFBundleShortVersionString=version)
    metadata.write_bytes(plistlib.dumps(plist))
    with patch.dict(os.environ, LUMEN_SIGN_IDENTITY=signer, LUMEN_SIGN_KEYCHAIN=str(keychain)):
        fixtures.installer.sign_build(app)
    return app


class Handler(SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path == '/redirect.zip':
            self.send_response(302)
            self.send_header('Location', '/upgrade.zip')
            self.end_headers()
        elif self.path == '/outside.zip':
            self.send_response(302)
            self.send_header('Location', 'http://example.invalid/upgrade.zip')
            self.end_headers()
        else:
            super().do_GET()


def unused_loopback_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(('127.0.0.1', 0))
        return sock.getsockname()[1]


def generate_p256_keypair(work, tag):
    pem = work / f'p256-{tag}.pem'
    command('/usr/bin/openssl', 'ecparam', '-name', 'prime256v1', '-genkey', '-noout', '-out', pem)
    spki = subprocess.run(
        ['/usr/bin/openssl', 'ec', '-in', str(pem), '-pubout', '-outform', 'DER'],
        check=True,
        capture_output=True,
    ).stdout
    assert len(spki) == 91 and spki[26] == 0x04, f'Unexpected P-256 SPKI DER format: len={len(spki)}'
    pub_x963 = spki[26:]
    assert len(pub_x963) == 65
    return pem, base64.b64encode(pub_x963).decode('ascii')


def der_ecdsa_to_raw_p1363(der_bytes):
    idx = 0
    assert der_bytes[idx] == 0x30, 'Expected ASN.1 SEQUENCE'
    idx += 1
    seq_len = der_bytes[idx]
    idx += 1
    if seq_len & 0x80:
        len_bytes = seq_len & 0x7F
        seq_len = int.from_bytes(der_bytes[idx:idx + len_bytes], 'big')
        idx += len_bytes
    assert idx + seq_len == len(der_bytes)

    def read_int(pos):
        assert der_bytes[pos] == 0x02, 'Expected ASN.1 INTEGER'
        nlen = der_bytes[pos + 1]
        val_bytes = der_bytes[pos + 2:pos + 2 + nlen]
        return int.from_bytes(val_bytes, 'big'), pos + 2 + nlen

    r, idx = read_int(idx)
    s, idx = read_int(idx)
    assert idx == len(der_bytes)
    return r.to_bytes(32, 'big') + s.to_bytes(32, 'big')


def sign_p256_raw_base64(pem, payload):
    der = subprocess.run(
        ['/usr/bin/openssl', 'dgst', '-sha256', '-sign', str(pem)],
        input=payload,
        check=True,
        capture_output=True,
    ).stdout
    raw = der_ecdsa_to_raw_p1363(der)
    return (base64.b64encode(raw).decode('ascii') + '\n').encode('utf-8')


class MirrorHandler(SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        root = Path(self.directory)
        if self.path.startswith('/cdn/'):
            rel = self.path[len('/cdn/'):]
            target = root / 'cdn' / rel
        elif self.path.startswith('/mirror/http://'):
            proxied = self.path[len('/mirror/'):]
            filename = proxied.rsplit('/', 1)[-1]
            target = root / 'mirror' / filename
        elif self.path.startswith('/tampered-mirror/http://'):
            proxied = self.path[len('/tampered-mirror/'):]
            filename = proxied.rsplit('/', 1)[-1]
            if filename.endswith('.zip'):
                body = b'PK\x03\x04tampered-archive-payload'
                self.send_response(200)
                self.send_header('Content-Type', 'application/zip')
                self.send_header('Content-Length', str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return
            target = root / 'mirror' / filename
        else:
            self.send_error(404)
            return

        if not target.is_file():
            self.send_error(404)
            return
        body = target.read_bytes()
        self.send_response(200)
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def exercise(work, keychain, password):
    a, b = (fixtures.test_identity(work, keychain, tag) for tag in ('a', 'b'))
    command('/usr/bin/security', 'set-key-partition-list', '-S', 'apple-tool:,apple:', '-s', '-k', password, keychain)
    baseline = build_copy(work / 'base/Lumen.app', '0.4.0', '20', a, keychain)
    public = work / 'public'
    public.mkdir()
    for name, signer in [('upgrade', a), ('other', b)]:
        source = build_copy(work / name / 'Lumen.app', '0.5.0', '21', signer, keychain)
        with zipfile.ZipFile(public / f'{name}.zip', 'w', compression=zipfile.ZIP_DEFLATED) as archive:
            for path in [source, *sorted(source.rglob('*'))]:
                archive.write(path, path.relative_to(source.parent))

    with ThreadingHTTPServer(('127.0.0.1', 0), partial(Handler, directory=str(public))) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        base = f'http://127.0.0.1:{server.server_port}'
        digest = lambda filename: hashlib.sha256((public / filename).read_bytes()).hexdigest()

        def manifest(name, url, sha256, signer='a', build='21'):
            payload = dict(version='0.5.0', build=build, url=f'{base}/{url}', sha256=sha256, notes='Synthetic release')
            command('/usr/bin/openssl', 'cms', '-sign', '-binary', '-nodetach', '-md', 'sha256', '-outform', 'DER',
                    '-signer', work / f'identity-{signer}.crt', '-inkey', work / f'identity-{signer}.key',
                    '-out', public / f'{name}.cms', data=json.dumps(payload).encode())

        sha = digest('upgrade.zip')
        manifest('good', 'redirect.zip', sha)
        manifest('bad-digest', 'upgrade.zip', '0' * 64)
        manifest('bad-app-signer', 'other.zip', digest('other.zip'))
        manifest('bad-feed-signer', 'upgrade.zip', sha, signer='b')
        manifest('bad-version', 'upgrade.zip', sha, build='22')
        manifest('bad-redirect', 'outside.zip', sha)
        tampered = (public / 'good.cms').read_bytes().replace(b'Synthetic release', b'Synthetic Release')
        (public / 'tampered.cms').write_bytes(tampered)
        ad_hoc_only = json.dumps(
            dict(version='0.5.0', build='21', url=f'{base}/upgrade.zip', sha256=sha, notes='Synthetic release')
        ).encode()
        ad_hoc_same = json.dumps(
            dict(version='0.4.0', build='20', url=f'{base}/upgrade.zip', sha256=sha, notes='Synthetic release')
        ).encode()
        (public / 'ad-hoc-only.json').write_bytes(ad_hoc_only)
        (public / 'ad-hoc-same.json').write_bytes(ad_hoc_same)
        (public / 'tampered').write_bytes(ad_hoc_only)
        (public / 'tampered.json').write_bytes(ad_hoc_only)
        (public / 'tampered.json.cms').write_bytes(tampered)
        (public / 'bad-feed-signer').write_bytes(ad_hoc_only)
        (public / 'bad-feed-signer.json').write_bytes(ad_hoc_only)
        (public / 'bad-feed-signer.json.cms').write_bytes((public / 'bad-feed-signer.cms').read_bytes())

        def run(app, name, *options, host=base):
            result = subprocess.run([app / 'Contents/MacOS/Lumen', '--updater-smoke', f'{host}/{name}.cms', *options],
                                    text=True, capture_output=True, timeout=30)
            return result.returncode, result.stdout + result.stderr

        def transaction(case, expected, *options):
            app = work / case / 'Applications/Lumen.app'
            command('/usr/bin/ditto', baseline, app)
            inode = app.stat().st_ino
            result, output = run(app, 'good' if case.startswith('good') else case, *options)
            assert expected in output, (case, result, output)
            backups = list(app.parent.glob('.Lumen-backup-*'))
            if case in ('good', 'good-relaunch'):
                assert result == 0 and info(app)['CFBundleVersion'] == '21', output
                [backup] = backups
                previous = backup / 'Lumen.app'
                assert previous.stat().st_ino == inode and info(previous) == info(baseline)
                fixtures.installer.verify_bundle(previous)
                assert run(app, 'good', host=base.replace('127.0.0.1', 'localhost')) == (0, 'No newer release\n')
            else:
                assert result == 1 and app.stat().st_ino == inode and info(app) == info(baseline), output
                assert not backups, backups
            fixtures.installer.verify_bundle(app)
            print(f'PASS: {case} — {expected}')

        try:
            transaction('good', 'Installed 0.5.0 (build 21)')
            transaction('good-relaunch', 'relaunched:', 'relaunch-hook')
            transaction('bad-digest', 'SHA-256 does not match')
            transaction('bad-app-signer', "does not satisfy this installation's signing requirement")
            transaction('bad-feed-signer', "manifest's signature does not match")
            transaction('tampered', "manifest's signature does not match")
            transaction('bad-version', 'signed app version does not match')
            transaction('bad-redirect', 'server did not return a download')
            transaction('good-rollback', 'previous app was restored. Simulated post-swap failure', 'fail-after-swap')
            ad_hoc_app = work / 'ad-hoc-fallback/Applications/Lumen.app'
            command('/usr/bin/ditto', baseline, ad_hoc_app)
            inode = ad_hoc_app.stat().st_ino
            result, output = run(ad_hoc_app, 'ad-hoc-only.json', 'ad-hoc-fallback')
            expected = 'Ad-hoc release 0.5.0 (build 21); installableInPlace=false'
            assert result == 0 and expected in output, ('ad-hoc-fallback', result, output)
            assert ad_hoc_app.stat().st_ino == inode and info(ad_hoc_app) == info(baseline), output
            assert not list(ad_hoc_app.parent.glob('.Lumen-backup-*'))
            assert run(ad_hoc_app, 'ad-hoc-same.json', 'ad-hoc-fallback') == (0, 'No newer release\n')
            for rejected in ('tampered.json', 'bad-feed-signer.json'):
                bad_result, bad_output = run(ad_hoc_app, rejected, 'ad-hoc-fallback')
                assert bad_result == 1 and "manifest's signature does not match" in bad_output, (
                    rejected, bad_result, bad_output
                )
            fixtures.installer.verify_bundle(ad_hoc_app)
            print(f'PASS: ad-hoc-fallback — {expected}')

            # Verify ad-hoc community build supports verified in-place atomic swap + SHA-256 check.
            ad_hoc_base = work / 'ad-hoc-base/Lumen.app'
            command('/usr/bin/ditto', BUILT, ad_hoc_base)
            p_base = info(ad_hoc_base)
            p_base.update(CFBundleVersion='20', CFBundleShortVersionString='0.4.0')
            (ad_hoc_base / 'Contents/Info.plist').write_bytes(plistlib.dumps(p_base))
            command('/usr/bin/codesign', '--force', '--sign', '-', '--deep', str(ad_hoc_base))

            ad_hoc_new = work / 'ad-hoc-new/Lumen.app'
            command('/usr/bin/ditto', BUILT, ad_hoc_new)
            p_new = info(ad_hoc_new)
            p_new.update(CFBundleVersion='21', CFBundleShortVersionString='0.5.0')
            (ad_hoc_new / 'Contents/Info.plist').write_bytes(plistlib.dumps(p_new))
            command('/usr/bin/codesign', '--force', '--sign', '-', '--deep', str(ad_hoc_new))
            with zipfile.ZipFile(public / 'ad-hoc-upgrade.zip', 'w', compression=zipfile.ZIP_DEFLATED) as archive:
                for path in [ad_hoc_new, *sorted(ad_hoc_new.rglob('*'))]:
                    archive.write(path, path.relative_to(ad_hoc_new.parent))
            ad_hoc_sha = digest('ad-hoc-upgrade.zip')
            (public / 'ad-hoc-install.json').write_bytes(json.dumps(
                dict(version='0.5.0', build='21', url=f'{base}/ad-hoc-upgrade.zip', sha256=ad_hoc_sha, notes='Community RC')
            ).encode())
            (public / 'ad-hoc-bad-sha.json').write_bytes(json.dumps(
                dict(version='0.5.0', build='21', url=f'{base}/ad-hoc-upgrade.zip', sha256='0' * 64, notes='Bad SHA')
            ).encode())

            ad_hoc_target = work / 'ad-hoc-in-place/Applications/Lumen.app'
            command('/usr/bin/ditto', ad_hoc_base, ad_hoc_target)
            bad_res = subprocess.run(
                [ad_hoc_target / 'Contents/MacOS/Lumen', '--updater-smoke', f'{base}/ad-hoc-bad-sha.json', 'ad-hoc-in-place'],
                text=True, capture_output=True, timeout=30
            )
            assert bad_res.returncode == 1 and 'SHA-256 does not match' in (bad_res.stdout + bad_res.stderr), (
                bad_res.returncode, bad_res.stdout, bad_res.stderr
            )
            ok_res = subprocess.run(
                [ad_hoc_target / 'Contents/MacOS/Lumen', '--updater-smoke', f'{base}/ad-hoc-install.json', 'ad-hoc-in-place'],
                text=True, capture_output=True, timeout=30
            )
            ok_out = ok_res.stdout + ok_res.stderr
            assert ok_res.returncode == 0 and 'Installed ad-hoc 0.5.0 (build 21)' in ok_out, (ok_res.returncode, ok_out)
            assert info(ad_hoc_target)['CFBundleVersion'] == '21', info(ad_hoc_target)
            print('PASS: ad-hoc-in-place — Installed ad-hoc 0.5.0 (build 21)')

            # Verify ECDSA P-256 detached .sig + CDN/mirror fallback for manifest and archive.
            p256_good_pem, p256_good_pub = generate_p256_keypair(work, 'good')
            p256_other_pem, _ = generate_p256_keypair(work, 'other')
            dead_port = unused_loopback_port()
            dead_base = f'http://127.0.0.1:{dead_port}'

            mirror_root = work / 'mirror-server'
            cdn_dir = mirror_root / 'cdn'
            mirror_files = mirror_root / 'mirror'
            cdn_dir.mkdir(parents=True)
            mirror_files.mkdir(parents=True)

            # Copy ad-hoc-upgrade.zip into mirror store.
            (mirror_files / 'ad-hoc-upgrade.zip').write_bytes((public / 'ad-hoc-upgrade.zip').read_bytes())

            # Manifest points to unreachable primary URL so archive MUST fall back to loopback mirror.
            stable_payload = json.dumps(dict(
                version='0.5.0',
                build='21',
                url=f'{dead_base}/ad-hoc-upgrade.zip',
                sha256=ad_hoc_sha,
                notes='Signed CDN/mirror release',
            )).encode('utf-8')
            stable_sig = sign_p256_raw_base64(p256_good_pem, stable_payload)
            (mirror_files / 'lumen-update.json').write_bytes(stable_payload)
            (mirror_files / 'lumen-update.json.sig').write_bytes(stable_sig)

            prerelease_payload = json.dumps(dict(
                version='0.5.0-rc.1',
                build='21',
                url=f'{dead_base}/ad-hoc-upgrade.zip',
                sha256=ad_hoc_sha,
                notes='Signed prerelease CDN feed',
            )).encode('utf-8')
            (cdn_dir / 'macos-prerelease.json').write_bytes(prerelease_payload)
            (cdn_dir / 'macos-prerelease.json.sig').write_bytes(sign_p256_raw_base64(p256_good_pem, prerelease_payload))

            with ThreadingHTTPServer(('127.0.0.1', 0), partial(MirrorHandler, directory=str(mirror_root))) as mirror_srv:
                mthread = Thread(target=mirror_srv.serve_forever, daemon=True)
                mthread.start()
                mbase = f'http://127.0.0.1:{mirror_srv.server_port}'
                try:
                    def run_mirror_case(case_name, spec_dict):
                        app = work / case_name / 'Applications/Lumen.app'
                        command('/usr/bin/ditto', ad_hoc_base, app)
                        spec_path = work / f'{case_name}-spec.json'
                        spec_path.write_text(json.dumps(spec_dict), encoding='utf-8')
                        res = subprocess.run(
                            [
                                app / 'Contents/MacOS/Lumen',
                                '--updater-smoke',
                                f'{dead_base}/lumen-update.json',
                                'mirror-fallback',
                                str(spec_path),
                            ],
                            text=True,
                            capture_output=True,
                            timeout=30,
                        )
                        return app, res.returncode, res.stdout + res.stderr

                    # Case 1a: Tampered JSON rejected by P-256 verification.
                    (cdn_dir / 'macos-stable.json').write_bytes(stable_payload.replace(b'Signed CDN/mirror', b'Tampered CDN/mirror'))
                    (cdn_dir / 'macos-stable.json.sig').write_bytes(stable_sig)
                    _, rc, out = run_mirror_case('p256-tampered-json', dict(
                        cdnBases=[f'{mbase}/cdn/'],
                        mirrorPrefixes=[],
                        publicKeyBase64=p256_good_pub,
                        channel='stable',
                        install=False,
                    ))
                    assert rc == 1 and 'ECDSA signature' in out, ('p256-tampered-json', rc, out)
                    print('PASS: p256-tampered-json — rejected tampered JSON')

                    # Case 1b: Wrong signer .sig rejected by P-256 verification.
                    (cdn_dir / 'macos-stable.json').write_bytes(stable_payload)
                    (cdn_dir / 'macos-stable.json.sig').write_bytes(sign_p256_raw_base64(p256_other_pem, stable_payload))
                    _, rc, out = run_mirror_case('p256-wrong-key', dict(
                        cdnBases=[f'{mbase}/cdn/'],
                        mirrorPrefixes=[],
                        publicKeyBase64=p256_good_pub,
                        channel='stable',
                        install=False,
                    ))
                    assert rc == 1 and 'ECDSA signature' in out, ('p256-wrong-key', rc, out)
                    print('PASS: p256-wrong-key — rejected signature from wrong key')

                    # Case 1c: Corrupt .sig rejected by P-256 verification.
                    (cdn_dir / 'macos-stable.json.sig').write_bytes(b'corrupted-not-base64!!!\n')
                    _, rc, out = run_mirror_case('p256-corrupt-sig', dict(
                        cdnBases=[f'{mbase}/cdn/'],
                        mirrorPrefixes=[],
                        publicKeyBase64=p256_good_pub,
                        channel='stable',
                        install=False,
                    ))
                    assert rc == 1 and 'ECDSA signature' in out, ('p256-corrupt-sig', rc, out)
                    print('PASS: p256-corrupt-sig — rejected corrupted signature')

                    # Restore valid signed macos-stable.json + mirrors.json on CDN.
                    (cdn_dir / 'macos-stable.json').write_bytes(stable_payload)
                    (cdn_dir / 'macos-stable.json.sig').write_bytes(stable_sig)
                    mirrors_payload = json.dumps(dict(
                        version=1,
                        updated_at='2026-12-08T00:00:00Z',
                        github_mirrors=[f'{mbase}/mirror/'],
                    )).encode('utf-8')
                    (cdn_dir / 'mirrors.json').write_bytes(mirrors_payload)
                    (cdn_dir / 'mirrors.json.sig').write_bytes(sign_p256_raw_base64(p256_good_pem, mirrors_payload))

                    # Case 2: Primary unreachable -> CDN signed manifest + signed mirrors.json -> mirror archive -> installs cleanly.
                    app2, rc, out = run_mirror_case('cdn-and-mirrors-json-install', dict(
                        cdnBases=[f'{mbase}/cdn/'],
                        mirrorPrefixes=[],
                        publicKeyBase64=p256_good_pub,
                        channel='stable',
                        install=True,
                    ))
                    assert rc == 0 and 'Installed via mirror 0.5.0 (build 21)' in out, ('cdn-and-mirrors-json-install', rc, out)
                    assert info(app2)['CFBundleVersion'] == '21', info(app2)
                    assert len(list(app2.parent.glob('.Lumen-backup-*'))) == 1
                    print('PASS: cdn-and-mirrors-json-install — Installed via mirror 0.5.0 (build 21)')

                    # Case 3: Primary + CDN unreachable -> mirror prefix for BOTH manifest (.json + .sig) and archive .zip -> installs cleanly.
                    app3, rc, out = run_mirror_case('mirror-only-fallback-install', dict(
                        cdnBases=[f'{dead_base}/cdn/'],
                        mirrorPrefixes=[f'{mbase}/mirror/'],
                        stableMirrorTarget=f'{dead_base}/lumen-update.json',
                        publicKeyBase64=p256_good_pub,
                        channel='stable',
                        install=True,
                    ))
                    assert rc == 0 and 'Installed via mirror 0.5.0 (build 21)' in out, ('mirror-only-fallback-install', rc, out)
                    assert info(app3)['CFBundleVersion'] == '21', info(app3)
                    print('PASS: mirror-only-fallback-install — Installed via mirror 0.5.0 (build 21)')

                    # Case 4: Prerelease primary API unreachable -> CDN signed macos-prerelease.json + .sig accepted.
                    _, rc, out = run_mirror_case('prerelease-cdn-fallback', dict(
                        cdnBases=[f'{mbase}/cdn/'],
                        mirrorPrefixes=[],
                        prereleaseAPI=f'{dead_base}/releases',
                        publicKeyBase64=p256_good_pub,
                        channel='prerelease',
                        install=False,
                    ))
                    assert rc == 0 and 'Mirror release 0.5.0-rc.1 (build 21); installableInPlace=true' in out, (
                        'prerelease-cdn-fallback', rc, out
                    )
                    print('PASS: prerelease-cdn-fallback — Mirror release 0.5.0-rc.1 (build 21); installableInPlace=true')

                    # Case 5: Tampered .zip served by mirror rejected by SHA-256 mismatch.
                    tampered_mirrors = json.dumps(dict(
                        version=1,
                        updated_at='2026-12-08T00:00:00Z',
                        github_mirrors=[f'{mbase}/tampered-mirror/'],
                    )).encode('utf-8')
                    (cdn_dir / 'mirrors.json').write_bytes(tampered_mirrors)
                    (cdn_dir / 'mirrors.json.sig').write_bytes(sign_p256_raw_base64(p256_good_pem, tampered_mirrors))
                    app5, rc, out = run_mirror_case('mirror-tampered-zip', dict(
                        cdnBases=[f'{mbase}/cdn/'],
                        mirrorPrefixes=[],
                        publicKeyBase64=p256_good_pub,
                        channel='stable',
                        install=True,
                    ))
                    assert rc == 1 and 'SHA-256 does not match' in out, ('mirror-tampered-zip', rc, out)
                    assert info(app5)['CFBundleVersion'] == '20', info(app5)
                    assert not list(app5.parent.glob('.Lumen-backup-*'))
                    print('PASS: mirror-tampered-zip — rejected tampered mirror ZIP by SHA-256 mismatch')

                    # Case 6: First mirror serves tampered .zip, second mirror serves valid .zip -> succeeds cleanly.
                    multi_mirrors = json.dumps(dict(
                        version=1,
                        updated_at='2026-12-08T00:00:00Z',
                        github_mirrors=[f'{mbase}/tampered-mirror/', f'{mbase}/mirror/'],
                    )).encode('utf-8')
                    (cdn_dir / 'mirrors.json').write_bytes(multi_mirrors)
                    (cdn_dir / 'mirrors.json.sig').write_bytes(sign_p256_raw_base64(p256_good_pem, multi_mirrors))
                    app6, rc, out = run_mirror_case('mirror-tampered-then-good', dict(
                        cdnBases=[f'{mbase}/cdn/'],
                        mirrorPrefixes=[],
                        publicKeyBase64=p256_good_pub,
                        channel='stable',
                        install=True,
                    ))
                    assert rc == 0 and 'Installed via mirror 0.5.0 (build 21)' in out, ('mirror-tampered-then-good', rc, out)
                    assert info(app6)['CFBundleVersion'] == '21', info(app6)
                    print('PASS: mirror-tampered-then-good — skipped tampered mirror and installed from second mirror')
                finally:
                    mirror_srv.shutdown()
                    mthread.join()
        finally:
            server.shutdown()
            thread.join()


if __name__ == '__main__':
    settings = fixtures.keychain_settings()
    with tempfile.TemporaryDirectory(prefix='lumen-updater-smoke-') as directory:
        work = Path(directory).resolve()
        keychain, password = fixtures.create_keychain(work, settings)
        try:
            exercise(work, keychain, password)
        finally:
            command('/usr/bin/security', 'delete-keychain', keychain)
            assert fixtures.keychain_settings() == settings, 'Default keychain or search list changed'
