#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
PKG_DIR="$ROOT_DIR/packaging/macos"
DIST_DIR="$ROOT_DIR/dist"

TARGET=""
ARCH_LABEL=""
SKIP_BUILD=0
VERSION=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --target)
      TARGET="$2"
      shift 2
      ;;
    --arch-label)
      ARCH_LABEL="$2"
      shift 2
      ;;
    --version)
      VERSION="$2"
      shift 2
      ;;
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

if [[ -z "$VERSION" ]]; then
  VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT_DIR/Cargo.toml" | head -n 1)"
fi

if [[ -z "$ARCH_LABEL" ]]; then
  if [[ "$TARGET" == "aarch64-apple-darwin" ]]; then
    ARCH_LABEL="arm64"
  elif [[ "$TARGET" == "x86_64-apple-darwin" ]]; then
    ARCH_LABEL="x64"
  else
    HOST_ARCH="$(uname -m)"
    if [[ "$HOST_ARCH" == "arm64" ]]; then
      ARCH_LABEL="arm64"
    else
      ARCH_LABEL="x64"
    fi
  fi
fi

# 1. Build release binary unless --skip-build was supplied
# Remap $HOME so local username paths are never embedded in release binaries.
if [[ "$SKIP_BUILD" -eq 0 ]]; then
  export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=~"
  if [[ -n "$TARGET" ]]; then
    cargo build --locked --release --manifest-path "$ROOT_DIR/Cargo.toml" --target "$TARGET"
  else
    cargo build --locked --release --manifest-path "$ROOT_DIR/Cargo.toml"
  fi
fi

if [[ -n "$TARGET" ]]; then
  BIN_PATH="$ROOT_DIR/target/$TARGET/release/vellir"
else
  BIN_PATH="$ROOT_DIR/target/release/vellir"
fi

if [[ ! -f "$BIN_PATH" ]]; then
  echo "Release binary not found at: $BIN_PATH" >&2
  exit 1
fi

# 2. Verify static macOS .icns bundle icon and license/notice files
ICON_ICNS="$PKG_DIR/Vellir.icns"
if [[ ! -f "$ICON_ICNS" ]]; then
  echo "Bundle icon not found at: $ICON_ICNS" >&2
  exit 1
fi

LICENSE_FILE="$ROOT_DIR/LICENSE"
NOTICES_FILE="$ROOT_DIR/THIRD-PARTY-NOTICES.txt"
for required_file in "$LICENSE_FILE" "$NOTICES_FILE"; do
  if [[ ! -s "$required_file" ]]; then
    echo "Required license/notice file missing or empty: $required_file" >&2
    exit 1
  fi
done

# 3. Assemble Vellir.app bundle
mkdir -p "$DIST_DIR"
APP_DIR="$DIST_DIR/Vellir.app"
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BIN_PATH" "$APP_DIR/Contents/MacOS/vellir"
chmod +x "$APP_DIR/Contents/MacOS/vellir"
cp "$ICON_ICNS" "$APP_DIR/Contents/Resources/Vellir.icns"
cp "$LICENSE_FILE" "$APP_DIR/Contents/Resources/LICENSE"
cp "$NOTICES_FILE" "$APP_DIR/Contents/Resources/THIRD-PARTY-NOTICES.txt"
sed "s/__VERSION__/$VERSION/g" "$PKG_DIR/Info.plist" > "$APP_DIR/Contents/Info.plist"

# Ad-hoc sign so Apple Silicon macOS launches cleanly without signature errors
codesign --force --deep --sign - "$APP_DIR"

# 更新包只含已签名的应用，避免额外的 AppleDouble 文件或“应用程序”链接。
if [[ -n "${VELLIR_UPDATE_PUBLIC_KEY:-}" ]]; then
  COPYFILE_DISABLE=1 /usr/bin/tar --no-mac-metadata -czf "$DIST_DIR/Vellir-v${VERSION}-macos-${ARCH_LABEL}.tar.gz" -C "$DIST_DIR" Vellir.app
fi

# 4. Build compressed drag-to-Applications .dmg installer
STAGE_DIR="$(mktemp -d)"
cp -R "$APP_DIR" "$STAGE_DIR/Vellir.app"
ln -s /Applications "$STAGE_DIR/Applications"

DMG_NAME="Vellir-v${VERSION}-macos-${ARCH_LABEL}.dmg"
DMG_PATH="$DIST_DIR/$DMG_NAME"
rm -f "$DMG_PATH"

hdiutil create \
  -volname "Vellir $VERSION" \
  -srcfolder "$STAGE_DIR" \
  -ov \
  -format UDZO \
  -imagekey zlib-level=9 \
  "$DMG_PATH" >/dev/null

rm -rf "$STAGE_DIR"

echo "Built app: $APP_DIR"
echo "Built dmg: $DMG_PATH"
ls -lh "$DMG_PATH"
shasum -a 256 "$DMG_PATH"
