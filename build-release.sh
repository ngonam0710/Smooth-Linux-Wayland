#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "${SCRIPT_DIR}"

VERSION="0.1.0"
ARCH_DEB="amd64"
ARCH_TAR="x86_64"
DIST_DIR="${SCRIPT_DIR}/dist"

echo "==> [1/4] Compiling optimized Smooth Pop binary..."
cargo build --release $( [[ "${SMOOTH_OFFLINE:-0}" == "1" ]] && echo "--offline" )
cp -f target/release/smooth target/release/smooth-pop
strip --strip-unneeded target/release/smooth-pop 2>/dev/null || true
cp -f target/release/smooth-pop target/release/smooth

echo "==> [2/4] Building Debian / Pop!_OS / Ubuntu .deb package..."
./build-deb.sh

rm -rf "${DIST_DIR}"
mkdir -p "${DIST_DIR}"
cp -f "${SCRIPT_DIR}/smooth-pop_${VERSION}_${ARCH_DEB}.deb" "${DIST_DIR}/"

echo "==> [3/4] Packaging Universal Linux portable archive (.tar.gz for Fedora, Garuda, Arch, Ubuntu)..."
PORTABLE_NAME="smooth-pop-${VERSION}-linux-${ARCH_TAR}"
STAGE_TAR="$(mktemp -d)"
trap 'rm -rf "${STAGE_TAR}"' EXIT

PKG_ROOT="${STAGE_TAR}/${PORTABLE_NAME}"
mkdir -p "${PKG_ROOT}/icons"
install -m 0755 target/release/smooth-pop "${PKG_ROOT}/smooth-pop"
cp -r assets/icons/hicolor "${PKG_ROOT}/icons/"
cp -f assets/smooth-pop.svg "${PKG_ROOT}/icons/"
[[ -f README.md ]] && cp -f README.md "${PKG_ROOT}/"
[[ -f LICENSE ]] && cp -f LICENSE "${PKG_ROOT}/"

cat > "${PKG_ROOT}/install.sh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
"${DIR}/smooth-pop" --quit 2>/dev/null || true
"${DIR}/smooth-pop" --install
echo "✅ Smooth Pop installed to ~/.local/bin/smooth-pop"
EOF
chmod 0755 "${PKG_ROOT}/install.sh"

cat > "${PKG_ROOT}/uninstall.sh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
if [[ -x "${HOME}/.local/bin/smooth-pop" ]]; then
    "${HOME}/.local/bin/smooth-pop" --uninstall
elif [[ -x "$(dirname "${BASH_SOURCE[0]}")/smooth-pop" ]]; then
    "$(dirname "${BASH_SOURCE[0]}")/smooth-pop" --uninstall
fi
EOF
chmod 0755 "${PKG_ROOT}/uninstall.sh"

tar -C "${STAGE_TAR}" -czf "${DIST_DIR}/${PORTABLE_NAME}.tar.gz" "${PORTABLE_NAME}"

echo "==> [4/4] Packaging clean GitHub source archive & SHA256 checksums..."
SRC_NAME="smooth-pop-${VERSION}-source"
mkdir -p "${STAGE_TAR}/${SRC_NAME}"
tar --exclude='./target' \
    --exclude='./dist' \
    --exclude='./*.deb' \
    --exclude='./*.tar.gz' \
    --exclude='./.git' \
    -cf - . | tar -C "${STAGE_TAR}/${SRC_NAME}" -xf -
tar -C "${STAGE_TAR}" -czf "${DIST_DIR}/${SRC_NAME}.tar.gz" "${SRC_NAME}"

(
    cd "${DIST_DIR}"
    sha256sum *.deb *.tar.gz > SHA256SUMS.txt
)

echo ""
echo "✅ Release artifacts ready in ${DIST_DIR}:"
ls -lh "${DIST_DIR}"
cat "${DIST_DIR}/SHA256SUMS.txt"
