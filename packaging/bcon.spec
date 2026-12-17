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
Source1: bcon.cil
Source2: bcon-login-%{_target_cpu}
Requires(post): policycoreutils
Requires(postun): policycoreutils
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

# Fedora's PAM password helper needs read/search in the bounding set.
sed -i '/^CapabilityBoundingSet=/s/$/ CAP_DAC_READ_SEARCH/' bcon@.service

# Keep the renderer's cache outside the login user's home.
sed -i '/^Environment=BCON_LOGIN_CONSOLE=1/a CacheDirectory=bcon\nCacheDirectoryMode=0700\nEnvironment=MESA_SHADER_CACHE_DIR=/var/cache/bcon' bcon@.service

%install
install -Dm700 %{SOURCE2} %{buildroot}/usr/libexec/bcon-login
install -Dm644 %{SOURCE1} %{buildroot}/usr/share/selinux/packages/bcon.cil
install -Dm755 bcon %{buildroot}/usr/bin/bcon
install -Dm755 bcon-session %{buildroot}/usr/bin/bcon-session
install -Dm644 bcon-recovery@.service %{buildroot}/usr/lib/systemd/system/bcon-recovery@.service
install -Dm644 bcon@.service %{buildroot}/usr/lib/systemd/system/bcon@.service
install -Dm644 bcon.desktop %{buildroot}/usr/share/xsessions/bcon.desktop

%post
if [ -d /etc/selinux/targeted ]; then
    /usr/sbin/semodule -s targeted -X 200 -i /usr/share/selinux/packages/bcon.cil || exit 1
    /usr/sbin/restorecon /usr/bin/bcon /usr/libexec/bcon-login || exit 1
    if [ -d /var/cache/bcon ]; then /usr/sbin/restorecon -R /var/cache/bcon || exit 1; fi
fi
systemctl daemon-reload >/dev/null 2>&1 || :

%postun
if [ "$1" -eq 0 ] && [ -d /etc/selinux/targeted ]; then
    /usr/sbin/semodule -s targeted -X 200 -r bcon || exit 1
    if [ -d /var/cache/bcon ]; then /usr/sbin/restorecon -R /var/cache/bcon; fi
fi
systemctl daemon-reload >/dev/null 2>&1 || :

%files
/usr/libexec/bcon-login
/usr/share/selinux/packages/bcon.cil
%license LICENSE
%doc README.md
/usr/bin/bcon
/usr/bin/bcon-session
/usr/lib/systemd/system/bcon-recovery@.service
/usr/lib/systemd/system/bcon@.service
/usr/share/xsessions/bcon.desktop
