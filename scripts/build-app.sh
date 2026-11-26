#!/bin/sh
set -eu

project=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
configuration=${1:-release}
case "$configuration" in
    debug|release) ;;
    *) echo "Use debug or release." >&2; exit 1 ;;
esac
swift build --package-path "$project/apps/macos" -c "$configuration" --jobs 2
output=$(swift build --package-path "$project/apps/macos" -c "$configuration" --show-bin-path)
app="$project/target/$configuration/Noctum.app"
mkdir -p "$app/Contents/MacOS"
temporary="$app/Contents/MacOS/.NoctumApp-$$"
trap 'if [ -f "$temporary" ]; then rm "$temporary"; fi' EXIT
cp "$output/NoctumApp" "$temporary"
mv "$temporary" "$app/Contents/MacOS/NoctumApp"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
    <key>CFBundleExecutable</key><string>NoctumApp</string>
    <key>CFBundleIdentifier</key><string>com.noctum.app</string>
    <key>CFBundleName</key><string>Noctum</string>
    <key>CFBundleDisplayName</key><string>Noctum</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>0.2.0</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>LSMinimumSystemVersion</key><string>26.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSAppTransportSecurity</key><dict><key>NSAllowsLocalNetworking</key><true/></dict>
</dict></plist>
PLIST
codesign --force --sign - "$app"
echo "$app"
