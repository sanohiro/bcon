# Package the same binaries as the release archives. Keep automatic ELF
# dependencies, including the minimum glibc symbol versions, on both arches.
%global debug_package %{nil}
%global __os_install_post %{nil}
Name: bcon
Version: %{bcon_version}
Release: 1
Summary: GPU-accelerated terminal for the Linux console
License: MIT
URL: https://github.com/sanohiro/bcon
Source0: bcon-linux-%{_target_cpu}.tar.gz
Requires: systemd, polkit, fontconfig, xkeyboard-config
Requires: libEGL.so.1()(64bit), libGLESv2.so.2()(64bit), libdrm.so.2()(64bit)
Requires: libdbus-1.so.3()(64bit)
Requires: (dejavu-sans-mono-fonts or dejavu-fonts)
Requires: (mesa-dri-drivers or Mesa-dri)
Requires: (mesa-libEGL or Mesa-libEGL1)
Requires: util-linux

%description
bcon runs on a Linux virtual terminal using DRM/KMS and OpenGL ES.
It supports Kitty graphics, Sixel, panes and Japanese input.

%prep
%setup -q -c
sed -i 's|/usr/local/bin/|/usr/bin/|g' bcon-session bcon@.service bcon.desktop

%install
install -Dm755 bcon %{buildroot}/usr/bin/bcon
install -Dm755 bcon-session %{buildroot}/usr/bin/bcon-session
install -Dm644 bcon@.service %{buildroot}/usr/lib/systemd/system/bcon@.service
install -Dm644 bcon.desktop %{buildroot}/usr/share/xsessions/bcon.desktop

%post
systemctl daemon-reload >/dev/null 2>&1 || :

%postun
systemctl daemon-reload >/dev/null 2>&1 || :

%files
%license LICENSE
%doc README.md
/usr/bin/bcon
/usr/bin/bcon-session
/usr/lib/systemd/system/bcon@.service
/usr/share/xsessions/bcon.desktop
