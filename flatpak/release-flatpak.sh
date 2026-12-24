#!/bin/bash
# Build, test and publish this app's Flatpak to the Indomitus Group repository.
#
#   ./release-flatpak.sh               build, let you try it, then publish if you say yes
#   ./release-flatpak.sh --no-publish  build and try it only
#
# Keep this file next to the app's Flatpak manifest (com.indomitusgroup.*.yml).
# The version comes from tauri.conf.json, so there's nothing to edit here.
#
# Before running it: build the app as usual (npm run tauri build), point the
# manifest at the new .deb, and add a <release> to the metainfo file. The
# script checks all three.
set -euo pipefail

SERVER="${SERVER:-indomitus}"                      # the ssh name of the server
PUBLISH="${PUBLISH:-/opt/publish-flatpak.sh}"      # the publish script on it
REPO_URL="${REPO_URL:-https://downloads.indomitusgroup.com/flatpak/indomitus.flatpakrepo}"
REMOTE=indomitus
BRANCH=stable                                      # the branch IndomitusOS installs from
WORK="${WORK:-$HOME/flatpak-build}"                # kept outside git

say()  { printf '\n\033[1m%s\033[0m\n' "$*"; }
ok()   { printf '  ok    %s\n' "$*"; }
note() { printf '  note  %s\n' "$*"; }
die()  { printf '\nStopped: %s\n' "$*" >&2; exit 1; }
ask()  { local a; read -r -p "$1 [y/N] " a || a=""; [[ "$a" == [yY] || "$a" == [yY][eE][sS] ]]; }

DO_PUBLISH=1
case "${1:-}" in
    "") ;;
    --no-publish) DO_PUBLISH=0 ;;
    -h|--help) sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) die "unknown option '$1' (try --help)" ;;
esac

for tool in flatpak dpkg-deb python3 ssh scp; do
    command -v "$tool" >/dev/null || die "$tool isn't installed."
done
# Flatpak Builder itself: the Flatpak from Flathub, or a regular package if that's all there is.
if flatpak info org.flatpak.Builder >/dev/null 2>&1; then
    BUILDER=(flatpak run org.flatpak.Builder); BUILDER_NAME="Flatpak Builder (from Flathub)"
elif command -v flatpak-builder >/dev/null; then
    BUILDER=(flatpak-builder); BUILDER_NAME="flatpak-builder (system package)"
else
    die "Flatpak Builder isn't installed. Install it with:
  flatpak install flathub org.flatpak.Builder"
fi

