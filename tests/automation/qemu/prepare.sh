#!/usr/bin/env bash
# Prepare a reusable Debian guest. Run from the repository root.
set -euo pipefail
umask 077
mkdir -p work/qemu
cd work/qemu
if [[ -e base.qcow2 ]]; then
    echo "Guest already prepared."
    exit 0
fi
tmp=$(mktemp -d "$PWD/prepare-XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
url=https://cloud.debian.org/images/cloud/trixie/latest
image=debian-13-generic-amd64.qcow2
if [[ ! -e debian.qcow2 ]]; then
    curl -fsSL --retry 3 "$url/$image" -o "$tmp/image"
    curl -fsSL --retry 3 "$url/SHA512SUMS" | awk -v name="$image" '$2 == name {print $1, " image"}' |
        (cd "$tmp" && sha512sum -c -)
    mv "$tmp/image" debian.qcow2
fi
if [[ ! -f key ]]; then
    ssh-keygen -q -t ed25519 -N '' -f key
fi
echo 'instance-id: bcon-test' > "$tmp/meta-data"
cat > "$tmp/user-data" <<CLOUD
#cloud-config
users:
  - name: tester
    shell: /bin/bash
    sudo: ALL=(ALL) NOPASSWD:ALL
    ssh_authorized_keys:
      - $(cat key.pub)
runcmd:
  - |
    set -e
    export DEBIAN_FRONTEND=noninteractive
    apt-get -o Acquire::Retries=3 update
    apt-get install -y --no-install-recommends kbd libseat1 libinput10 libgbm1 libegl1 libegl-mesa0 libgles2 libgl1-mesa-dri libxkbcommon0 xkb-data fontconfig fonts-dejavu-core libsixel-bin neovim
    touch /etc/cloud/cloud-init.disabled
    echo BCON_GUEST_READY >/dev/ttyS0
power_state:
  mode: poweroff
  delay: now
CLOUD
genisoimage -quiet -output "$tmp/seed.iso" -volid cidata -joliet -rock "$tmp/user-data" "$tmp/meta-data"
qemu-img create -q -f qcow2 -F qcow2 -b "$PWD/debian.qcow2" "$tmp/base" 12G
echo "Provisioning guest. See work/qemu/prepare.log"
timeout 30m qemu-system-x86_64 -machine q35,accel=kvm:tcg -smp 2 -m 3072 \
    -display none -vga none -device virtio-vga -nic user,model=virtio-net-pci \
    -drive "file=$tmp/base,format=qcow2,if=virtio" -cdrom "$tmp/seed.iso" \
    -no-reboot -serial file:prepare.log
grep -q '^BCON_GUEST_READY' prepare.log
mv "$tmp/base" base.qcow2
