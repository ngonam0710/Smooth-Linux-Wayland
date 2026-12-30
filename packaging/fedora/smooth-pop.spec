Name:           smooth-pop
Version:        0.1.0
Release:        1%{?dist}
Summary:        Floating glass islands and dynamic pill shell for Linux Wayland

License:        GPL-3.0-or-later
URL:            https://github.com/ngonam0710/smooth-pop
Requires:       libxkbcommon

%description
Smooth Pop is a native Rust Wayland layer-shell desktop bar, dynamic pill,
application launcher, clipboard history, quick settings, and AI usage monitor
for COSMIC, Sway, Hyprland, and KDE Plasma Wayland.

%build
cargo build --release --locked
./target/release/smooth --export-icons target/rpm-icons

%install
install -Dm0755 target/release/smooth %{buildroot}%{_bindir}/smooth-pop
ln -sf smooth-pop %{buildroot}%{_bindir}/smooth
mkdir -p %{buildroot}%{_datadir}/icons
cp -r target/rpm-icons/hicolor %{buildroot}%{_datadir}/icons/
mkdir -p %{buildroot}%{_datadir}/applications
cat > %{buildroot}%{_datadir}/applications/smooth-pop.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=Smooth Pop
Comment=Floating glass islands and dynamic pill shell for Linux Wayland
Exec=/usr/bin/smooth-pop
Icon=smooth-pop
Terminal=false
Categories=System;Utility;DesktopSettings;
StartupNotify=false
EOF

%files
%{_bindir}/smooth-pop
%{_bindir}/smooth
%{_datadir}/applications/smooth-pop.desktop
%{_datadir}/icons/hicolor/*/apps/smooth-pop.*
