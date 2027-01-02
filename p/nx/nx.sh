# What guest.sh does, on a NixOS host
cd /var/t; d=/var/t/desk; t0=today
sed '/^d=\/var\/t\/desk/,$d' $d/guest.sh > lib.sh; . ./lib.sh
for i in lock run0 key cockpit fast bootc bus; do . $d/$i.sh; done
homes=luks shared= mode=fast rpms= full=; R=10.0.2.2:5000/sway; export NEWPASSWORD=pass1 PASSWORD=pass1; echo $R:latest > /var/t/choice
# Nix starts programs by a wrapper with another name
pgrep() { local a=() i; for i; do case $i in cage) i="[.]?$i(-w.*)?" ;; esac; a+=("$i"); done; command pgrep "${a[@]}"; }
me() { local u=$1; shift; runuser -u $u -- env -i PATH=/run/wrappers/bin:/run/current-system/sw/bin USER=$u HOME=$(home $u) XDG_RUNTIME_DIR=/run/user/$(id -u $u) DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$(id -u $u)/bus "$@"; }
ckunit() { :; }
denied() { deskavc; echo "--- SELinux"; getenforce; timeout 60 selinux-why 2>&1 | head -${1:-60} | cut -c1-240; }
failed() { check "$1: no unit of the host failed" "systemctl --failed --no-legend --plain | tee /var/t/n; [ ! -s /var/t/n ]" || for i in $(cut -d' ' -f1 /var/t/n); do systemctl status --no-pager -l $i | tail -25 | cut -c1-250; done; }
once() { local f u; for f in subuid subgid; do for u in ua ub; do [ $(grep -c ^$u: /etc/$f) = 1 ] || return 1; done; done; }
ids() { check "$1: the users' IDs are there, once" "cat /etc/subuid; once"; }
host1() {
    echo "--- first boot"; cat /etc/os-release | head -3; uname -r; systemctl --version | head -1; cat /sys/kernel/security/lsm; echo
    for i in $(seq 60); do systemctl is-system-running | grep -qE 'running|degraded' && break; sleep 5; done; systemctl is-system-running; cut -d' ' -f1 /proc/uptime
    check "SELinux is on, and permissive" "getenforce | grep -x Permissive; sestatus"
    ps -eo context:60,comm | grep -v kernel_t | sort | uniq -c | sort -rn | head -50
    failed "first boot"; ls -la /var/lib/desktop; cat /etc/containers/systemd/users/live.container.d/nixos.conf; for i in root top; do :; done; b=$(sed -n "s/^Rootfs=\(.*\):O/\1/p" /etc/containers/systemd/users/live.container.d/nixos.conf); nix-store -qR /run/current-system | sort -u > all; nix-store -qR $(nix-store -q --references /etc/containers/systemd/users/live.container.d/nixos.conf 2>/dev/null) $b $(sed -n "s/^Volume=\(.*\):.run.current-system:ro/\1/p" /etc/containers/systemd/users/live.container.d/nixos.conf) | sort -u > live; echo "FACT: host: $(xargs nix-store -q --size < all | awk "{s+=\$1} END {print int(s/1e6)}") MB with the live system, which alone is $(xargs nix-store -q --size < live | awk "{s+=\$1} END {print int(s/1e6)}") MB"
    check "the login screen is the default" "systemctl is-active graphical.target"
    greets "first boot" || greeterwhy; host shot first; ps -eo user:8,pid,context:60,args | grep -E 'greetd|desktop-greeter|cage' | grep -v grep | cut -c1-200
    while read -r t; do printf %s "system_u:object_r:$t:s0" 2> /dev/null > /sys/fs/selinux/context || echo $t; done < labels 2> /dev/null > unknown
    echo "FACT: labels of Sway Atomic: $(wc -l < labels), unknown here: $(xargs < unknown)"
    user ub 30G; user ua 20G; homectl list --no-pager; getent passwd ua ub; ls -la /home; ids "after making them"
    as ub 'id; echo $SHELL; podman info 2>&1 | grep -E "graphDriverName|runtime|rootless" ; cat /proc/self/uid_map; podman unshare cat /proc/self/uid_map; systemctl --user show desktop.service linux.service -p Id -p LoadState -p SourcePath'
    check "ub: the quadlet is a unit of the user" "as ub 'systemctl --user show desktop.service -P LoadState' | grep -x loaded"
    away ub "before the first login"; away ua "before the first login"
    check "a switch of NixOS" "/run/current-system/bin/switch-to-configuration test 2>&1 | tail -15; [ \${PIPESTATUS[0]} = 0 ]"; ids "after a switch"
    denied; echo "--- restart, enforcing from here on"; grep ^options /boot/loader/entries/*.conf; sed -i "/^options/s/ enforcing=[01]//g; /^options/s/\$/ enforcing=1/" /boot/loader/entries/*.conf; touch ready; sync; systemctl reboot; sleep 60
}
sound() { cp tone1000.wav /home/$1/t.wav; chown $1: /home/$1/t.wav; check "$1: sound, from the PipeWire of the host" "as $1 'systemctl --user is-active sound.service' && T=40 in_ $1 'pw-play ~/t.wav'" || as $1 'ls -laR /run/user/$(id -u $1)/sound; systemctl --user status sound pipewire wireplumber --no-pager | tail -20'; }
host2() {
    shots=0 rk=0; echo "--- after a restart"; cut -d' ' -f1 /proc/uptime; check "SELinux is enforcing" "getenforce | grep -x Enforcing"; failed "second boot"; ids "after a restart"
    greets "after a restart" || greeterwhy
    if TRIES=250 enter ub gnome-shell ub-1; then
        check "the desktop runs in a type of its own" "ps -eo context:50,comm | grep desktop_t | sort | uniq -c | sort -rn | head -12; ps -eo context:50,comm | grep desktop_t | grep gnome-shell"; ps -eo user:8,context:50,comm | grep -E 'pipewire|wireplumb'; sleep 15; host key esc; installed ub silverblue; proof ub gnome-shell; started ub; ready ub; line 'cp /etc/os-release typed'; typed ub typed; sound ub; facts ub; stock ub; host shot ub-desktop; quit ub; closes ub "after logout"
    else as ub 'systemctl --user stop desktop.service'; loginctl terminate-user ub; again; fi
    if TRIES=200 enter ua sway ua-1; then
        installed ua $R:latest; proof ua sway; awake; host key meta_l-ret; sleep 5; line 'cp /etc/os-release typed'; typed ua typed; plug ua; sound ua; awake; locked ua; awake; rights ua; first ua; out ua; closes ua "after logout"; greets "after logout" || greeterwhy
    else as ua 'systemctl --user stop desktop.service'; loginctl terminate-user ua; again; fi
    next ua; failed "at the end"; denied 120; timeout 60 selinux-audit 2>&1 | head -40 | cut -c1-240; df -h / | tail -1; echo "##### all done"; sync; systemctl poweroff; sleep 60
}
if [ -e ready ]; then host2; else host1; fi
