#!/bin/sh
# Build Nimt.app from the release editor binary and install it to ~/Applications.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
cd "$repo"
cargo build --release -p nimt-editor

target=${CARGO_TARGET_DIR:-$repo/target}
out="$target/bundle/Nimt.app"
rm -rf "$out"
mkdir -p "$out/Contents/MacOS"
cp "$target/release/nimt-editor" "$out/Contents/MacOS/nimt-editor"
version=$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)
version=${version:-0.1.0}

cat > "$out/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>nimt-editor</string>
  <key>CFBundleIdentifier</key><string>dev.nimt.editor</string>
  <key>CFBundleName</key><string>Nimt</string>
  <key>CFBundleDisplayName</key><string>Nimt</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>Source code</string>
      <key>CFBundleTypeRole</key><string>Editor</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key>
      <array><string>public.source-code</string></array>
      <key>CFBundleTypeExtensions</key>
      <array><string>ts</string><string>tsx</string><string>rs</string></array>
    </dict>
  </array>
</dict>
</plist>
PLIST

mkdir -p "$HOME/Applications"
rm -rf "$HOME/Applications/Nimt.app"
cp -R "$out" "$HOME/Applications/Nimt.app"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$HOME/Applications/Nimt.app" >/dev/null 2>&1 || true
echo "Installed $HOME/Applications/Nimt.app"
