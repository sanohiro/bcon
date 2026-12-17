#!/usr/bin/env bash
# Run on Ubuntu with rpm and createrepo-c. Use an isolated signing keyring.
set -euo pipefail
spec=$(realpath "$(dirname "$0")/bcon.spec")
version=${1#v}
shift
[[ $version =~ ^[0-9]+(\.[0-9]+)+(-[A-Za-z0-9.-]+)?$ && $# -gt 0 ]]
# Sort prereleases below the corresponding final RPM.
version=${version/-/\~}
version=${version//-/.}
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
key=$(gpg --batch --with-colons --list-secret-keys | awk -F: '$1=="fpr" && !seen++ {print $10}')
test -n "$key"
mkdir -p apt-repo/rpm
gpg --armor --export "$key" > apt-repo/rpm/bcon.asc
mkdir "$root/sources"
cp "$(dirname "$spec")/bcon.cil" "$root/sources/"
rpm --dbpath "$root/keys" --import "$PWD/apt-repo/rpm/bcon.asc"
for arch in "$@"; do
    case $arch in x86_64|aarch64) ;; *) exit 1 ;; esac
    cc=gcc
    if [[ $arch != "$(uname -m)" ]]; then cc="$arch-linux-gnu-gcc"; fi
    "$cc" -std=c11 -Wall -Wextra -O2 -D_FORTIFY_SOURCE=2 -fstack-protector-strong \
        -fPIE -pie -Wl,-z,relro,-z,now -o "$root/sources/bcon-login-$arch" \
        "$(dirname "$spec")/bcon-login.c"
    ln -s "$PWD/release/bcon-linux-$arch.tar.gz" "$root/sources/"
    rpmbuild -bb --target "$arch" --define "_topdir $root" \
        --define "_sourcedir $root/sources" --define "bcon_version $version" "$spec"
    rpm="$root/RPMS/$arch/bcon-$version-1.$arch.rpm"
    rpm -qpR "$rpm" | grep 'libseat.so.1()(64bit)'
    rpmsign --define "_gpg_name $key" --define "__gpg /usr/bin/gpg" \
        --define "_gpg_digest_algo sha256" --addsign "$rpm"
    LC_ALL=C rpmkeys --dbpath "$root/keys" --checksig --verbose "$rpm" | grep -E 'Signature.*: OK$'
    cp "$rpm" release/
    repo=apt-repo/rpm/$arch
    mkdir -p "$repo"
    cp "$rpm" "$repo/"
    createrepo_c --checksum sha256 "$repo"
    meta=$repo/repodata/repomd.xml
    gpg --batch --yes --local-user "$key" --armor --detach-sign "$meta"
    cp apt-repo/rpm/bcon.asc "$meta.key"
done
