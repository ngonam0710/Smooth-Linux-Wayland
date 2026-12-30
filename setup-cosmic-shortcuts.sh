#!/usr/bin/env bash
set -euo pipefail

BIN="${HOME}/.local/bin/smooth-pop"
if [[ -x "/usr/bin/smooth-pop" && ! -x "${BIN}" ]]; then
    BIN="/usr/bin/smooth-pop"
fi

if [[ ! -x "${BIN}" ]]; then
    SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
    if [[ -x "${SCRIPT_DIR}/target/release/smooth-pop" ]]; then
        "${SCRIPT_DIR}/target/release/smooth-pop" --install
    elif [[ -x "${SCRIPT_DIR}/target/release/smooth" ]]; then
        "${SCRIPT_DIR}/target/release/smooth" --install
    else
        echo "Hãy build trước bằng: cargo build --release"
        exit 1
    fi
fi

cat <<EOF
Smooth Pop đã được cài tại: ${BIN}

Để gắn phím tắt toàn cục trong Pop!_OS COSMIC (Settings -> Input Devices -> Keyboard -> Custom Shortcuts):
  • Start & Tìm kiếm : ${BIN} --toggle start      (Gợi ý: Super+Space hoặc Ctrl+Escape)
  • Bảng chính (Pill): ${BIN} --toggle home       (Gợi ý: Super+N)
  • Cài đặt nhanh    : ${BIN} --toggle quick      (Gợi ý: Super+A)
  • Lịch sử Clipboard: ${BIN} --toggle clips      (Gợi ý: Super+V)
  • Chuyển cửa sổ    : ${BIN} --toggle switcher   (Gợi ý: Alt+Tab hoặc Super+Tab)
  • Cài đặt Smooth   : ${BIN} --toggle settings   (Gợi ý: Super+Comma)
EOF
