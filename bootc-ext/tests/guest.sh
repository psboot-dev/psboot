# In the VM, once a boot.
exec > /dev/ttyS1 2>&1
export HOME=/root PATH=/usr/local/bin:/usr/sbin:/usr/bin
ext=/var/lib/bootc-ext/bin/bootc-ext
s=$(cat /var/t/stage 2>/dev/null || echo 1)
end() { echo "##### all done: $1"; journalctl -b -o cat -u bootc-ext-staged.service | tail -20; sync; systemctl poweroff; exit; }
next() { echo $((s + 1)) > /var/t/stage; sync; systemctl reboot; exit; }
is() { [ "$2" = "$3" ] && echo "ok: $1 is $3" || end "$1 is $2, not $3"; }
yes() { local what=$1; shift; if "$@"; then echo "ok: $what"; else end "$what: no"; fi; }
no() { local what=$1; shift; if "$@"; then end "$what: yes"; else echo "ok: not $what"; fi; }
image() { bootc status --format json | jq -r ".status.$1.image.image.image | sub(\".*:\"; \"\")"; }
told() { cat /var/t/gate.log 2>/dev/null | wc -l; }
arg() { grep -q unit-dropin.initrd-parse-etc /proc/cmdline; }

echo "##### boot $s: $(getenforce) $(systemctl --version | head -1) $(bootc --version)"
nm-online -q -t 60
if [ $s != 1 ] && [ $s != 6 ]; then
    yes "/nix is there" test -d /nix
    mkdir -p /var/nix && mount --bind /var/nix /nix && yes "/nix can be written to" touch /nix/$s
    no "the root writable" touch /x
    yes "zsh runs, by a layer" sh -c "[ $s = 2 ] || zsh -c true"
fi
case $s in
1)
    no "/nix there" test -d /nix
    install -Dm755 -t /var/lib/bootc-ext/plugins /var/t/gate /var/t/rpm-sysext
    yes "rpm-sysext set up" /var/t/rpm-sysext-bin self-install
    yes "bootc-ext set up" /var/t/bootc-ext self-install
    $ext plugins
    yes "mkdir" $ext mkdir /nix
    next ;;
2)
    yes "a package in the layer" $ext layer install -y zsh
    touch /var/t/closed
    no "switched while a plugin is not ready" $ext switch 10.0.2.2:5000/t:2
    is "the staged image" "$(image staged)" 2
    is "held back" "$(bootc status --format json | jq .status.staged.downloadOnly)" true
    next ;;
3)
    is "the image" "$(image booted)" 1
    rm /var/t/closed
    yes "switched" $ext switch 10.0.2.2:5000/t:2
    is "held back" "$(bootc status --format json | jq .status.staged.downloadOnly)" false
    is "times the plugin was told" "$(told)" 1
    next ;;
4)
    is "the image" "$(image booted)" 2
    yes "switched by bootc alone" bootc switch 10.0.2.2:5000/t:1
    for _ in $(seq 60); do [ "$(told)" = 1 ] || break; sleep 3; done
    is "times the plugin was told" "$(told)" 2
    systemctl is-active bootc-ext-staged.service; while systemctl is-active -q bootc-ext-staged.service || [ "$(systemctl is-active bootc-ext-staged.service)" = activating ]; do sleep 3; done
    next ;;
5)
    is "the image" "$(image booted)" 1
    $ext status | tail -8
    $ext status --json | jq -c .plugins | cut -c1-600
    yes "upgrade --check" $ext upgrade --check
    yes "upgrade, with the image the same" $ext upgrade
    yes "mkdir --remove" $ext mkdir --remove /nix
    next ;;
6)
    no "/nix there" test -d /nix
    no "the argument there" arg
    yes "zsh runs, by a layer" zsh -c true
    echo "failed: $(systemctl list-units --failed --no-legend --plain | xargs)"
    echo "denials: $(journalctl -o cat | grep 'avc:  denied' | grep -v 'permissive=1' | grep -vc mac_admin)"
    yes "bootc-ext removed" $ext self-uninstall
    no "anything left" ls -d /etc/bootc-ext /var/lib/bootc-ext /etc/systemd/system/bootc-ext-staged.path
    end works ;;
esac
