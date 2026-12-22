# Security Policy

## Supported Versions

Security and privacy fixes are provided on the latest release series (`main` and the latest tagged release / release candidate):

| Version | Supported |
| :--- | :--- |
| Latest release / `main` | Yes |
| Older releases | Please upgrade to the latest release |

## Reporting a Vulnerability

Please **do not** report security or privacy vulnerabilities through public GitHub Issues or Discussions.

Instead, report them privately using GitHub's built-in **Private Vulnerability Reporting**:

- Open a private advisory at: <https://github.com/Surfire/Lumen/security/advisories/new>

Please include as much detail as possible:
- Affected platform and version (macOS / Windows, release tag or commit SHA)
- Clear reproduction steps or proof of concept
- Potential security or privacy impact

We aim to acknowledge reports within **3 business days** and coordinate a fix and disclosure timeline with you.

## Security & Privacy Scope

Lumen runs locally with access to local file metadata, optional clipboard history, and accessibility APIs. Reports involving any of the following boundaries are treated as high priority:

- **Cloud placeholder safety**: Unexpected materialization/download of online-only cloud files (`SF_DATALESS` on macOS, cloud-filter placeholders on Windows)
- **Credential & clipboard privacy**: Bypassing password-field hard-abort or unintended leakage/retention of sensitive clipboard contents
- **Local data & network isolation**: Unintended telemetry, unexpected outbound network requests, or plaintext path/data leaks outside documented local storage
- **Release & updater integrity**: Tampering or verification bypasses in update manifests, checksums, or installers

## Verifying Release Provenance

Official release binaries, archives, and `SHA256SUMS.txt` are accompanied by GitHub Artifact Attestations (SLSA Build Provenance) signed via short-lived OIDC certificates during the official release workflow.

1. Verify SHA-256 checksums against `SHA256SUMS.txt`:
   ```sh
   shasum -a 256 -c SHA256SUMS.txt
   ```
2. Verify build provenance with the [GitHub CLI](https://cli.github.com/):
   ```sh
   gh attestation verify <ARTIFACT_PATH> --repo Surfire/Lumen
   ```