# --- What are we releasing? -------------------------------------------------
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
shopt -s nullglob
manifests=("$HERE"/com.indomitusgroup.*.yml)
[[ ${#manifests[@]} -eq 1 ]] || die "expected one com.indomitusgroup.*.yml next to this script, found ${#manifests[@]}."
MANIFEST="${manifests[0]}"
APP="$(sed -nE "s/^(app-)?id:[[:space:]]*['\"]?([A-Za-z0-9._-]+).*/\2/p" "$MANIFEST" | head -n1)"
[[ -n "$APP" ]] || die "no id: line in $(basename "$MANIFEST")."

PROJECT="$HERE"
while [[ ! -f "$PROJECT/src-tauri/tauri.conf.json" ]]; do
    [[ "$PROJECT" != / ]] || die "can't find src-tauri/tauri.conf.json above $HERE."
    PROJECT="$(dirname "$PROJECT")"
done
read -r VERSION PRODUCT < <(python3 - "$PROJECT/src-tauri/tauri.conf.json" <<'PY'
import json, os, sys
path = sys.argv[1]
conf = json.load(open(path))
v = conf.get("version") or conf.get("package", {}).get("version") or "../package.json"
if v.endswith(".json"):                     # Tauri lets the version point at package.json
    v = json.load(open(os.path.join(os.path.dirname(path), v)))["version"]
name = conf.get("productName") or conf.get("package", {}).get("productName") or "app"
print(v, name.replace(" ", ""))
PY
)
[[ -n "$VERSION" ]] || die "no version in tauri.conf.json."
say "$PRODUCT $VERSION  ($APP)"

# --- Checks -----------------------------------------------------------------
say "Checking"

grep -qE "^branch:[[:space:]]*['\"]?$BRANCH['\"]?[[:space:]]*(#.*)?$" "$MANIFEST" \
    || die "$(basename "$MANIFEST") needs a line saying 'branch: $BRANCH' (under id:). IndomitusOS looks for that branch."
ok "branch is $BRANCH"
ok "building with $BUILDER_NAME"

deb_line="$(grep -vE '^[[:space:]]*#' "$MANIFEST" | sed -nE "s/^[[:space:]-]*path:[[:space:]]*['\"]?([^'\"[:space:]]+\.deb).*/\1/p" | head -n1)"
[[ -n "$deb_line" ]] || die "the manifest has no 'path:' to a .deb."
DEB="$(realpath -m "$(dirname "$MANIFEST")/$deb_line")"
[[ -f "$DEB" ]] || die "the .deb the manifest points to isn't there:
  $DEB
Build the app first, or correct the path."
deb_version="$(dpkg-deb -f "$DEB" Version)"
[[ "$deb_version" == "$VERSION" ]] \
    || die "the manifest's .deb is version $deb_version, but tauri.conf.json says $VERSION."
ok "the .deb is version $VERSION"

metainfo="$HERE/$APP.metainfo.xml"
[[ -f "$metainfo" ]] || die "$(basename "$metainfo") isn't next to the manifest."
python3 - "$metainfo" "$VERSION" <<'PY' || die "add <release version=\"$VERSION\" date=\"$(date +%F)\"/> to $(basename "$metainfo"). Software centers show the version from there."
import sys, xml.etree.ElementTree as ET
sys.exit(sys.argv[2] not in [r.get("version") for r in ET.parse(sys.argv[1]).iter("release")])
PY
ok "$VERSION is listed in the metainfo file"

# Source files changed after the .deb was built?
sources=()
for f in src src-tauri/src src-tauri/capabilities src-tauri/Cargo.toml src-tauri/tauri.conf.json package.json index.html; do
    [[ -e "$PROJECT/$f" ]] && sources+=("$PROJECT/$f")
done
mapfile -t newer < <(find "${sources[@]}" -type f -newer "$DEB" 2>/dev/null | sort)
if [[ ${#newer[@]} -gt 0 ]]; then
    note "${#newer[@]} source file(s) changed after the .deb was built ($(date -r "$DEB" '+%b %-d, %H:%M')):"
    printf '          %s\n' "${newer[@]:0:5}" | sed "s|$PROJECT/||"
    [[ ${#newer[@]} -le 5 ]] || echo "          ..."
    ask "  Use this .deb anyway?" || die "rebuild the app (npm run tauri build), then run this again."
else
    ok "the .deb is newer than the source code"
fi

runtime="$(sed -nE "s/^runtime:[[:space:]]*['\"]?([A-Za-z0-9._-]+).*/\1/p" "$MANIFEST")"
runtime_version="$(sed -nE "s/^runtime-version:[[:space:]]*['\"]?([A-Za-z0-9._-]+).*/\1/p" "$MANIFEST")"
sdk="$(sed -nE "s/^sdk:[[:space:]]*['\"]?([A-Za-z0-9._-]+).*/\1/p" "$MANIFEST")"
for r in "$runtime" "$sdk"; do
    flatpak info "$r//$runtime_version" >/dev/null 2>&1 \
        || die "$r $runtime_version isn't installed. Install it with:
  flatpak install flathub $runtime//$runtime_version $sdk//$runtime_version"
done
ok "$runtime $runtime_version is installed"

# The version people can install right now (empty if there isn't one).
published_version() {
    flatpak remote-add --user --if-not-exists "$REMOTE" "$REPO_URL" >/dev/null 2>&1 || return 0
    flatpak update --user --appstream "$REMOTE" >/dev/null 2>&1 || true
    flatpak remote-ls --user "$REMOTE" --app --columns=application,branch,version 2>/dev/null \
        | awk -v a="$APP" -v b="$BRANCH" '$1==a && $2==b {print ($3==""?"unknown":$3); exit}'
}
if [[ $DO_PUBLISH -eq 1 ]]; then
    current="$(published_version)"
    if [[ -z "$current" ]]; then
        note "not in the repository yet: this will be its first release"
    elif [[ "$current" == "$VERSION" ]]; then
        note "$VERSION is already published. Two different builds shouldn't share a version number."
        ask "  Replace it anyway?" || die "raise the version first (tauri.conf.json, manifest, metainfo)."
    else
        ok "published now: $current"
    fi
fi

# --- Build ------------------------------------------------------------------
say "Building the Flatpak"
BUILD="$WORK/$APP"
mkdir -p "$BUILD"
cd "$BUILD"
"${BUILDER[@]}" --user --install --force-clean --default-branch="$BRANCH" \
    --state-dir="$BUILD/state" --repo="$BUILD/repo" "$BUILD/build" "$MANIFEST"
ok "built, and installed on this computer"

# --- Try it -----------------------------------------------------------------
say "Try it"
echo "  Opening $PRODUCT from the Flatpak. Use it for a minute, especially opening and"
echo "  saving files, then close it."
flatpak run --branch="$BRANCH" "$APP" || note "$PRODUCT closed with an error (see above)"

if [[ $DO_PUBLISH -eq 0 ]]; then
    say "Done. Nothing was published."
    exit 0
fi
echo
ask "Did it work? Publish $PRODUCT $VERSION for everyone?" || die "nothing was published."

# --- Publish ----------------------------------------------------------------
say "Publishing"
bundle="$PRODUCT-$VERSION.flatpak"
flatpak build-bundle repo "$bundle" "$APP" "$BRANCH" \
    --runtime-repo=https://flathub.org/repo/flathub.flatpakrepo
scp "$bundle" "$SERVER:$bundle"
# -t so sudo can ask for your password. The uploaded copy is removed once it's in the repository.
ssh -t "$SERVER" "sudo $PUBLISH \"\$HOME/$bundle\" && rm -f \"\$HOME/$bundle\""

say "Checking the repository"
current="$(published_version)"
[[ "$current" == "$VERSION" ]] || die "it was uploaded, but the repository offers '${current:-nothing}' instead of $VERSION.
Look at what the publish script printed above."
ok "$PRODUCT $VERSION is live"
echo
echo "  People install it with:"
echo "    flatpak remote-add --if-not-exists $REMOTE $REPO_URL"
echo "    flatpak install $REMOTE $APP"
