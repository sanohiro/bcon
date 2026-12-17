#!/usr/bin/env bash
# Build two versions of the working binary to exercise real package upgrades.
set -euo pipefail
cd "$(dirname "$0")/../../.."
root=$PWD
mkdir -p work/rpm
if ! command -v rpmbuild >/dev/null || ! command -v createrepo_c >/dev/null; then
    tar cf - packaging tests/automation/rpm .github/install.sh target/release/bcon \
        bcon-session bcon@.service bcon-recovery@.service bcon.desktop README.md LICENSE |
        docker build -f tests/automation/rpm/Dockerfile --output type=local,dest=work/rpm -
    exit
fi
tmp=$(mktemp -d "$root/work/rpm/build-XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
gcc -Wall -Wextra -Werror -Dmain=login_entry -c packaging/bcon-login.c -o "$tmp/entry.o"
gcc -Wall -Wextra -Werror tests/automation/rpm/login.c "$tmp/entry.o" \
    -Wl,--wrap=getuid,--wrap=geteuid,--wrap=isatty,--wrap=execve -o "$tmp/check-login"
"$tmp/check-login"
mkdir -m700 "$tmp/keys"
export GNUPGHOME="$tmp/keys"
gpg --batch --passphrase '' --quick-gen-key 'bcon packaging test' rsa2048 sign 0
cd "$tmp"
mkdir release
tar czf release/bcon-linux-x86_64.tar.gz -C "$root/target/release" bcon \
    -C "$root" bcon-session bcon@.service bcon-recovery@.service bcon.desktop README.md LICENSE
for version in v0.0.1-rc.1 0.0.1 0.0.2; do
    "$root/packaging/rpm.sh" "$version" x86_64
    gpg --verify apt-repo/rpm/x86_64/repodata/repomd.xml.asc
    mv apt-repo/rpm "$version"
done
test -f release/bcon-0.0.1~rc.1-1.x86_64.rpm
rpm --nosignature -qpR release/bcon-0.0.2-1.x86_64.rpm | grep -Fx polkit
sed 's|https://sanohiro.github.io/bcon/rpm|file:///var/tmp/bcon-test/rpm|' \
    "$root/.github/install.sh" > install.sh
tar czf "$root/work/rpm/packages.tar.gz" install.sh 0.0.1 0.0.2
