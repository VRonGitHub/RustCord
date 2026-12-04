# Signing macOS releases

Publishing a GitHub release runs the macOS workflow with Developer ID signing
and Apple notarization. Configure these GitHub Actions repository secrets first:

| Secret | Value |
| --- | --- |
| `MACOS_CERTIFICATE_P12` | Base64-encoded PKCS#12 export of one Developer ID Application certificate and its private key |
| `MACOS_CERTIFICATE_PASSWORD` | Password for the PKCS#12 export |
| `NOTARY_KEY_P8` | Full multiline contents of an App Store Connect team API private key with access to notarization |
| `NOTARY_KEY_ID` | API key ID |
| `NOTARY_ISSUER_ID` | Team API key issuer UUID |

The workflow signs the universal app and disk image, submits the DMG to Apple,
staples the accepted ticket, and computes the downloadable checksum. It checks
Gatekeeper on the DMG and the installed app before attaching the files. A
missing credential or a failed check stops macOS release uploads. After fixing
the cause, rerun the failed release job. Push, pull-request and manual builds
use ad-hoc signing and do not need release credentials.
