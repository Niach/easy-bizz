# Packaging

Builds the installers. Nothing here publishes anything, and nothing is
installed on the machine: the Linux and the Windows cross build run in
containers. Results land in `target/packaging/dist/`.

| System | Command | Result |
|---|---|---|
| Linux | `packaging/linux/build.sh`, then `packaging/linux/smoke.sh` | `easy-bizz-<version>-x86_64.AppImage`, `easy-bizz_<version>_amd64.deb` |
| Windows, on Windows | `packaging/windows/build-native.sh exe`, then `… installer` (Git Bash) | `easy-bizz-<version>-x86_64-setup.exe` |
| Windows, from Linux | `packaging/windows/build.sh` | the same, for testing |
| macOS | `packaging/macos/build.sh` | `easy-bizz-<version>-universal.dmg` |

The containers need Docker, or Podman with `DOCKER=podman`.
`.github/workflows/build.yml` runs all of this on GitHub's machines, by hand
only ("Run workflow"), and keeps the results as artifacts of the run.

The version is `workspace.package.version` in `Cargo.toml`. The programs are
built with the `dist` profile.

## What to expect

- **Linux**: built on Ubuntu 22.04, so it needs glibc 2.35 or newer. The
  AppImage brings libxkbcommon along; X11 or Wayland and the graphics driver
  come from the system. Known problem: with the *software* Vulkan driver of
  Ubuntu 22.04 (Mesa 23.2, for example in a virtual machine without a graphics
  card) the window stays empty.
- **Windows**: 64-bit Windows 10 or newer. Installs per user, without
  administrator rights. Uninstalling removes the program, never the data.
- **macOS**: 13 or newer, Apple silicon and Intel in one file.

No file types are registered on any system.

## Signing

Everything also builds unsigned; Windows SmartScreen and macOS Gatekeeper then
warn or block a downloaded copy. To sign in the workflow, create the GitHub
environment `signing`, restrict it to the branch `main`, and store there:

| Name | Kind | What |
|---|---|---|
| `MACOS_CERT_P12`, `MACOS_CERT_PASSWORD` | secret | the Developer ID Application certificate (base64 of the `.p12`) and its password |
| `NOTARY_KEY`, `NOTARY_KEY_ID`, `NOTARY_ISSUER_ID` | secret | an App Store Connect API key (base64 of the `.p8`), its id and issuer |
| `AZURE_TENANT_ID`, `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET` | secret | an app registration with the role "Artifact Signing Certificate Profile Signer" |
| `WINDOWS_SIGNING_ENDPOINT`, `WINDOWS_SIGNING_ACCOUNT`, `WINDOWS_SIGNING_PROFILE` | variable | the Azure Artifact Signing account |

Missing values only cause a warning. On Windows, `easy-bizz.exe` and the setup
program are signed; the uninstaller, which the setup program creates, is not.

## Licences

`packaging/licences/check.sh` fails when a crate's licence is not allowed in
`deny.toml`. `notices.sh` writes the `THIRD-PARTY-NOTICES.txt` that every
package contains.

## Icon

`icons/easy-bizz.svg` is a placeholder. After changing it, run
`packaging/icons/build.sh` and commit the results.
