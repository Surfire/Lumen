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

## Verifying release provenance

For releases that include provenance verification instructions, the release workflow signs a [GitHub build attestation](https://docs.github.com/en/actions/how-tos/secure-your-work/use-artifact-attestations/use-artifact-attestations) covering the installers, archives, manifests and `SHA256SUMS.txt`. Older releases may lack attestations.

Use the [GitHub CLI](https://cli.github.com/manual/gh_attestation_verify) with the downloaded file and the commit SHA of the release tag. For example, from a checkout containing that tag, replace `vX.Y.Z` and the filename below.

```sh
commit=$(git rev-parse --verify 'vX.Y.Z^{commit}') &&
gh attestation verify Lumen-macos-universal.zip --repo Surfire/Lumen \
  --signer-workflow Surfire/Lumen/.github/workflows/release.yml --source-digest "$commit"
```

For a full download, verify `SHA256SUMS.txt` the same way, then run `shasum -a 256 -c SHA256SUMS.txt` in the asset directory. The updater continues to verify its own signed manifests.
