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

## Updates

easy-bizz looks at the releases of this repository, early versions included,
and installs a newer one by itself (`crates/updater`). It accepts a file only
if its checksum is in the release's `SHA256SUMS.txt` and
`SHA256SUMS.txt.minisig` is a signature of one of the keys in
`crates/updater/src/trust.rs`. So a release carries, beside the installers with
their unchanged names, both files from the artifact `easy-bizz-sums`; without
them nobody is offered the version. Deleting a release takes it back for
everyone who has not installed it yet.

The private key (minisign, without a password) is the secret
`EASY_BIZZ_UPDATE_KEY` of the environment `signing`. That is its only copy, and
GitHub does not show it again.

- **Changing the key**: make a new one, add its public half to `KEYS` as a
  second entry, and publish that version still signed with the old key. After
  it, replace the secret; releases are then signed with the new key. An
  installed version that missed the step in between takes it first, by itself.
  Remove the old entry in a later version. Keep the release in between: it is
  the way to the new key.
- **If the key is lost** (the secret or the repository is deleted): nothing
  installed breaks, but no installed version accepts an update any more. A new
  key goes into `KEYS`, and everybody has to download and install that version
  by hand once. The same is true if a second key was never added in time.
- **If the key gets into other hands**: change it at once as above. Whoever has
  it still needs to be able to publish a release here to do harm.

A new key goes straight into the secret, without a file:

```sh
d=$(mktemp -d); mkfifo -m 600 "$d/key"
gh secret set EASY_BIZZ_UPDATE_KEY -R Niach/easy-bizz --env signing < "$d/key" &
minisign -G -f -W -p "$d/public" -s "$d/key" > /dev/null; wait
cat "$d/public"; rm -r "$d"
```

`.github/workflows/update-test.yml` installs a build on all three systems and
lets it update itself (`packaging/update-test/run.py`): with the app open and
closed, with a broken download, a wrong signature, no network, and versions
that do not start or cannot read the data. Run it before a release that
touches any of this. The `.deb` belongs to the system's package manager:
there easy-bizz only says that there is a new version.

## Accounts at the bank

The banks only answer programs that the Deutsche Kreditwirtschaft has
registered. The number of the official builds is the repository secret
`EASY_BIZZ_FINTS_PRODUCT`; it is never in the repository. Without it a build
does not offer to read accounts straight from the bank, statements as files
work the same.

## Licences

`packaging/licences/check.sh` fails when a crate's licence is not allowed in
`deny.toml`. `notices.sh` writes the `THIRD-PARTY-NOTICES.txt` that every
package contains.

## Icon

`icons/easy-bizz.svg` is a placeholder. After changing it, run
`packaging/icons/build.sh` and commit the results.
