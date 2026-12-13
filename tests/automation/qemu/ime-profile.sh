cat >.config/fcitx5/profile <<PROFILE
[Groups/0]
Name=Default
Default Layout=us
DefaultIM=${1:-mozc}

[Groups/0/Items/0]
Name=keyboard-us
Layout=

[Groups/0/Items/1]
Name=${1:-mozc}
Layout=

[GroupOrder]
0=Default
PROFILE
