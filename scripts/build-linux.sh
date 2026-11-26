#!/bin/bash
#
# Builds a shareable Linux release of DB Refresh: a .tar.gz with the app, a desktop
# entry, the icon and an install script, plus a SHA-256 checksum, written to dist/.
#
# Usage:
#   scripts/build-linux.sh
#
# Needs the Dioxus CLI: cargo install dioxus-cli --version 0.7.10 --locked
# A plain `cargo build --release` is not enough: only `dx` bundles the stylesheet, so
# a cargo-built binary opens unstyled once it leaves this folder.
#
# Install on the target machine (no root needed):
#   tar xzf db-refresh-<version>-linux-<arch>.tar.gz
#   cd db-refresh-<version>-linux-<arch> && ./install.sh     # into ~/.local
#   sudo PREFIX=/usr/local ./install.sh                      # system-wide

set -Eeuo pipefail

cd "$(dirname "$0")/.."

CRATE_NAME="db-refresh"
APP_DIR="target/dx/${CRATE_NAME}/release/linux/app"
OUT_DIR="dist"

VERSION="$(grep -m1 '^version' Cargo.toml | cut -d '"' -f2)"
ARCH="$(uname -m)"
PACKAGE_NAME="${CRATE_NAME}-${VERSION}-linux-${ARCH}"
STAGE_DIR="${OUT_DIR}/${PACKAGE_NAME}"
ARCHIVE_PATH="${OUT_DIR}/${PACKAGE_NAME}.tar.gz"

# dx is installed by `cargo install dioxus-cli`; ~/.cargo/bin may not be on PATH.
DX="$(command -v dx || echo "$HOME/.cargo/bin/dx")"

step() {
    echo
    echo "==> $1"
}

fail() {
    echo "ERROR: $1" >&2
    exit 1
}

[[ -x "$DX" ]] || fail "Dioxus CLI not found. Install it with: cargo install dioxus-cli"

step "Building ${CRATE_NAME} ${VERSION} (${ARCH}) in release mode"
# Old hashed assets would otherwise pile up next to the new ones.
rm -rf "$APP_DIR"
"$DX" build --release --platform desktop
[[ -x "${APP_DIR}/${CRATE_NAME}" ]] || fail "Build output not found in ${APP_DIR}"

step "Assembling ${PACKAGE_NAME}"
rm -rf "$STAGE_DIR" "$ARCHIVE_PATH"
mkdir -p "$STAGE_DIR"
# The binary looks for assets/ beside itself, so the two are kept together.
cp -r "$APP_DIR" "$STAGE_DIR/app"
install -m 644 icons/icon.svg "$STAGE_DIR/${CRATE_NAME}.svg"

cat > "$STAGE_DIR/install.sh" <<'INSTALL'
#!/bin/bash
# Installs DB Refresh into PREFIX (default ~/.local). Remove it with: ./install.sh --uninstall
set -Eeuo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
NAME="db-refresh"

APP="$PREFIX/lib/$NAME"
LINK="$PREFIX/bin/$NAME"
DESKTOP="$PREFIX/share/applications/$NAME.desktop"
ICON="$PREFIX/share/icons/hicolor/scalable/apps/$NAME.svg"

refresh_menus() {
    command -v update-desktop-database >/dev/null && update-desktop-database "$PREFIX/share/applications" 2>/dev/null || true
    command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q "$PREFIX/share/icons/hicolor" 2>/dev/null || true
}

if [[ "${1:-}" == "--uninstall" ]]; then
    rm -rf "$APP"
    rm -f "$LINK" "$DESKTOP" "$ICON"
    refresh_menus
    echo "Removed DB Refresh from $PREFIX (settings and saved passwords are kept)."
    exit 0
fi

mkdir -p "$PREFIX/lib" "$PREFIX/bin" "$(dirname "$DESKTOP")" "$(dirname "$ICON")"
rm -rf "$APP"
cp -r "$HERE/app" "$APP"
ln -sfn "$APP/$NAME" "$LINK"
install -m 644 "$HERE/$NAME.svg" "$ICON"
# An absolute Exec works even when the launcher's PATH lacks PREFIX/bin.
cat > "$DESKTOP" <<ENTRY
[Desktop Entry]
Type=Application
Name=DB Refresh
Comment=Download PostgreSQL dumps from S3 and restore them into local databases
Exec="$LINK"
Icon=$NAME
Terminal=false
Categories=Development;Database;
StartupWMClass=$NAME
ENTRY
refresh_menus

echo "Installed DB Refresh into $PREFIX"
case ":$PATH:" in
    *":$PREFIX/bin:"*) ;;
    *) echo "Note: $PREFIX/bin is not on your PATH; start it from the app launcher or with $LINK" ;;
esac

if command -v ldd >/dev/null && ldd "$APP/$NAME" | grep -q "not found"; then
    echo
    echo "WARNING: some libraries are missing:"
    ldd "$APP/$NAME" | grep "not found"
fi

echo
echo "It needs these at run time (Arch: pacman -S webkit2gtk-4.1 gtk3 xdotool libsecret gnome-keyring postgresql-libs):"
echo "  webkit2gtk-4.1, gtk3, xdotool (libxdo), psql and pg_restore (PostgreSQL client tools)"
echo "  libsecret's secret-tool + a keyring (gnome-keyring or KWallet) to save database passwords"
INSTALL
chmod 755 "$STAGE_DIR/install.sh"

step "Packing"
tar -C "$OUT_DIR" -czf "$ARCHIVE_PATH" "$PACKAGE_NAME"
(cd "$OUT_DIR" && sha256sum "${PACKAGE_NAME}.tar.gz" > "${PACKAGE_NAME}.tar.gz.sha256")

echo
echo "Built: $ARCHIVE_PATH"
cat "${ARCHIVE_PATH}.sha256"
