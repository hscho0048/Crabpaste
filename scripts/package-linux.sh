#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 2 || $# -gt 3 ]]; then
  echo "usage: $0 <target-triple> <version> [out-dir]" >&2
  exit 1
fi

TARGET="$1"
VERSION="$2"
OUT_DIR="${3:-dist}"

case "$TARGET" in
  x86_64-unknown-linux-gnu)
    ARCHIVE_SUFFIX="linux-x86_64"
    ;;
  aarch64-unknown-linux-gnu)
    ARCHIVE_SUFFIX="linux-aarch64"
    ;;
  *)
    echo "unsupported Linux target: $TARGET" >&2
    exit 1
    ;;
esac

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DOCS_DIR="$ROOT_DIR/docs"
GUI_BIN="$ROOT_DIR/target/$TARGET/release/crabpaste"
CLI_BIN="$ROOT_DIR/target/$TARGET/release/crabpastectl"

if [[ ! -f "$GUI_BIN" || ! -f "$CLI_BIN" ]]; then
  echo "missing binaries under target/$TARGET/release" >&2
  echo "run: cargo build --release -p crabpaste-gui -p crabpaste-cli --target $TARGET" >&2
  exit 1
fi

STAGE_DIR="$ROOT_DIR/$OUT_DIR/stage/crabpaste-$VERSION-$ARCHIVE_SUFFIX"
ARCHIVE_PATH="$ROOT_DIR/$OUT_DIR/crabpaste-$VERSION-$ARCHIVE_SUFFIX.tar.gz"

rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR/bin" "$STAGE_DIR/packaging/systemd" "$ROOT_DIR/$OUT_DIR"

cp "$GUI_BIN" "$STAGE_DIR/bin/crabpaste"
cp "$CLI_BIN" "$STAGE_DIR/bin/crabpastectl"
chmod +x "$STAGE_DIR/bin/crabpaste" "$STAGE_DIR/bin/crabpastectl"

cp "$ROOT_DIR/README.md" "$STAGE_DIR/README.md"
cp "$ROOT_DIR/LICENSE" "$STAGE_DIR/LICENSE"
cp "$DOCS_DIR/LEGAL.md" "$STAGE_DIR/LEGAL.md"
cp "$DOCS_DIR/PRIVACY.md" "$STAGE_DIR/PRIVACY.md"

if [[ -f "$DOCS_DIR/THIRD_PARTY_LICENSES.generated.md" ]]; then
  cp "$DOCS_DIR/THIRD_PARTY_LICENSES.generated.md" "$STAGE_DIR/THIRD_PARTY_LICENSES.md"
else
  cp "$DOCS_DIR/THIRD_PARTY_LICENSES.md" "$STAGE_DIR/THIRD_PARTY_LICENSES.md"
fi

cp "$ROOT_DIR/packaging/systemd/crabpaste.service" "$STAGE_DIR/packaging/systemd/crabpaste.service"

tar -C "$(dirname "$STAGE_DIR")" -czf "$ARCHIVE_PATH" "$(basename "$STAGE_DIR")"

echo "created: $ARCHIVE_PATH"
