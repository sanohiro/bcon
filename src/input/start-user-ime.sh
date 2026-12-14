# Invoked by /bin/sh after bcon drops to the login account.
set -eu
umask 077
private=$1
uid=$2

# /run/user can be absent on consoles without pam_systemd. The fallback is
# below sticky /tmp. Only use an existing directory owned by this account.
mkdir -m 700 -- "$private" 2>/dev/null || :
[ ! -L "$private" ] && [ -d "$private" ] &&
    [ "$(stat -c '%u:%a' -- "$private")" = "$uid:700" ] || exit 1

conf=$HOME/.config/fcitx5
if [ ! -e "$conf/profile" ] && [ ! -L "$conf/profile" ]; then
    for ime in mozc anthy skk kkc; do
        [ -f "/usr/share/fcitx5/addon/$ime.conf" ] || continue
        if mkdir -p -- "$conf" && tmp=$(mktemp -- "$conf/.bcon-profile.XXXXXXXX"); then
            # Publish a complete profile only if no other process created one.
            trap 'rm -f -- "$tmp"' EXIT
            cat >"$tmp" <<PROFILE
[Groups/0]
Name=Default
Default Layout=us
DefaultIM=keyboard-us

[Groups/0/Items/0]
Name=keyboard-us
Layout=

[Groups/0/Items/1]
Name=$ime
Layout=

[GroupOrder]
0=Default
PROFILE
            ln -T -- "$tmp" "$conf/profile" || :
            rm -f -- "$tmp"
            trap - EXIT
        fi
        break
    done
fi

command -v fcitx5 >/dev/null
tmp=$(mktemp -- "$private/config.XXXXXXXX")
trap 'rm -f -- "$tmp"' EXIT
cat >"$tmp" <<BUS
<busconfig>
  <listen>unix:tmpdir=$private</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow user="$uid"/>
    <allow user="root"/>
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <allow own="*"/>
  </policy>
</busconfig>
BUS
mv -fT -- "$tmp" "$private/bus.conf"
trap - EXIT
# Keep both processes attached to this launcher's lifetime. The last read gets
# EOF on bcon shutdown, including an abrupt exit.
bus=
ime=
cleanup() {
    trap - EXIT HUP INT TERM
    for pid in $ime $bus; do
        kill -TERM "$pid" 2>/dev/null || :
        kill -CONT "$pid" 2>/dev/null || :
    done
    # EOF can also mean bcon died, so bound cleanup in the launcher itself.
    # Signal only processes that are still children of this shell.
    sleep 0.2
    children=$(cat "/proc/$$/task/$$/children" 2>/dev/null || :)
    for pid in $ime $bus; do
        case " $children " in
            *" $pid "*) kill -KILL "$pid" 2>/dev/null || : ;;
        esac
    done
    wait || :
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
dbus-daemon --nofork --config-file="$private/bus.conf" --address="$DBUS_SESSION_BUS_ADDRESS" </dev/null >/dev/null &
bus=$!
tries=0
while [ ! -S "${DBUS_SESSION_BUS_ADDRESS#unix:path=}" ]; do
    kill -0 "$bus" && [ "$tries" -lt 100 ] || exit 1
    tries=$((tries + 1))
    sleep 0.02
done
fcitx5 -r </dev/null >/dev/null &
ime=$!
printf 'ready\n'
read -r _ || :
