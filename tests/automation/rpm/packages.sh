#!/usr/bin/env bash
# Only run as root in a disposable guest, with packages.tar.gz on stdin.
set -euo pipefail
dnf_args=()
if [[ ${1:-} != prepare ]]; then dnf_args+=(--repo=bcon); fi
mkdir /var/tmp/bcon-test
cd /var/tmp/bcon-test
tar xzf -
. /etc/os-release
for version in 0.0.1 0.0.2; do
    ln -sfn "$version" rpm
    sh install.sh
    if [[ $ID == fedora ]]; then
        action=install
        if rpm -q bcon; then action=upgrade; fi
        dnf -y "${dnf_args[@]}" --refresh --setopt=install_weak_deps=False "$action" bcon
    else
        zypper -n --gpg-auto-import-keys refresh -f bcon
        zypper -n --no-refresh install --no-recommends bcon
    fi
    test "$(rpm -q --qf '%{VERSION}' bcon)" = "$version"
    rpm -V bcon
    ls -Z /usr/bin/bcon | grep -F :bcon_exec_t:
    ls -Z /usr/libexec/bcon-login | grep -F :bcon_login_exec_t:
    test "$(stat -c %u:%a /usr/libexec/bcon-login)" = 0:700
    test -x /bin/login
    /usr/bin/bcon --version
    if [[ ${1:-} == prepare ]]; then
        exit 0
    fi
done
# A cache left by a previous service run must survive reinstall with the right label.
install -d -m700 /var/cache/bcon
/usr/sbin/restorecon /var/cache/bcon
if [[ $ID == fedora ]]; then
    dnf -y "${dnf_args[@]}" remove --no-autoremove bcon
else
    zypper -n --no-refresh remove bcon
fi
modules=$(/usr/sbin/semodule -l)
if grep -q '^bcon$' <<<"$modules"; then
    echo 'bcon policy remains after package removal' >&2
    exit 1
fi
if [[ $ID == fedora ]]; then
    dnf -y "${dnf_args[@]}" --setopt=install_weak_deps=False install bcon
else
    zypper -n --no-refresh install --no-recommends bcon
fi
ls -Zd /var/cache/bcon | grep -F :bcon_cache_t:
test -x /usr/bin/bcon-session
grep -qx 'ExecStart=/usr/bin/bcon' /usr/lib/systemd/system/bcon@.service
grep -qx 'Exec=/usr/bin/bcon-session' /usr/share/xsessions/bcon.desktop
rpm -V bcon
