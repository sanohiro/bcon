#!/bin/sh
# bcon package repository installer
# Usage: curl -fsSL https://sanohiro.github.io/bcon/install.sh | sudo sh

set -e

. /etc/os-release
case "$ID" in
    fedora|opensuse-leap|opensuse-tumbleweed)
        arch=$(uname -m)
        case "$arch" in
            x86_64|aarch64) ;;
            *) echo "Unsupported RPM architecture: $arch" >&2; exit 1 ;;
        esac
        base=https://sanohiro.github.io/bcon/rpm
        if [ "$ID" = fedora ]; then
            dir=/etc/yum.repos.d
            manager=dnf
        else
            dir=/etc/zypp/repos.d
            manager=zypper
        fi
        # Check availability before changing the machine.
        curl -fsSL "$base/$arch/repodata/repomd.xml.asc" -o /dev/null
        {
            echo '[bcon]'
            echo 'name=bcon'
            echo "baseurl=$base/$arch/"
            echo 'enabled=1'
            echo 'gpgcheck=1'
            echo 'repo_gpgcheck=1'
            echo "gpgkey=$base/bcon.asc"
            if [ "$manager" = zypper ]; then
                echo 'autorefresh=1'
                echo 'pkg_gpgcheck=1'
            fi
        } > "$dir/bcon.repo"
        echo "Repository added. Run '$manager install bcon' to install."
        exit 0 ;;
esac

# Pick the suite that matches this system's glibc.
#
#   stable - built on Ubuntu 24.04, needs glibc 2.39+
#            (Ubuntu 24.04+, Debian 13 trixie+)
#   legacy - built on Ubuntu 22.04, needs glibc 2.34+
#            (Ubuntu 22.04, Debian 12 bookworm, Raspberry Pi OS bookworm)
# Default to legacy: it runs on every supported system, so a glibc version we
# cannot parse degrades to a working install rather than an uninstallable one.
SUITE=legacy
GLIBC=$(ldd --version 2>/dev/null | head -1 | grep -oE '[0-9]+\.[0-9]+$' || true)
if [ -n "${GLIBC}" ] && [ "$(printf '2.39\n%s\n' "${GLIBC}" | sort -V | head -1)" = "2.39" ]; then
    SUITE=stable
fi
echo "Detected glibc ${GLIBC:-unknown}, using '${SUITE}' suite."

# Add GPG key (--yes so re-running this script does not prompt)
curl -fsSL https://sanohiro.github.io/bcon/bcon.gpg | gpg --dearmor --yes -o /usr/share/keyrings/bcon.gpg

# Add repository
echo "deb [signed-by=/usr/share/keyrings/bcon.gpg] https://sanohiro.github.io/bcon ${SUITE} main" > /etc/apt/sources.list.d/bcon.list

# Update package list
apt update

echo "Done! Run 'apt install bcon' to install."
