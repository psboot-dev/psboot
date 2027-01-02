exec > /dev/ttyS1 2>&1
echo "##### boot $(uptime -p)"; export HOME=/root
host() { echo "@@ $*"; sleep "${WAIT:-3}"; } # the host watches for this line and does it to the VM
in_() { me $1 timeout ${T:-60} podman exec -u $(id -u $1):$(id -g $1) desktop sh -c "$2"; } # inside the user's system
root_() { me $1 timeout 60 podman exec -u 0 desktop sh -c "$2"; } # as the root of that system, which is a subordinate ID outside
sess() { loginctl list-sessions --no-legend | awk -v u=$1 '$3==u && $4=="seat0" && !/tty[2-9]|pts/{print $1; exit}'; }
hint() { loginctl show-session "$(sess $1)" -p Active -p Class -p Seat -p Type | sort | xargs; }
greeting() { command pgrep -a -f '^[^ ]*desktop-greeter login'; } # the login screen
asks() { command pgrep -u $1 -a -f "^[^ ]*desktop-greeter $2"; } # <user> <kind>: list, entry, confirm, say, progress
# rows: the lines of the login screen: user, number of the system or "more"
rows() {
    local i u; for i in /var/lib/desktop/names/*; do u=$(id -un ${i##*/} 2> /dev/null) || continue; echo "$(stat -c %.Y $i/systems 2> /dev/null || echo 0) $u $i/systems"; done | sort -k1,1gr -k2,2 |
        while read -r _ u i; do [ ! -e $i ] || cut -f1 $i | sed "s/^/$u /"; echo "$u more"; done
}
people() { rows | awk '!s[$1]++ {print $1}'; }
# logs <user> [number|more] [password]: the user, if there are several; that system, if it is not the one used last; the password
logs() {
    local i n k=0; n=$(people | grep -nx "$1" | cut -d: -f1); [ "$n" ] || echo "no user $1: $(rows | xargs)"
    if [ $(people | wc -l) -gt 1 ]; then WAIT=1 host key esc; for ((i = $(people | wc -l); i > 1; i--)); do WAIT=1 host key left; done; for ((i = n; i > 1; i--)); do WAIT=1 host key right; done; WAIT=1 host key ret; fi
    [ -z "$2" ] || k=$(rows | grep "^$1 " | grep -nx "$1 $2" | cut -d: -f1)
    if [ "${k:-0}" -gt 1 ]; then WAIT=1 host key tab; WAIT=1 host key spc; for ((i = k; i > 1; i--)); do WAIT=1 host key down; done; host shot $1-systems; WAIT=1 host key ret; fi
    host type ${3:-pass1}; host key ret
}
inl() { me $1 timeout 30 podman exec live env XDG_RUNTIME_DIR=/run/user/$(id -u $1) DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$(id -u $1)/bus WAYLAND_DISPLAY=wayland-0 sh -c "$2"; } # in the live system
lives() { me $1 systemctl --user is-active -q live; }
livelog() { me $1 systemctl --user status live --no-pager -l | head -40; journalctl -b --no-pager -o short-monotonic _UID=$(id -u $1) | grep -v '^$' | cut -c1-230 | tail -120; login 40; }
# looks <user>: what the live system can do and not
looks() {
    seen=1; check "the live system sees the downloads and no other file" "inl $1 'id; ls -A ~; cat ~/file' | tee /var/t/n; grep Downloads /var/t/n && ! grep mine /var/t/n"
    check "the host does nothing else for it" "! inl $1 'desktop host delete 1' && ! inl $1 'desktop host systems' && inl $1 'desktop host files'"
    check "it runs in the type of the desktops" "ps -eo context:60,comm | grep gnome-shell | grep desktop_t"; inl $1 'systemctl --user --failed --no-legend --plain; cat /proc/meminfo | grep Avail'
    WAIT=5 host key meta_l-spc; host shot live-switched; host type gksrmf; WAIT=1 host key spc; host shot live-hangul; inl $1 'gsettings get org.gnome.desktop.input-sources sources; gsettings get org.gnome.desktop.input-sources mru-sources; ps -ef | grep -i ibus | cut -c1-150'; WAIT=1 host key meta_l-spc; WAIT=1 host key ctrl-a; host key backspace
    inl $1 'firefox > /tmp/ff 2>&1 & gnome-control-center network > /tmp/cc 2>&1 & sleep 1'; sleep 20; host shot live-firefox; command pkill -u $1 -f firefox; inl $1 'cat /tmp/ff | tail -5'; sleep 3; host shot live-settings; command pkill -u $1 -f gnome-control-c; inl $1 'tail -5 /tmp/cc'; sleep 3; host shot live-back
}
# go <picture> <image> [user] [name]: the live system and its installer, to the start of the new system
go() {
    local i u=${3:-ua} s=$SECONDS n; for i in $(seq 60); do ! asks $u install > /dev/null || break; sleep 2; done; echo "FACT: $1: the installer after $((SECONDS - s)) s"; sleep 8; host shot $1-live
    check "$1: the live system is there, with the installer" "asks $u install && lives $u" || { livelog $u; return 1; }
    echo "--- ibus"; journalctl -b --no-pager -o short-monotonic _UID=$(id -u $u) | grep -i "ibus\|x11\|xwayland\|gnome-session.target\|gnome-session-init" | cut -c1-200 | head -40; ps -u $u -o pid,ppid,lstart,cgroup:200,args | grep -i "[i]bus\|[X]wayland" | sed 's/user.slice.*live.service//' | cut -c1-260; for i in $(pgrep -u $u ibus-daemon); do tr '\0' ' ' < /proc/$(awk '{print $4}' /proc/$i/stat)/cmdline; echo " <- $i"; done
    WAIT=3 host key esc; [ $mode != w2 ] || [ "$seen" ] || looks $u
    case $2 in file:*) WAIT=1 host key shift-tab; WAIT=1 host key down; sleep 8; host shot $1-files; lsblk -Jlo PATH,HOTPLUG,FSTYPE,MOUNTPOINT; ls -laZ /run/media/$u/*; runuser -u $u -- env HOME=/home/$u.host XDG_RUNTIME_DIR=/run/user/$(id -u $u) systemd-run --user --quiet --pipe --wait sh -c '/etc/desktop/desktop files; echo "exit $?"; lsblk -Jlo PATH,HOTPLUG,FSTYPE,MOUNTPOINT | grep -A4 sda; ls -la /run/media/*/*; find /run/media -type f; id -Z'; WAIT=1 host key tab; WAIT=2 host key ret ;; *) host type ${2// /_SPC_}; WAIT=1 host shot $1-install1; WAIT=9 host key ret ;; esac
    for i in $(seq 90); do pgrep -f 'desktop check ' > /dev/null || break; sleep 1; done; sleep 3; host shot $1-which; WAIT=2 host key ret
    [ -z "$4" ] || { WAIT=1 host key ctrl-a; host type $4; }; host shot $1-name; WAIT=2 host key ret; WAIT=2 host key ret; sleep 6; pgrep -f 'desktop install ' > /dev/null || { WAIT=6 host key ret; }; host shot $1-progress
    check "$1: it gets installed" "pgrep -af 'desktop install '" || livelog $u
    s=$SECONDS; for i in $(seq 1500); do pgrep -f 'desktop install ' > /dev/null || break; sleep 1; done; echo "FACT: $1: installed in $((SECONDS - s)) s"; sleep 4; host shot $1-installed; log $u 12; WAIT=1 host key ret
    for i in $(seq 40); do lives $u || break; sleep 1; done; check "$1: the live system is gone" "! lives $u" || { livelog $u; host shot $1-stays; }
}
check() { if eval "$2" > /var/t/c 2>&1; then echo "PASS: $1"; head -5 /var/t/c | cut -c1-160 | sed 's/^/    /'; else echo "FAIL: $1"; head -c 1500 /var/t/c; echo; return 1; fi; }
deskavc() { # each: who, to what, class: what. by whom
    echo "--- refused to the types of the desktops, or by others to them"; journalctl -b -o cat | grep -aE 'avc: +denied' | grep -E ':desktop(_sound)?_t:' | sed -E 's/.*\{ (.*) \}.*comm=("[^"]*"|[^ ]*).*scontext=[^:]*:[^:]*:([^: ]*).*tcontext=[^:]*:[^:]*:([^: ]*).*tclass=([a-z0-9_]*)(.*permissive=([01]))?.*/\3 \4 \5 p\7|\1|\2/' | awk -F'|' '{n[$1]++; k=split($2,p," "); for(i=1;i<=k;i++) if(!(($1,p[i]) in s)){s[$1,p[i]]; a[$1]=a[$1] " " p[i]} if(!(($1,$3) in t) && length(c[$1])<150){t[$1,$3]; c[$1]=c[$1] " " $3}} END{for(i in n) print "AVC: " n[i], i ":" a[i] " |" c[i]}' | sort
}
denied() { deskavc; echo "--- denied"; journalctl -b -o cat | grep -E 'avc: +denied' | grep -v chcon | grep -o '{.*' | sed 's/pid=[0-9]* //' | sort | uniq -c | sort -rn | head -${1:-20}; journalctl -b -o cat | grep -E 'SELINUX_ERR|invalid_context' | sort -u | tail -8 | cut -c1-300; }
log() { journalctl -b --no-pager -o short-monotonic _UID=$(id -u $1) | grep -v '^$' | cut -c1-230 | tail -${2:-60}; }
home() { local h; h=$(getent passwd $1 | cut -d: -f6); case $h in ""|/) h=/home/$1.host ;; esac; echo $h; } # homed may not tell it while the home is closed
me() { local u=$1; shift; runuser -u $u -- env -i PATH=/usr/bin:/usr/sbin USER=$u HOME=$(home $u) XDG_RUNTIME_DIR=/run/user/$(id -u $u) DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$(id -u $u)/bus "$@"; }
as() { me $1 bash -c "cd; $2"; } # <user> <command>: on the host, with the user's own systemd and podman
login() { journalctl -b -o short-monotonic --no-pager -u greetd -t greeter -t greetd -t cage -t systemd-cat | cut -c1-230 | tail -${1:-60}; }
homed() { echo "--- homed"; homectl list --no-pager; findmnt -l | grep -E '/home|user-home'; ls -ldZ /home/ /home/u* /var/home/u*; journalctl -b --no-pager -o short-monotonic -u systemd-homed -u systemd-homed-activate -t systemd-homed -t systemd-homework | cut -c1-230 | tail -${1:-40}; journalctl -b --no-pager -o short-monotonic | grep -E 'pam_systemd_home|systemd_home[dw]' | grep -v audit | tail -15 | cut -c1-260; }
at() { homectl inspect $1 --no-pager 2>/dev/null | awk '$1=="State:"{print $2}'; } # of the home: active, inactive, ...
why() { # everything about the desktop of one user
    echo "--- why, $1"; local c; c=$(at $1); installwhy $1; systemctl start user@$(id -u $1); systemctl show user-$(id -u $1).slice -p TasksCurrent -p TasksMax | xargs; as $1 'systemctl --user status --no-pager -l desktop.service | head -30; systemctl --user show desktop.service -p Result -p ExecMainStatus -p ActiveState | xargs; systemctl --user show-environment | grep XDG_; podman ps -a; podman logs desktop 2>&1 | tail -20'
    loginctl list-sessions --no-legend; loginctl session-status "$(sess $1)" --no-pager | head -30; ps -u $1 -o pid,context:60,cgroup:90,args | cut -c1-260 | head -40
    echo "journal of $1, the container's systemd --user included"; journalctl -b --no-pager -o short-monotonic --since "$t0" _UID=$(id -u $1) | grep -vE '^$|podman\[|Listening on|Closed |Removed slice|Created slice|Stopped ' | cut -c1-260 | head -${2:-350}
    echo "crashes"; coredumpctl list --no-pager --since "$t0" 2>&1 | tail; coredumpctl info --no-pager --since "$t0" 2>&1 | grep -v 'Module ' | cut -c1-200 | head -60
    echo "logind, DRM, SELinux"; journalctl -b --no-pager -o short-monotonic | grep -iE 'systemd-logind|seat0|drm|avc: ' | cut -c1-230 | tail -30; login 25
    [ "$c" = active ] || { systemctl stop user@$(id -u $1); homectl deactivate $1; }
}
greeter() { for i in $(seq 20); do [ -z "$(sess $1)" ] && greeting > /dev/null && break; sleep 2; done; check "$1 logged out, the login screen is back" "[ -z \"\$(sess $1)\" ] && greeting"; sleep 6; }
again() { login 40; systemctl reset-failed greetd; systemctl restart greetd; sleep 10; } # a fresh login screen after a failure
state() { in_ $1 'systemctl --user is-system-running; systemctl --user --failed --no-legend --plain; systemctl --user list-jobs --no-legend; systemctl --user show-environment | grep -E "XDG_|WAYLAND|LANG|SHELL"; ps -eo pid,etimes,args 2>/dev/null | cut -c1-130 | head -60'; } # inside
# enter <user> <compositor> <name of the picture>
# want <user>: the image that they choose
want() { case $1 in ul) echo "$image" ;; ua) cat /var/t/choice ;; ub) echo quay.io/fedora-ostree-desktops/silverblue:45 ;; un) case $mode in namios*) echo namios ;; *) echo "nixos sway" ;; esac ;; esac; }
# choose <user>: answers the question of the first login, with the keyboard
choose() {
    local i
    check "$1: the first login asks which system" "asks $1 install; loginctl show-session \"\$(sess $1)\" -p Type -p Active | xargs"
    go $1 "$(want $1)" $1
}
enter() {
    host shot $3-greeter; t0=$(date '+%F %T'); logs $1 $4; r=1
    for i in $(seq 20); do sleep 2; ! ls -d /home/$1.host/system/{sysroot,linux,nixos,namios} 2> /dev/null | grep -q . || break; ! asks $1 "(list|install)" > /dev/null || { choose $1; break; }
        [ $i != 8 ] || pgrep -u $1 -x systemd > /dev/null || { echo "FACT: the password has not arrived, once more"; journalctl -b --no-pager -u greetd -u systemd-homed | tail -5; host key esc; host type pass1; host key ret; }; done
    for i in $(seq ${TRIES:-40}); do
        pgrep -u $1 -x $2 > /dev/null && { r=0; break; }
        ! asks $1 say > /dev/null || { echo "a window says: $(asks $1 say)"; host shot $3-says; journalctl -b --no-pager -o cat _UID=$(id -u $1) | tail -40 | cut -c1-300; break; }
        [ $i != 8 ] || { echo "no $2 yet; inside"; state $1; host shot $3-wait; }
        [ $((i % 20)) != 0 ] || echo "still waiting: $(df -h --output=used /home/$1.host | tail -1)"
        [ $i -lt 6 ] || [ -n "$(sess $1)" ] || { echo "the session of $1 has ended"; break; }; sleep 3
    done
    echo "$2 after $((i * 3)) s"; sleep 12; pgrep -u $1 -x $2 > /dev/null || r=1; host shot $3
    if [ $r = 0 ]; then echo "PASS: $3: $1 is in $2"; else echo "FAIL: $3: $1 is in $2"; [ -z "$(sess $1)" ] || state $1; why $1; homed; fi; return $r
}
line() { local w='' c k; for ((k = 0; k < ${#1}; k++)); do c=${1:k:1}; case $c in [a-z0-9]) w+=$c; continue ;; esac; [ -z "$w" ] || WAIT=2 host type $w; w=; case $c in ' ') c=spc ;; /) c=slash ;; -) c=minus ;; .) c=dot ;; esac; WAIT=1 host key $c; done; [ -z "$w" ] || WAIT=2 host type $w; host key ret; }
# ready <user>: what is typed reaches the prompt of a terminal; if not, close what is in front and try again
ready() {
    local i; for i in 1 2 3 4 5; do
        line "touch r$((++rk))"; sleep 2; [ ! -e /home/$1/r$rk ] || { echo "$1: the prompt has the keyboard, try $i"; return 0; }
        host shot $1-lost$rk; host key esc; host key ctrl-c
    done; echo "FAIL: $1: the prompt of a terminal has the keyboard"; return 1
}
# proof <user> <compositor>: what is the same for every desktop
proof() {
    hint $1; check "$1: an active wayland session of class user on seat0" "hint $1; [ \"\$(hint $1)\" = 'Active=yes Class=user Seat=seat0 Type=wayland' ]"
    p=$(pgrep -u $1 -x $2 | head -1); as $1 'podman ps --format "{{.Names}} {{.Image}} {{.Status}}"'; ps -o user:8,pid,context:70,cgroup:120,args -p $p | cut -c1-300
    check "$1: $2 runs in the user's system, the base has none" "grep -hE '^(PRETTY_NAME|VARIANT_ID)' /etc/os-release /proc/$p/root/etc/os-release; [ -e /proc/$p/root/usr/bin/$2 ] && [ ! -e /usr/bin/$2 ]"
    check "$1: rootless, in a user namespace whose root is not root" "cat /proc/$p/uid_map; ! grep -qE '^ +[0-9]+ +0 +' /proc/$p/uid_map; [ \$(readlink /proc/$p/ns/user) != \$(readlink /proc/1/ns/user) ]"
    echo "the screen and input it holds: $(ls -l /proc/$p/fd | grep -oE '/dev/(dri|input)/[a-z0-9]*' | sort | uniq -c | xargs)"
    check "$1: /usr is read-only, /etc is not the user's to write but its root's" "! in_ $1 'touch /usr/x' && ! in_ $1 'touch /etc/x' && root_ $1 'echo $1 > /etc/mine; echo $1 > /var/mine; cat /etc/mine /var/mine'"
    check "$1: the ID of the machine is there, and a session bus" "in_ $1 'cat /etc/machine-id; busctl --user --no-legend list | wc -l; grep -E \"processes|open files\" /proc/self/limits' && in_ $1 'busctl --user status > /dev/null' && in_ $1 'cat /etc/machine-id' | cmp - /etc/machine-id"
    check "$1: names resolve inside" "in_ $1 'ls -l /etc/resolv.conf; getent hosts quay.io'"
    in_ $1 'systemctl --user --failed --no-legend --plain; systemctl --user list-units --no-legend --plain --type=service --state=running | cut -c1-110 | head -40; systemd-detect-virt'; sudoer $1
}
# console <user>: log in on tty3
console() {
    for i in 1 2 3; do host key ctrl-alt-f3; sleep 3; [ "$(cat /sys/class/tty/tty0/active)" != tty3 ] || break; echo "still on $(cat /sys/class/tty/tty0/active)"; done
    host type $1; host key ret; sleep 3; host type pass1; host key ret; sleep 5; check "text login on tty3" "loginctl list-sessions --no-legend; loginctl list-sessions --no-legend | grep ' $1 .*seat0 .*user' | grep -v tty1 | grep -qE 'tty3|pts'"
}
plug() { (sleep 3; udevadm trigger -c change --name-match=input/event0) & in_ $1 'SYSTEMD_LOG_LEVEL=debug timeout 7 udevadm monitor --udev 2>&1 | tail -15' > /var/t/plug; check "$1: hears of new and changed devices" "cat /var/t/plug; grep -q '^UDEV *\\[' /var/t/plug"; }
typed() { sleep 2; check "$1: the keyboard reaches a terminal, which is in the user's system" "grep ^PRETTY /home/$1/$2; in_ $1 'cat /etc/os-release' | cmp - /home/$1/$2 && ! cmp -s /etc/os-release /home/$1/$2"; host shot $2; } # <user> <file>: a copy of its os-release
out() { in_ $1 'swaymsg -s $XDG_RUNTIME_DIR/sway-ipc.*.sock exit'; sleep 4; as $1 'systemctl --user show desktop.service -p Result -p ActiveState | xargs' 2>/dev/null; greeter $1; [ -z "$(sess $1)" ] || { loginctl terminate-session "$(sess $1)"; again; }; } # log out of sway
# unsound: un, whose system is not bootc's, plays 1000 Hz
unsound() {
    cp /var/t/tone1000.wav /home/un/t.wav; chown un: /home/un/t.wav; as un 'systemctl --user show sound.service -p ActiveState -p NRestarts'; in_ un 'ls -l $XDG_RUNTIME_DIR/pipewire-0 $XDG_RUNTIME_DIR/pulse; wpctl status | head -40; pactl info | head -8'
    check "un: sound, from the PipeWire of the host" "as un 'systemctl --user is-active sound.service' && T=40 in_ un 'pw-play ~/t.wav'"; check "un: no PipeWire of their own runs" "! in_ un 'systemctl --user is-active pipewire.service pipewire.socket pipewire-pulse.socket wireplumber.service' | grep -x active"
    as un 'podman logs sound 2>&1 | tail -20'; in_ un 'systemctl --user --failed --no-legend --plain; systemctl --user show pipewire.service pipewire.socket wireplumber.service -p Id -p ActiveState -p ConditionResult'
}
# sudoer <user>: sudo inside, as text
sudoer() {
    in_ $1 'command -v sudo run0 pkttyagent; id; sudo -n cat /etc/sudoers.d/desktop'
    in_ $1 'sudo -n id -u; sudo -n touch /etc/by-sudo; sudo -n ls /etc; grep ^ID= /etc/os-release' > /var/t/sudo 2>&1
    check "$1: sudo is root of the user's own system, without a password" "head -4 /var/t/sudo; tail -1 /var/t/sudo; grep -qx 0 /var/t/sudo && grep -qx by-sudo /var/t/sudo && [ ! -e /etc/by-sudo ]"
    check "$1: that root has nothing of the host's: no passwords, no other home, no device" "in_ $1 'sudo -n wc -l /etc/shadow'; ! in_ $1 'sudo -n grep ^$1: /etc/shadow | grep -v :!' && ! in_ $1 'for i in ua ub; do [ \$i = $1 ] || sudo -n ls /home/\$i /var/home/\$i; done; sudo -n ls /home/$1.host 2> /dev/null | grep .' && ! in_ $1 'sudo -n mknod /tmp/vda b 252 0'"
}
# user <user> <size> <whose desktop> [image]. LUKS: with ext4, because the base may lack mkfs.btrfs, homed's default
user() {
    /etc/desktop/desktop user $1 $(store $2) --enforce-password-policy=no < /dev/null; homectl activate $1 < /dev/null || homed 80
    check "$1: a home in: $homes" "homectl inspect $1 --no-pager | grep -iE 'storage|state|disk|uid|file system'; homectl inspect $1 --no-pager | grep -i 'storage:.*$homes'"
    local o=/home/$1.host; mkdir -p $o/home/.config/systemd/user $o/.config; 
    echo yes > $o/home/.config/gnome-initial-setup-done # no first-run assistant over the terminal of the test
    touch $o/host-mark $o/.config/host-mark; cp $d/probe.sh $o/home/; chown -R $1: $o/; restorecon -RF $o/; restorecon /home/$1
    check "$1: /home/$1 is the directory home in $o" "getent passwd $1; ls -ld /home/$1; [ /home/$1/probe.sh -ef $o/home/probe.sh ] && [ \$(getent passwd $1 | cut -d: -f6) = $o ]"
    echo "FACT: $1: labels: $(stat -c '%n %C' /home/$1 $o $o/.config $o/home $o/home/.config $o/home/probe.sh | sed 's/[a-z_]*:object_r://' | tr '\n' ';')"
    private $1 open
    systemctl start user@$(id -u $1) || systemctl status --no-pager user@$(id -u $1)
}
# store <size>: the options of homectl
store() { if [ $shared ]; then :; elif [ $homes = luks ]; then echo --storage=luks --fs-type=ext4 --disk-size=$1; else echo --storage=$homes; fi; }
# used <user>: what the home takes of the disk
used() { if [ $homes = luks ]; then df -h --output=used /home/$1.host | tail -1 | xargs; else sync; btrfs filesystem du -s /home/.homes/$1.homedir | awk 'NR == 2 {print $1 ", only theirs: " $2 ", shared: " $3}'; fi; }
# private <user> <open|closed>: a subvolume is not encrypted. Who else gets into it: "nobody", its owner on the disk; the user, past homed; any other user; root of the user's system, and of another one
private() {
    [ $homes != luks ] || return; local i s=/home/.homes/$1.homedir S; S=$(awk -F: -v u=$1 '$1==u{print $2}' /etc/subuid)
    check "$1, $2: only root gets to the subvolume" "stat -c '%U %a %n' /home/.homes $s; btrfs subvolume show $s > /dev/null && { for i in 65534 $(id -u $1) 60512 $S $((S + 1)) $((S + 65537)); do setpriv --reuid=\$i --regid=\$i --clear-groups ls /home/.homes/ $s/ $s/.config/host-mark; done | tee /var/t/n; [ ! -s /var/t/n ]; }"
}
# away <user> <when>: the home closes when nobody uses it; what of theirs is then still readable outside the encrypted file
away() {
    local U S; U=$(id -u $1); S=$(awk -F: -v u=$1 '$1==u{print $2}' /etc/subuid); systemctl stop user@$U; for i in $(seq 30); do [ "$(at $1)" != inactive ] || [ -e /run/user/$U ] || break; sleep 3; done
    check "$1, $2: the home is closed" "homectl inspect $1 --no-pager | grep -E 'State|Disk'; ls -ld /home/$1; ls -lA /home/$1.host; [ \"\$(at $1)\" = inactive ] && [ ! -e /home/$1/ ] && ! findmnt -l | grep -q 'home/$1.host '"
    check "$1, $2: their system is in it, nothing outside" "find /var /etc /run /tmp -xdev \\( -uid $U -o -uid +$((S - 1)) -uid -$((S + 65536)) \\) ! -path '*/home/$1.home*' ! -path '/var/lib/*/users/*' ! -path '/var/lib/desktop/names/*' 2>/dev/null | head -20 | tee /var/t/left; [ ! -s /var/t/left ]"
    private $1 closed
    [ "$(at $1)" = inactive ] || { homed; fuser -vm /home/$1.host 2>&1 | head -20; ps -u $1 -o pid,cgroup:90,args | head; loginctl list-sessions --no-legend; }
}
units() { systemctl list-unit-files --state=enabled --no-legend | awk '{print $1}' | sort; }
etc() { ostree admin config-diff | sort; }
d=/var/t/desk; . $d/lock.sh; . $d/run0.sh; . $d/key.sh; . $d/cockpit.sh; . $d/fast.sh; . $d/bootc.sh; . $d/bus.sh; systemctl --version | head -1; bootc status | head -30
homes=$(cat /var/t/home); shared=; [ $homes != shared ] || { shared=1 homes=luks; } # shared: LUKS as homed makes it by default, btrfs inside
mode=$(cat /var/t/mode); rpms=; setup=setup.sh; case $mode in *rpm) rpms=1; setup=setup-rpm.sh; export PATH=$PATH:/var/lib/rpm-sysext/bin ;; esac; echo "mode: $mode, the login screen from $setup" # full, full-rpm, fast, fast-rpm
case $mode in full*) full=1 ;; *) full= ;; esac
case $mode in pool) . $d/pool.sh; case $homes in churn|grow|ours) churn ;; *) pooltest ;; esac; exit ;; esac
case $mode in nixos*) . $d/nixos.sh ;; esac
case $mode in namios*) . $d/namios.sh ;; esac
case $mode in sound*) . $d/sound.sh ;; esac
case $mode in update) . $d/update.sh ;; esac
case $mode in many | more | [tuvw][0-9]) . $d/many.sh ;; esac
case $mode in under) . $d/under.sh ;; esac
case $mode in one) . $d/one.sh ;; esac
case $mode in linux-*) . $d/linux.sh ;; esac
case $mode in mesa-*) . $d/mesa.sh ;; esac
export NEWPASSWORD=pass1 PASSWORD=pass1
[ "$mode" != old ] || { . $d/old.sh; exit; }
if [ -e /var/t/ready ]; then run; exit; fi # after the restart
rpm -q podman crun catatonit passt systemd selinux-policy container-selinux polkit authselect | xargs; ls -l /dev/dri; free -m | sed -n 2p
units > /var/t/units.0; etc > /var/t/etc.0; rpm -qa | sort > /var/t/rpm.0; systemctl get-default; authselect current; grep -E '^(passwd|group|shadow)' /etc/nsswitch.conf

