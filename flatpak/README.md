# indiBudget Flatpak

`com.indomitusgroup.indibudget.yml` builds indiBudget for the Indomitus Group
Flatpak repository. It repackages the Linux `.deb` from the GitHub release, so
the Flatpak runs exactly the binary the release workflow built and tested.
`com.indomitusgroup.indibudget.metainfo.xml` is what software centres show.

## Each release

1. Publish the GitHub release, so its `.deb` can be downloaded.
2. In the manifest, change the `.deb` URL to the new version and set its
   `sha256` (`sha256sum indiBudget_<version>_amd64.deb`).
3. Add a `<release>` at the top of `<releases>` in the metainfo file, then
   check it: `appstreamcli validate flatpak/com.indomitusgroup.indibudget.metainfo.xml`
4. Now and then, move `runtime-version` to the newest GNOME runtime:
   `flatpak remote-ls flathub --runtime | grep org.gnome.Platform`

## Building into the repository

```bash
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak install --user flathub org.gnome.Platform//49 org.gnome.Sdk//49   # the manifest's runtime-version

cd flatpak
flatpak-builder --user --force-clean \
  --repo=/path/to/indomitus-repo \
  --gpg-sign=<your key id> \
  build-dir com.indomitusgroup.indibudget.yml

flatpak build-update-repo --generate-static-deltas \
  --gpg-sign=<your key id> /path/to/indomitus-repo
```

Then upload the repository folder to wherever it is served. To try a build
locally first, use `--install` in place of `--repo=…`, and run it with
`flatpak run com.indomitusgroup.indibudget`.

## What people install

Publish a `.flatpakrepo` file beside the repository so people can add it in one
step. It contains the repository's address and your public signing key
(`gpg --export <your key id> | base64 -w0`):

```ini
[Flatpak Repo]
Title=Indomitus Group
Url=https://<where the repository is served>/
Homepage=https://indomitusgroup.com/
GPGKey=<base64 public key>
```

```bash
flatpak remote-add --if-not-exists indomitus https://<…>/indomitus.flatpakrepo
flatpak install indomitus com.indomitusgroup.indibudget
```

The runtime comes from Flathub, so people need the Flathub remote as well; most
desktops already have it.

## What's different under Flatpak

- **Where the budget lives.** A Flatpak keeps its data in its own folder:
  `~/.var/app/com.indomitusgroup.indibudget/data/indibudget/`, not
  `~/.local/share/indibudget/`. Someone moving from the `.deb`, `.rpm` or
  AppImage brings their budget across with a backup: export from the old
  install, then restore in the Flatpak.
- **Which folders the file picker can see.** The sandbox grants Documents and
  Downloads, read and write, which covers bank statements to import and
  backups. A file anywhere else has to be moved into one of them first. To
  widen it, add `--filesystem=…` lines to `finish-args`, or a person can run
  `flatpak override --user --filesystem=home com.indomitusgroup.indibudget`.
- **Network, notifications and the keychain** are granted in `finish-args`:
  network for SimpleFIN, sharing (TCP 7420) and finding hosts (UDP 5353); the
  notification service for bill reminders; and the Secret Service, where the
  SimpleFIN access link and the pairing key are kept.
- **A blank window on some graphics drivers** (the same WebKit issue as the
  other Linux builds) is worked around with
  `flatpak run --env=WEBKIT_DISABLE_DMABUF_RENDERER=1 com.indomitusgroup.indibudget`.

## Flathub

Flathub would need a build from source, with every Rust crate and npm package
vendored for offline use (`flatpak-cargo-generator` and
`flatpak-node-generator`), and it reviews broad file access. This manifest is
for our own repository only.
