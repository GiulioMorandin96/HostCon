#!/bin/sh
# Builds HostCon.app around the hostcon binary and puts it in HostCon-<version>-macOS.dmg,
# with a link to Applicazioni and «Primo avvio.txt». Only tools that come with macOS: sips,
# iconutil, codesign (ad hoc signature, ADR-0009) and hdiutil. Run on a Mac:
#   packaging/macos/build-dmg.sh <version> <path of hostcon> <output folder>
set -eu

version=$1
binary=$2
out=$3
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

app="$work/dmg/HostCon.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/hostcon"
sed "s/@VERSION@/$version/g" "$here/Info.plist" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"

# The icon, at every size macOS asks for, from the 1024 px drawing of assets/icona.ps1.
iconset="$work/HostCon.iconset"
mkdir "$iconset"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$root/assets/icon-1024.png" --out "$iconset/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" "$root/assets/icon-1024.png" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/HostCon.icns"

# Ad hoc: Apple Silicon runs nothing unsigned. No Developer ID and no notarization.
codesign --force --sign - "$app"
codesign --verify --strict "$app"

ln -s /Applications "$work/dmg/Applicazioni"
cp "$here/Primo avvio.txt" "$work/dmg/"
mkdir -p "$out"
hdiutil create -volname "HostCon $version" -srcfolder "$work/dmg" -fs HFS+ -format UDZO -ov \
    "$out/HostCon-$version-macOS.dmg"