said() { if [ $r = 0 ]; then echo 'PASS: setup ran to its end'; else echo "FAIL: setup stopped with $r at: $(tail -3 /var/t/setup.log | xargs)"; fi; }
REPO=10.0.2.2:5000/isolated; echo "--- 0. packages: what Fedora has"
rpm -qf /usr/bin/homectl /usr/lib/systemd/systemd-homed; rpm -q btrfs-progs e2fsprogs xfsprogs cryptsetup-libs
for i in 1 2 3; do dnf -q repoquery --qf '%{name} %{version}-%{release}\n' greetd greetd-selinux cage wlr-randr gtk4 && break; sleep 10; done
if [ "$rpms" ]; then curl -sSfL --retry 5 --retry-all-errors --retry-delay 20 -o /var/t/rpm-sysext https://github.com/eseiker/rpm-sysext/releases/download/v0.7.2/rpm-sysext-x86_64; chmod +x /var/t/rpm-sysext; restorecon /var/t/rpm-sysext; /var/t/rpm-sysext self-install 2>&1 | tail -5; fi
add=; [ -e /usr/libexec/podman/catatonit ] || add+=" catatonit"; command -v pasta > /dev/null || add+=" passt"; command -v homectl > /dev/null || add+=" systemd-udev /usr/bin/homectl"; echo "missing in the base for the containers and homed: ${add:-nothing}"
[ -z "$add" ] || [ -z "$rpms" ] || rpm-sysext install -y $add 2>&1 | tail -20
r=0; { podman run --rm --security-opt label=disable -v /etc:/host/etc $REPO:host && restorecon -R /etc/desktop /etc/containers && /etc/desktop/desktop setup; } > /var/t/setup.log 2>&1 || r=$?
t=$R:latest; [ $mode = fast ] || [ $mode = full ] || [ $mode = under ] || t=quay.io/fedora-ostree-desktops/sway-atomic:45; echo $t > /var/t/choice; ls -lZ /etc/desktop; cat /etc/desktop/from; wc -l /etc/desktop/labels; cat /etc/desktop/desktop.cil; tail -40 /var/t/setup.log; said
if [ "$rpms" ]; then check "rpm-sysext installs the login screen" "rpm-sysext status; command -v greetd cage desktop-greeter"; else greeterimage; fi
polkitd
echo "--- 1. what root added: packages"; rpm -qa | sort | comm -13 /var/t/rpm.0 -; echo "files in /etc (A added, M changed, D deleted)"; etc | comm -13 /var/t/etc.0 -; echo "enabled units"; units | comm -13 /var/t/units.0 - | xargs; systemctl get-default
(cd /etc; grep -H . greetd/config.toml pam.d/greetd | grep -v ':#'); grep -r systemd_home /etc/pam.d/ /etc/authselect/ | head -20; grep -E '^(passwd|group|shadow)' /etc/nsswitch.conf; systemctl cat greetd | cut -c1-160; ls -lZ /usr/bin/greetd /usr/bin/cage /usr/lib/systemd/systemd-hom*; ls /usr/share/selinux/packages 2>/dev/null; semodule -l | grep -iE 'greetd|homed'
grep -q systemd_home /etc/pam.d/system-auth && echo "PASS: authselect put homed in PAM" || echo "FAIL: authselect put homed in PAM"

echo "--- only for this VM, which has no GPU: wlroots draws without one, and the login screen speaks to the journal"
echo 'export WLR_RENDERER=pixman GSK_RENDERER=cairo' > /etc/profile.d/vm.sh; restorecon /etc/profile.d/vm.sh; sed -i 's|^ExecStart=|Environment=WLR_RENDERER=pixman\n&|' /etc/desktop/session.service
if [ "$rpms" ]; then
    sed -i 's|^command = "cage|command = "systemd-cat -t greeter cage|' /etc/greetd/config.toml; grep ^command /etc/greetd/config.toml
else greetervm; fi

echo "--- 2. users, with a home of homed"
prepare
