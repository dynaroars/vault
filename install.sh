#!/bin/sh
set -eu

INSTALL_DIR="${VAULT_INSTALL_DIR:-$HOME/.local/bin}"

SCRIPT_DIR=""
if [ -f "$0" ]; then
    SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
fi

if [ -z "$SCRIPT_DIR" ] || [ ! -f "$SCRIPT_DIR/Cargo.toml" ]; then
    echo "vault: run install.sh from the vault repository" >&2
    exit 1
fi

mkdir -p "$INSTALL_DIR"
TMP="${INSTALL_DIR}/.vault.install.$$"
trap 'rm -f "$TMP"' EXIT

echo "Building vault locally from ${SCRIPT_DIR}..."
(cd "$SCRIPT_DIR" && cargo build --release)
cp "${SCRIPT_DIR}/target/release/vault" "$TMP"
chmod +x "$TMP"
mv "$TMP" "${INSTALL_DIR}/vault"

echo "Installed vault to ${INSTALL_DIR}/vault"
"${INSTALL_DIR}/vault" --version

if [ "$(uname -s)" = "Linux" ]; then
    DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
    APP_DIR="${DATA_DIR}/applications"
    ICON_DIR="${DATA_DIR}/icons/hicolor/256x256/apps"
    if [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}${XDG_CURRENT_DESKTOP:-}" ] || [ -d "$APP_DIR" ]; then
        mkdir -p "$APP_DIR" "$ICON_DIR"
        if [ -n "$SCRIPT_DIR" ] && [ -f "${SCRIPT_DIR}/vault.png" ]; then
            cp "${SCRIPT_DIR}/vault.png" "${ICON_DIR}/vault.png"
            rm -f "${DATA_DIR}/icons/hicolor/scalable/apps/vault.svg"
            ICON_NAME="vault"
        else
            ICON_NAME="system-file-manager"
        fi
        VEX_BIN=""
        if [ -x "${INSTALL_DIR}/vex" ]; then
            VEX_BIN="${INSTALL_DIR}/vex"
        elif command -v vex >/dev/null 2>&1; then
            VEX_BIN="$(command -v vex)"
        fi
        if [ -n "$VEX_BIN" ]; then
            EXEC_LINE="\"${VEX_BIN}\" -i vault -- \"${INSTALL_DIR}/vault\" %F"
            TERM_LINE="false"
            WM_CLASS_LINE="StartupWMClass=vault"
        else
            EXEC_LINE="\"${INSTALL_DIR}/vault\" %F"
            TERM_LINE="true"
            WM_CLASS_LINE=""
        fi
        cat > "${APP_DIR}/vault.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=vault
GenericName=File Manager
Comment=Minimalist two-pane TUI file manager with deep-mtime sorting
Exec=${EXEC_LINE}
Icon=${ICON_NAME}
Terminal=${TERM_LINE}
${WM_CLASS_LINE:+${WM_CLASS_LINE}
}Categories=System;FileTools;FileManager;ConsoleOnly;
Keywords=files;folders;explorer;manager;terminal;
MimeType=inode/directory;
EOF
        if command -v gtk-update-icon-cache >/dev/null 2>&1; then
            gtk-update-icon-cache -f -t "${DATA_DIR}/icons/hicolor" 2>/dev/null || true
        fi
        if command -v update-desktop-database >/dev/null 2>&1; then
            update-desktop-database "$APP_DIR" 2>/dev/null || true
        fi
        if command -v kbuildsycoca6 >/dev/null 2>&1; then
            kbuildsycoca6 2>/dev/null || true
        fi
        echo "Installed desktop launcher to ${APP_DIR}/vault.desktop"
    fi
fi

case ":${PATH}:" in
    *":${INSTALL_DIR}:"*)
        echo "Ready! Run: vault [left_dir] [right_dir]"
        ;;
    *)
        echo ""
        echo "Add ${INSTALL_DIR} to your PATH to run 'vault' directly:"
        echo "  bash/zsh: export PATH=\"\$HOME/.local/bin:\$PATH\""
        echo "  fish:     fish_add_path \$HOME/.local/bin"
        ;;
esac
