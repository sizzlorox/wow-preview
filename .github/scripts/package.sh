#!/usr/bin/env bash
# Builds release packages for the current OS into dist/.
# Usage: VERSION=1.2.3 .github/scripts/package.sh
set -euo pipefail

: "${VERSION:?VERSION is required}"
name=wow-preview
rm -rf dist stage
mkdir -p dist stage

case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN* | Windows_NT)
    cargo build --locked --release
    cp "target/release/$name.exe" "dist/$name-$VERSION-windows-x64.exe"
    mkdir -p "stage/$name-$VERSION-windows-x64"
    cp "target/release/$name.exe" README.md "stage/$name-$VERSION-windows-x64/"
    (cd stage && 7z a -tzip -bso0 "../dist/$name-$VERSION-windows-x64.zip" "$name-$VERSION-windows-x64")
    ;;

  Darwin)
    for target in aarch64-apple-darwin x86_64-apple-darwin; do
      cargo build --locked --release --target "$target"
    done
    app="stage/WoW Preview.app"
    mkdir -p "$app/Contents/MacOS"
    lipo -create -output "$app/Contents/MacOS/$name" \
      "target/aarch64-apple-darwin/release/$name" "target/x86_64-apple-darwin/release/$name"
    cat >"$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleDisplayName</key><string>WoW Preview</string>
  <key>CFBundleExecutable</key><string>$name</string>
  <key>CFBundleIdentifier</key><string>io.github.sizzlorox.wow-preview</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>WoW Preview</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF
    # Ad-hoc signature only: the app is not notarized.
    codesign --force --deep --sign - "$app"
    ditto -c -k --keepParent "$app" "dist/$name-$VERSION-macos-universal.zip"
    ln -s /Applications stage/Applications
    hdiutil create -quiet -volname "WoW Preview" -srcfolder stage -ov -format UDZO \
      "dist/$name-$VERSION-macos-universal.dmg"
    ;;

  Linux)
    cargo build --locked --release
    desktop="[Desktop Entry]
Type=Application
Name=WoW Preview & Switcher
Comment=Live thumbnails and switching for windowed World of Warcraft clients
Exec=$name
Icon=preferences-desktop-display
Terminal=false
Categories=Utility;Game;
"
    dir="stage/$name-$VERSION-linux-x64"
    mkdir -p "$dir"
    cp "target/release/$name" README.md "$dir/"
    printf '%s' "$desktop" >"$dir/$name.desktop"
    tar -C stage -czf "dist/$name-$VERSION-linux-x64.tar.gz" "$name-$VERSION-linux-x64"

    root=stage/deb
    install -Dm755 "target/release/$name" "$root/usr/bin/$name"
    install -Dm644 README.md "$root/usr/share/doc/$name/README.md"
    mkdir -p "$root/usr/share/applications" "$root/DEBIAN"
    printf '%s' "$desktop" >"$root/usr/share/applications/$name.desktop"
    # '~' makes dpkg sort pre-releases (1.0.0~rc1) before the final version.
    deb_version=${VERSION//-/\~}
    owner=${GITHUB_REPOSITORY_OWNER:-sizzlorox}
    cat >"$root/DEBIAN/control" <<EOF
Package: $name
Version: $deb_version
Architecture: amd64
Maintainer: $owner <$owner@users.noreply.github.com>
Depends: libc6 (>= 2.39), libxkbcommon-x11-0, libegl1, libgl1
Recommends: libgl1-mesa-dri
Section: utils
Priority: optional
Homepage: https://github.com/${GITHUB_REPOSITORY:-sizzlorox/wow-preview}
Description: Live thumbnails and switching for windowed World of Warcraft clients
 Floating, always-on-top live thumbnails of each client window with
 click-to-focus and global hotkeys. Requires an X11 session.
EOF
    dpkg-deb --root-owner-group -Zxz --build "$root" "dist/${name}_${deb_version}_amd64.deb" >/dev/null
    ;;

  *)
    echo "Unsupported OS: $(uname -s)" >&2
    exit 1
    ;;
esac

rm -rf stage
ls -l dist
