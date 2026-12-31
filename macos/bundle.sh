#!/bin/sh
# release ビルドから macOS のアプリのバンドル（target/release/Taso Code.app）を組み立てる。
# アイコンは macos/app-icon.svg から sips・iconutil（macOS 標準）で作る。
#
# TASO_SIGN_IDENTITY に証明書（`security find-identity -v -p codesigning` の出すハッシュか名前）を
# 渡すと、配布と同じ hardened runtime で署名する。なければ ad-hoc で署名する。
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

name="Taso Code"
executable="taso-code"
identifier="app.taso-code"
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)

cargo build --release --locked

app="target/release/$name.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "target/release/$executable" "$app/Contents/MacOS/$executable"
# ターミナルから開くコマンド。アプリの「コマンドラインツールを入れる…」がリンクする。
install -m 755 macos/taso "$app/Contents/Resources/taso"
# 組み込んだオープンソースのライセンス文。メニューから開く（名前は src/open_source_licenses.rs と揃える）。
python3 macos/licenses/collect.py > "$app/Contents/Resources/THIRD_PARTY_LICENSES.txt"

# 権限を求めるダイアログの文（元の英語は、下の Info.plist にも書く）。
cp -R macos/localization/*.lproj "$app/Contents/Resources/"

iconset=$(mktemp -d)/AppIcon.iconset
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
    sips -s format png -z "$size" "$size" macos/app-icon.svg --out "$iconset/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -s format png -z "$double" "$double" macos/app-icon.svg --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"
rm -rf "$(dirname "$iconset")"

# 扱える種類を書かないと、Finder の「このアプリケーションで開く」に出ず、Dock のアイコンにも落とせない。
# 利用者の既定のアプリを奪わないよう、どの種類も Alternate にする。
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>$name</string>
    <key>CFBundleDisplayName</key>
    <string>$name</string>
    <key>CFBundleIdentifier</key>
    <string>$identifier</string>
    <key>CFBundleExecutable</key>
    <string>$executable</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$version</string>
    <key>CFBundleVersion</key>
    <string>$version</string>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleLocalizations</key>
    <array>
        <string>en</string>
        <string>ja</string>
        <string>ko</string>
    </array>
    <key>CFBundleDocumentTypes</key>
    <array>
        <dict>
            <key>CFBundleTypeName</key>
            <string>フォルダ</string>
            <key>CFBundleTypeRole</key>
            <string>Editor</string>
            <key>LSHandlerRank</key>
            <string>Alternate</string>
            <key>LSItemContentTypes</key>
            <array>
                <string>public.folder</string>
            </array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key>
            <string>ファイル</string>
            <key>CFBundleTypeRole</key>
            <string>Editor</string>
            <key>LSHandlerRank</key>
            <string>Alternate</string>
            <key>LSItemContentTypes</key>
            <array>
                <string>public.data</string>
            </array>
        </dict>
    </array>
    <key>LSMinimumSystemVersion</key>
    <string>26.0</string>
    <key>NSAppleEventsUsageDescription</key>
    <string>A program running in Taso Code wants to control other apps.</string>
    <key>NSBluetoothAlwaysUsageDescription</key>
    <string>A program running in Taso Code wants to use Bluetooth.</string>
    <key>NSCameraUsageDescription</key>
    <string>A program running in Taso Code wants to use the camera.</string>
    <key>NSLocalNetworkUsageDescription</key>
    <string>A program running in Taso Code wants to connect to devices on your local network.</string>
    <key>NSMicrophoneUsageDescription</key>
    <string>A program running in Taso Code wants to use the microphone.</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
PLIST

# 中身を差し替えたので、署名し直す（Apple Silicon では署名のないものは動かない）。
if [ -n "${TASO_SIGN_IDENTITY-}" ]; then
    codesign --force --options runtime --timestamp \
        --entitlements macos/entitlements.plist --sign "$TASO_SIGN_IDENTITY" "$app"
else
    codesign --force --sign - "$app"
fi
codesign --verify --strict "$app"

echo "$app"
