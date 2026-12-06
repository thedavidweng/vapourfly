# Self-updating GUI with zipsign-signed release archives

## Status

Accepted and implemented.

## Context

Vapourfly ships the same GUI as a macOS app bundle, a Windows zip, a Linux tar
archive, and a Linux AppImage. The AppImage already has zsync delta updates;
the other formats required users to download and replace release archives
manually. GPUI and gpui-kit do not provide an updater, Zed's updater is not a
reusable published crate, and `cargo-packager-updater` does not fit the Windows
zip or the macOS archive layout.

## Decision

- Use the `self_update` crate, pinned exactly to `=1.3.4`, in only
  `vapourfly-gui`. The GUI checks GitHub Releases at most once per launch,
  asks before installing, then replaces itself and relaunches. 1.3.4 uses
  zip 9 and zipsign-api 0.3; the original `=1.3.0` pin pulled zip 8, which
  has security advisories fixed only in zip 9.
- Sign release archives with the zipsign CLI 0.3.0, matching the
  zipsign-api 0.3 used by `self_update`. The raw 32-byte Ed25519 public key is
  committed at `crates/gui/src/updater.pub`; the private key remains only in
  release secrets, base64-encoded because zipsign writes a binary key file.
  zipsign 0.3 still reads the raw key files written by 0.2 and keeps the same
  signature format.
- Keep the existing archive names and directory layouts. Signing happens after
  an archive receives its final name because the file name is the signature
  context.
- The macOS update replaces the whole `Vapourfly.app` bundle so its resources
  and signature stay consistent. Windows and Linux replace `vapourfly-gui`.
- The CLI in the same archive is not self-updated. The AppImage is excluded
  from in-app updates when `$APPIMAGE` is set and keeps its zsync update flow.
- Update errors are logged and do not crash the GUI. Update checks are disabled
  in `--offline` and `--ui-demo` modes, preserving offline's no-network
  contract and demo determinism.

## Consequences

- Users on the tar, zip, and app-bundle formats can update without manually
  downloading a release. CLI users still install updates explicitly.
- Releases now fail if zipsign signing or verification fails, preventing
  unsigned or tampered archives from being accepted by the updater.
- Unauthenticated GitHub API rate limits apply to update checks, so checking
  once per launch is intentional.
- Windows executables and zips remain unsigned, so SmartScreen may warn after
  an update.
