#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN="${SCRIPT_DIR}/target/release/smooth"
if [[ ! -x "${BIN}" ]]; then
    BIN="${SCRIPT_DIR}/target/release/smooth-pop"
fi

if [[ ! -x "${BIN}" ]]; then
    echo "Đang biên dịch Smooth Pop..."
    (cd "${SCRIPT_DIR}" && cargo build --release)
    BIN="${SCRIPT_DIR}/target/release/smooth"
fi

# Dừng tiến trình cũ nếu đang chạy để cập nhật sạch sẽ
"${BIN}" --quit 2>/dev/null || true

# Cài đặt app + bộ icon Smooth Pop + tự khởi động khi mở máy (~/.config/autostart/smooth-pop.desktop)
"${BIN}" --install

echo ""
echo "✅ Đã cài đặt ứng dụng Smooth Pop thành công!"
echo "   • Đã BẬT sẵn tự động khởi động khi mở máy (~/.config/autostart/smooth-pop.desktop)."
echo "   • Khi khởi động, Smooth Pop sẽ tự động ẩn cả 2 thanh cũ của COSMIC (thanh trên Panel & thanh dưới Dock)."
echo "   • Khi thoát Smooth Pop (Quit), cả 2 thanh cũ của COSMIC sẽ tự động hiện lại nguyên trạng."
echo "   • Bạn có thể mở 'Smooth Pop' ngay từ menu Applications hoặc chạy: ~/.local/bin/smooth-pop"
