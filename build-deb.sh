#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
VERSION="0.1.0"
ARCH="amd64"
PKG_NAME="smooth-pop"
BIN_SRC="${SCRIPT_DIR}/target/release/smooth"

if [[ ! -x "${BIN_SRC}" ]]; then
    echo "Building Smooth Pop release binary..."
    (cd "${SCRIPT_DIR}" && cargo build --release)
fi

cp -f "${BIN_SRC}" "${SCRIPT_DIR}/target/release/smooth-pop"
chmod 755 "${SCRIPT_DIR}/target/release/smooth-pop"

# Export PNG + SVG icon suite into assets/icons
mkdir -p "${SCRIPT_DIR}/assets/icons"
"${BIN_SRC}" --export-icons "${SCRIPT_DIR}/assets/icons"
cp -f "${SCRIPT_DIR}/assets/icons/hicolor/512x512/apps/smooth-pop.png" "${SCRIPT_DIR}/assets/smooth-pop-512.png"

STAGE="$(mktemp -d)"
trap 'rm -rf "${STAGE}"' EXIT

mkdir -p "${STAGE}/DEBIAN"
mkdir -p "${STAGE}/usr/bin"
mkdir -p "${STAGE}/usr/share/applications"
mkdir -p "${STAGE}/usr/share/icons"
mkdir -p "${STAGE}/etc/xdg/autostart"

install -m 0755 "${BIN_SRC}" "${STAGE}/usr/bin/smooth-pop"
ln -sf smooth-pop "${STAGE}/usr/bin/smooth"

cp -r "${SCRIPT_DIR}/assets/icons/hicolor" "${STAGE}/usr/share/icons/"

cat > "${STAGE}/usr/share/applications/smooth-pop.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Version=1.0
Name=Smooth Pop
GenericName=Desktop Shell & Dynamic Pill
Comment=Floating glass islands and dynamic pill shell for Pop!_OS & Linux Wayland
Comment[vi]=Thanh đảo kính nổi và nút trung tâm thông minh cho Pop!_OS & Linux Wayland
Exec=/usr/bin/smooth-pop
TryExec=/usr/bin/smooth-pop
Icon=smooth-pop
Terminal=false
Categories=System;Utility;DesktopSettings;
Keywords=smooth;pop;cosmic;taskbar;dock;panel;pill;launcher;wayland;
StartupNotify=false
StartupWMClass=smooth-pop
Actions=TryMode;Settings;Quit;

[Desktop Action TryMode]
Name=Run Alongside COSMIC Panel (--try)
Name[vi]=Chạy song song với COSMIC Panel (--try)
Exec=/usr/bin/smooth-pop --try

[Desktop Action Settings]
Name=Smooth Pop Settings
Name[vi]=Cài đặt Smooth Pop
Exec=/usr/bin/smooth-pop --toggle settings

[Desktop Action Quit]
Name=Quit Smooth Pop
Name[vi]=Thoát Smooth Pop
Exec=/usr/bin/smooth-pop --quit
EOF

cat > "${STAGE}/etc/xdg/autostart/smooth-pop.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Version=1.0
Name=Smooth Pop
Comment=Start Smooth Pop desktop shell on login and hide legacy panels
Comment[vi]=Tự khởi động Smooth Pop khi mở máy và ẩn hai thanh dock cũ
Exec=/usr/bin/smooth-pop
Icon=smooth-pop
Terminal=false
Categories=System;Utility;DesktopSettings;
StartupNotify=false
X-GNOME-Autostart-enabled=true
X-COSMIC-Autostart-enabled=true
Hidden=false
EOF

INSTALLED_KB="$(du -sk "${STAGE}/usr" | awk '{print $1}')"

cat > "${STAGE}/DEBIAN/control" <<EOF
Package: ${PKG_NAME}
Version: ${VERSION}
Section: x11
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_KB}
Depends: libc6, libxkbcommon0
Maintainer: Smooth Pop Linux Port <local@pop-os.local>
Description: Smooth Pop — Floating glass islands & dynamic pill shell for Pop!_OS Wayland
 Native Rust Wayland layer-shell desktop bar, dynamic pill, launcher, clipboard
 history, quick settings, and AI plan monitor built for Pop!_OS COSMIC.
EOF

cat > "${STAGE}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
exit 0
EOF
chmod 0755 "${STAGE}/DEBIAN/postinst"

cat > "${STAGE}/DEBIAN/prerm" <<'EOF'
#!/bin/sh
set -e
if command -v smooth-pop >/dev/null 2>&1; then
    smooth-pop --quit >/dev/null 2>&1 || true
    smooth-pop --restore >/dev/null 2>&1 || true
fi
exit 0
EOF
chmod 0755 "${STAGE}/DEBIAN/prerm"
find "${STAGE}" -type d -exec chmod 0755 {} +
chmod 0644 "${STAGE}/DEBIAN/control" "${STAGE}/usr/share/applications/smooth-pop.desktop" "${STAGE}/etc/xdg/autostart/smooth-pop.desktop"

OUT_DEB="${SCRIPT_DIR}/${PKG_NAME}_${VERSION}_${ARCH}.deb"
dpkg-deb --root-owner-group --build "${STAGE}" "${OUT_DEB}"
echo "Built package: ${OUT_DEB}"
