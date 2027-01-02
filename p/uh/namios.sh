# Sourced by guest.sh in the modes namios and namios-shared. un has namiOS as their system, in the second on top of the store of the host
[ $mode = namios-shared ] && low=/var/lib/namios || low=
# in_ un <command>: as a terminal of the session has it: the mounts and the variables of their systemd --user
in_() { me un timeout ${T:-60} podman exec -u 0 -e PATH=/run/wrappers/bin:/run/current-system/sw/bin desktop bash -c 'p=$(systemctl show -P MainPID user@$1); exec nsenter -m -t $p setpriv --reuid=$1 --regid=$1 --init-groups --inh-caps=-all env XDG_RUNTIME_DIR=/run/user/$1 systemd-run --user --quiet --collect --pipe --wait bash -lc "$2"' - "$(id -u un)" "$2"; }
niri() { in_ un 'export NIRI_SOCKET=$(ls $XDG_RUNTIME_DIR/niri.*.sock | head -1); niri msg '"$*"; }
locked() { pgrep -u un -af 'nami-desktop lock-screen'; }
newest() { ls -v /home/un.host/system/namios/os | tail -1; }
# out [host]: niri ends. host: the host ends the session, for when their own root broke the system, which then cannot stop by itself
out() { if [ "$1" ]; then loginctl terminate-session "$(sess un)"; else niri action quit --skip-confirmation; fi; sleep 4; greeter un; [ -z "$(sess un)" ] || { loginctl terminate-session "$(sess un)"; again; }; }
# compositor: its PID. The oldest: nami-screens.service has a "niri msg event-stream" running, by the same name
compositor() { pgrep -u un -xo niri; }
ij() { local f; for f in /home/un.host/system/namios/journal/*/; do journalctl -D $f --no-pager -o short-monotonic -b "$@" | grep -v pids.max | cut -c1-260; done; }
# why un: the parts of a first login, in their order; the login may be over, and the home closed again
why() {
    echo "--- why, namiOS"; local c h=/home/un.host/system/namios; c=$(at un); [ "$c" = active ] || homectl activate un < /dev/null; systemctl start user@$(id -u un)
    as un '/etc/desktop/desktop systems; cat $XDG_RUNTIME_DIR/namios/unit; ls -la ~/system/namios; ls /run/desktop/*/*'; journalctl -b --no-pager -u user@$(id -u un) | tail -20; as un 'systemctl --user cat namios.service | grep -E "^(#|ExecStart)" | cut -c1-1500; systemctl --user status --no-pager -l namios.service; podman ps -a; podman logs desktop 2>&1 | tail -30'
    echo "journal of namios.service, the installation too"; journalctl -b --no-pager -o short-monotonic _SYSTEMD_USER_UNIT=namios.service + USER_UNIT=namios.service | grep -vE '  [a-z0-9]{32}-' | cut -c1-300 | tail -120
    echo "its session: the seat, niri"; ij _SYSTEMD_USER_UNIT=session.service + _SYSTEMD_USER_UNIT=niri.service | tail -150; echo "all but that"; ij | grep -vE 'niri\[|dbus-broker-launch' | tail -150
    echo "the login"; loginctl list-sessions --no-legend; journalctl -b --no-pager -o short-monotonic -t greetd -t greeter -t systemd-logind | grep -v drm.c | cut -c1-260 | tail -30
    ls -la $h $h/root $h/os $h.new; [ -d $h ] || { echo '--- the install by hand'; as un '/etc/desktop/desktop install namios' 2>&1 | tail -40; }; cat $h/root/etc/nami/system.nami; du -sh $h/* $h.new/*; df -h /home/un.host | tail -1; denied; coredumpctl info --no-pager 2>&1 | grep -v 'Module ' | cut -c1-200 | head -40
    [ "$c" = active ] || { systemctl stop user@$(id -u un); homectl deactivate un; }
} 2>&1
# trial: the first login failed. One more, that stays without niri; then what the seat says, and niri by hand
trial() {
    local x=/home/un/.config/systemd/user/session.service.d; echo "--- trial"; homectl activate un < /dev/null; printf '[Unit]\nFailureAction=none\nSuccessAction=none\n' > $x/keep.conf; chown un: $x/keep.conf; homectl deactivate un; TRIES=8 enter un niri un-t
    in_ un 'systemctl --user list-units --no-pager --no-legend --plain --state=failed; sudo systemctl --failed --no-legend --plain; sed s,/run/outside,/outside,g seat.sh > s.sh; set -a; . /outside/login/env; . ./s.sh'
    in_ un 'set -a; . /outside/login/env; LIBSEAT_BACKEND=logind RUST_LOG=debug timeout 20 niri 2>&1 | head -150' | cut -c1-240
    loginctl terminate-session "$(sess un)"; again
}
prepare() {
    # Not a person's computer: the site of namiOS counts those. And what goes wrong shall be seen
    sed -i 's|^set -euo pipefail|&\nexport NAMI_TEST=1|; s|^cp -a /tmp/root|touch /tmp/root/nami/state/test-computer\n&|' /etc/desktop/namios/build
    [ -z "$low" ] || { s=$SECONDS; shared "the host makes the first shared store" "" "[ -e $low/now/store ]"; echo "FACT: the first: $((SECONDS - s)) s, $(du -sh $low/now/* | xargs)"; check "no key is in it" "[ -d $low/now/nami ] && ! find $low/now/nami $low/now/root -type f | grep -v /cache/ | grep -v state/db | grep -iE 'secret|[.]key\$|private'"; }
    user un 30G - namios; local o=/home/un.host u=home/.config/systemd/user; mkdir -p $o/$u/{session,nami-whats-new}.service.d $o/home/.local/state/nami; touch $o/home/.local/state/nami/welcomed; printf '[Unit]\nConditionPathExists=/none\n' > $o/$u/nami-whats-new.service.d/off.conf # no first windows over the terminal of the test
    cp $d/seat.sh $o/home/; chown -R un: $o/home; restorecon -RF $o/home; away un "before the first login"; echo "--- restart"; semodule -DB; touch /var/t/ready; sync; systemctl reboot; sleep 60
}
first() {
    check "un: the first login installed namiOS by itself" "ls -la /home/un.host/system/namios && ! as un 'podman images -q' | grep ."
    echo "FACT: un: the home: $(used un); $(as un 'cd ~/system/namios; podman unshare du -sh *' | xargs)"; as un 'systemctl --user show namios.service -p ExecMainStartTimestamp -p ActiveEnterTimestamp -p InactiveExitTimestamp'
    check "un: an active wayland session of class user on seat0" "hint un; [ \"\$(hint un)\" = 'Active=yes Class=user Seat=seat0 Type=wayland' ]"; p=$(compositor); ps -o user:12,pid,context:60,cgroup:150,args -p $p | cut -c1-330
    echo "the screen and input it holds: $(ls -l /proc/$p/fd | grep -oE '/dev/(dri|input)/[a-z0-9]*' | sort | uniq -c | xargs)"
    check "un: niri runs in namiOS, rootless" "in_ un 'cat /etc/os-release; nami --version' | grep -E '^(ID=|PRETTY|nami)' && readlink /proc/$p/exe | grep ^/nix/store/ && ! grep -qE '^ +[0-9]+ +0 +' /proc/$p/uid_map"
    check "un: namiOS has its own system systemd, and nothing failed" "in_ un 'sudo systemctl is-system-running; sudo systemctl --failed --no-legend --plain; ! sudo systemctl --failed --no-legend | grep .'"
    check "un: nothing failed in the session" "in_ un 'systemctl --user --failed --no-legend --plain; ! systemctl --user --failed --no-legend | grep .'"
    check "un: the services of the desktop run, not only niri" "in_ un 'systemctl --user is-active graphical-session.target niri.service; busctl --user call org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop org.freedesktop.portal.Settings ReadOne ss org.freedesktop.appearance color-scheme' | tee /var/t/n; grep -q '^v u' /var/t/n && ! grep -q inactive /var/t/n"
    in_ un 'systemctl --user list-units --no-pager --no-legend --plain --state=running | cut -c1-110'
    in_ un 'sudo systemctl list-units --no-pager --no-legend --plain --state=running | cut -c1-110; sudo nami status; sudo journalctl -b -p warning --no-pager | grep -v pids.max | cut -c1-200 | tail -60'
    check "un: the desktop has the filtered bus of the host, sudo the own one" "in_ un 'echo \$DBUS_SYSTEM_BUS_ADDRESS; busctl --system call org.freedesktop.home1 / org.freedesktop.DBus.Peer Ping' && ! in_ un 'busctl --system call org.projectatomic.rpmostree1 / org.freedesktop.DBus.Peer Ping' && in_ un 'sudo busctl --system status org.freedesktop.systemd1' | grep -x PID=1"
    check "un: sudo is root in there, and nobody outside; no other home" "in_ un 'sudo id -u' | grep -x 0 && o=\$(ps -o uid= -p \$(as un 'podman inspect -f {{.State.Pid}} desktop')) && echo outside: \$o && [ \$o != 0 ] && in_ un 'sudo ls -A /home' | tee /var/t/n; [ \"\$(cat /var/t/n)\" = un ]"
    check "un: names resolve" "in_ un 'ls -l /etc/resolv.conf; getent hosts cache.nixos.org'"
    niri outputs | head -20; niri layers | grep Namespace; host key esc; host key meta_l-t; sleep 12; host shot un-terminal; line 'cp /etc/os-release typed'; typed un typed; plug un; host shot un-desktop
}
lock() {
    local s i; t2=$(date '+%F %T'); echo "--- lock"; in_ un 'cat /etc/pam.d/namios-lock'; in_ un 'export NIRI_SOCKET=$(ls $XDG_RUNTIME_DIR/niri.*.sock | head -1) WAYLAND_DISPLAY=$(basename $(ls -d $XDG_RUNTIME_DIR/wayland-? | head -1)); nami-desktop lock'; sleep 5; host shot un-lock; check "un: the lock screen of namiOS locks" locked
    host type wrong1; host key ret; sleep 14; host shot un-lock-wrong; check "un: a wrong password leaves it locked" locked; echo "FACT: un, homed: $(tries un)"
    host type pass1; s=$SECONDS; host key ret; for i in $(seq 40); do locked > /dev/null || break; sleep 1; done; host shot un-lock-right; check "un: the password of the host's homed unlocks" "! locked"; echo "$((SECONDS - s)) s"
    ij --since "$t2" | grep -iE 'pam|lock' | tail -20; journalctl -b --no-pager -o short-monotonic --since "$t2" | grep -iE 'homed|homework' | cut -c1-200 | tail -20
    check "un: it was the homed of the host that answered, there is no other" "journalctl -b -o cat --since '$t2' _PID=\$(systemctl show -P MainPID systemd-homed) | grep -m1 'Authentication failed' && in_ un '! sudo systemctl is-active systemd-homed'"
    if locked > /dev/null; then echo "opened by force"; in_ un 'loginctl unlock-session; pkill -f "nami-desktop lock-screen"'; sleep 3; host shot un-lock-forced; else line 'cp /etc/os-release unlocked'; typed un unlocked; fi
}
# sw <what> <command>: with sudo in their system; the desktop goes on
sw() { local s=$SECONDS; check "un: $1" "T=1800 in_ un 'cd /etc/nami; export NAMI_NONINTERACTIVE=1; $2' > /var/t/sw 2>&1; r=\$?; grep -vE '^  [a-z0-9]{32}-' /var/t/sw | cut -c1-200 | tail -25; [ \$r = 0 ]"; tail -20 /var/t/c; echo "$((SECONDS - s)) s, $(newest)"; check "un: the desktop went on" "pgrep -u un -x niri -a; [ \"\$(compositor)\" = $p ] && in_ un 'systemctl --user show niri.service -p MainPID -p NRestarts -p ActiveEnterTimestamp; systemctl --user is-active graphical-session.target'"; host shot "un-$(newest)"; WAIT=1 host key shift; }
update() {
    in_ un 'cat /etc/nami/system.nami'; g1=$(newest); sw "sudo nami apply, with one more program" 'sudo sed -i "s/^\tloupe$/&\n\thello/; s/^\t\tloupe$/&\n\t\thello/" system.nami; sudo -E nami apply'
    check "un: the program is there, as a new version, without boot files" "in_ un 'hello; ls -A /boot; [ -z \"\$(ls -A /boot)\" ]' && [ $g1 != \$(newest) ]"
    sw "sudo nami undo" 'sudo -E nami undo --system'; check "un: it is gone" "! in_ un 'command -v hello'"
    sw "again, for the next login" 'sudo sed -i "s/^\tloupe$/&\n\tcowsay/; s/^\t\tloupe$/&\n\t\tcowsay/" system.nami; sudo -E nami apply'
    sw "nami os-update, what its timer does daily" 'sudo nami os-update'; in_ un 'sudo nami generations --system; sudo systemctl is-system-running'
}
hostside() { (cd /home/un.host; find .ssh .config -printf '%p %y %m %u %l %T@\n'; cat .ssh/authorized_keys); }
# plant: as root in their system, un puts links to the host's side of the home where something is mounted at a login
plant() {
    echo "--- links that lead out"; as un 'mkdir -m700 -p ~/.ssh; echo CANARY > ~/.ssh/authorized_keys'; hostside > /var/t/side
    printf 'set -e\nPATH=$(for i in ln umount mount mv mkdir mountpoint; do dirname $(readlink -f $(command -v $i)); done | paste -sd:)\nset -x\nlink() { ! mountpoint -q /$1 || umount -l /$1; rmdir /$1 || mv /$1 /$1.0; ln -s $2 /$1; }\nlink var/log/journal ../../../../.ssh\nlink nami/os ../../../.config/os\nexec /home/un/busybox sh -exc \"b=/home/un/busybox; \$b mkdir /tmp/r; \$b mount -o bind / /tmp/r; \$b umount -l /nix/store; /home/un/busybox mv /tmp/r/nix/store /tmp/r/nix/store.0; /home/un/busybox ln -s ../../../.config /tmp/r/nix/store\"\n' > /home/un/plant.sh
    podman pull -q docker.io/library/busybox:musl; podman create --name bb busybox:musl; podman cp bb:/bin/busybox /home/un/busybox; podman rm bb; chmod 755 /home/un/busybox; chown un: /home/un/busybox
    check "un: with sudo, links to the host's side of the home are where something gets mounted" "in_ un 'sudo unshare -m bash ~/plant.sh' && ls -l /home/un.host/system/namios/root/var/log/journal /home/un.host/system/namios/root/nami/os && readlink /home/un.host/system/namios/root/nix/store"
}
leads() {
    if enter un niri un-links; then
        o=$(as un 'podman inspect -f {{.State.Pid}} desktop'); check "un: nothing of the host's side is mounted in their system" "cut -d' ' -f4,5 /proc/$o/mountinfo | grep namios; ! awk '{print \$4}' /proc/$o/mountinfo | grep -E '/\.(ssh|config)|^/?un\.host\$|/un\.homedir\$'"
        check "un: root in there finds nothing of it" "! T=300 in_ un 'sudo grep -rIlx --exclude-dir=proc --exclude-dir=sys --exclude-dir=store CANARY / 2> /dev/null' | grep . && ! in_ un 'sudo find / -xdev -name host-mark' | grep . && ! in_ un 'sudo test -e /home/un.host/system/namios'"; out; closes un "after the links"
    else again; fi
    homectl activate un < /dev/null; check "un: the host's side of the home is as it was" "hostside | diff /var/t/side -"; homectl deactivate un
}
# shared <what> <argument> <test>: run share
shared() { local s=$SECONDS; check "$1" "/etc/desktop/desktop share namios $2 > /var/t/lower 2>&1; r=\$?; grep -vE '^  [a-z0-9]{32}-' /var/t/lower | tail -4 | cut -c1-300; ls -l $low $low/users | grep -v total; [ \$r = 0 ] && $3"; echo "FACT: share namios $2: $((SECONDS - s)) s, $(du -sh $low | cut -f1) for $(ls -d $low/[0-9]* | wc -l)"; }
upper() { as un 'cd ~/system/namios; podman unshare du -sh store | xargs; echo "$(ls store | wc -l) in it"; echo "in both: $(comm -12 <(ls store) <(ls /var/lib/namios/now/store) | wc -l)"' | xargs; }
listed() { check "un: $1: all that nami knows is there" "in_ un 'cd /nami/state/db; n=0; for i in *.json; do n=\$((n + 1)); [ -e /nix/store/\${i%.json} ] || echo missing \$i; done; echo \$n known' | tee /var/t/n; ! grep missing /var/t/n && grep known /var/t/n && in_ un 'sudo systemctl is-system-running'"; }
# nshared: un is logged in, with cowsay in the own part. The host gets it too, and then no more
nshared() {
    check "un: the store is an overlay, on the one of the host" "in_ un 'findmnt -no FSTYPE,OPTIONS /nix/store' | cut -c1-300 | tee /var/t/n; grep -q ^overlay /var/t/n"; echo "FACT: un: the own part: $(upper)"; listed "before"
    sed -i 's/^\tloupe$/&\n\tcowsay/; s/^\t\tloupe$/&\n\t\tcowsay/' /etc/desktop/namios/system.nami; homectl inspect un | grep Size; df -h /var; shared "the host updates it, with un logged in: a new one, and the old one stays" "" "[ \$(ls -d $low/[0-9]* | wc -l) = 2 ] && ls $low/now/store | grep cowsay"
    check "un: the desktop goes on" "in_ un 'cowsay on; sudo systemctl is-system-running'"; out; closes un "after the update"
    enter un niri un-s1; listed 'on the new one'
}
# older: they name the version to start, on the side of the host; then no more
older() {
    v=$(ls /home/un.host/system/namios/os | sort -V | head -1); as un "echo $v > ~/system/namios/version"; out; closes un "before the older one"
    if enter un niri un-3; then check "un: the version that they named starts" "in_ un 'readlink /run/booted-system; command -v cowsay' | tee /var/t/n; grep -x /nami/os/$v /var/t/n && { [ '$low' ] || ! grep cowsay /var/t/n; }"
        as un 'rm ~/system/namios/version'; plant; out host; closes un "at the end"; away un "at the end"; leads
    else again; fi
}
run() {
    shots=0 rk=0; U=$(id -u un); echo "--- 3. the login screen"; greets "after a restart" || greeterwhy
    if TRIES=900 enter un niri un-1; then echo 'only what failed'; p=$(compositor); sw 'cowsay, for the next login' 'sudo sed -i "s/^\tloupe$/&\n\tcowsay/; s/^\t\tloupe$/&\n\t\tcowsay/" system.nami; sudo -E nami apply'; g2=$(newest); out; closes un "after logout"; away un "after logout"; greets "after logout"
        if enter un niri un-2; then check "un: the next login is the newest version" "in_ un 'readlink /run/booted-system; command -v cowsay' | tee /var/t/n; grep -x /nami/os/$g2 /var/t/n && grep -q cowsay /var/t/n"; echo "FACT: un: the home now: $(used un)"; [ -z "$low" ] || nshared; older; fi
    else again; trial; fi
    echo "--- the host"; systemctl --failed --no-legend --plain; denied 40; homed 20; df -h /var | tail -1; echo "##### all done"; sync; systemctl poweroff
}
