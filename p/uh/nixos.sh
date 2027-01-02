# Sourced by guest.sh in the mode nixos. un has NixOS as their system, base/nixos.sh; ua, with bootc, must not notice
# nixos-seed: un copies the one of the host. nixos-overlay: un on the store of the host; without ua
[ $mode = nixos-shared ] && low=/var/lib/nixos store=nixos/store || low= store=nixos/root/nix/store
eval "$(declare -f in_ | sed '1s/in_/bootc_in_/')"
# in_ un <command>: as a terminal of the session has it: the mounts and the variables of their systemd --user
in_() {
    [ $1 = un ] || { bootc_in_ "$@"; return; }
    me un timeout ${T:-60} podman exec -u 0 -e PATH=/run/wrappers/bin:/run/current-system/sw/bin desktop sh -c 'p=$(systemctl show -P MainPID user@$1); exec nsenter -m -t $p setpriv --reuid=$1 --regid=$1 --init-groups --inh-caps=-all env XDG_RUNTIME_DIR=/run/user/$1 systemd-run --user --quiet --collect --pipe --wait bash -lc "$2"' - "$(id -u un)" "$2"
}
locked() { pgrep -u un -x '(swaylock|[.]swaylock-wrapp)'; } # NixOS wraps it
awake() { WAIT=1 host key shift; ! pkill -USR1 -x '(swaylock|[.]swaylock-wrapp)' || echo "sway had locked itself"; }
gen() { basename "$(readlink /home/un.host/system/nixos/root/nix/var/nix/profiles/system)"; }
# why un: the parts of a first login, in their order; the login may be over, and the home closed again
eval "$(declare -f why | sed '1s/why/bootc_why/')"
why() {
    [ $1 = un ] || { bootc_why "$@"; return; }
    echo "--- why, NixOS"; local c f; c=$(at un); [ "$c" = active ] || homectl activate un < /dev/null; systemctl start user@$(id -u un) # which would wait for a password
    as un '/etc/desktop/desktop systems; cat $XDG_RUNTIME_DIR/nixos/unit; ls -la ~/system/nixos; ls /run/desktop/*/*; findmnt | grep run/desktop'; journalctl -b --no-pager -u user@$(id -u un) | tail -20
    f=$(ls -d /home/un.host/system/nixos/journal/*/ | head -1); echo "journal of NixOS, in $f"; [ -z "$f" ] || { ij() { journalctl -D $f --no-pager -o short-monotonic -b "$@" | cut -c1-260; }
        echo "its session: the seat, sway"; ij _SYSTEMD_USER_UNIT=session.service | grep -vE 'config\.c|commands\.c|main\.c:(66|78|94)|drm.c.* @ ' | tail -160
        echo "all but that"; ij | grep -vE 'logrotate|dbus-broker-launch|bash\[|pids.max' | tail -90; }
    as un 'systemctl --user cat nixos.service | grep -E "^(#|ExecStart)" | cut -c1-900; systemctl --user status --no-pager -l nixos.service desktop.service; podman ps -a; podman logs desktop 2>&1 | tail -30'
    echo "journal of nixos.service"; journalctl -b --no-pager -o short-monotonic _SYSTEMD_USER_UNIT=nixos.service + USER_UNIT=nixos.service | cut -c1-300 | tail -80
    echo "journal of un, the end"; journalctl -b --no-pager -o short-monotonic _UID=$(id -u un) | cut -c1-260 | tail -60
    echo "the login"; loginctl list-sessions --no-legend; journalctl -b --no-pager -o short-monotonic -t greetd -t greeter -t systemd-logind | grep -v 'drm.c' | cut -c1-260 | tail -30
    ls -la /home/un.host /home/un.host/system/nixos /home/un.host/system/nixos/root /home/un.host/system/nixos.new; [ -d /home/un.host/system/nixos ] || { echo '--- the install by hand'; as un '/etc/desktop/desktop install nixos' 2>&1 | tail -40; }; df -h /home/un.host | tail -1
    denied; [ "$c" = active ] || { systemctl stop user@$(id -u un); homectl deactivate un; }
} 2>&1
nswitch() { check "un: sudo nixos-rebuild $1" "T=1200 in_ un 'time sudo nixos-rebuild $1' > /var/t/rebuild 2>&1; r=\$?; grep -vE '^(building|copying|  /nix)' /var/t/rebuild | cut -c1-300 | tail -25; [ \$r = 0 ]"; cat /var/t/c | tail -22; awake; }
# trials: the first login failed. In one more, which stays without sway: sway for some seconds, each time with one thing changed
trials() {
    local t e; echo "--- trials"; homectl activate un < /dev/null; printf '[Unit]\nFailureAction=none\nSuccessAction=none\n' > /home/un/.config/systemd/user/session.service.d/keep.conf; chown un: /home/un/.config/systemd/user/session.service.d/keep.conf; homectl deactivate un
    TRIES=8 enter un sway un-t; [ "$(me un podman inspect -f '{{.State.Running}}' desktop 2>&1)" = true ] || { echo "no container, nothing to try"; again; return; }; e='set -a; . /run/outside/login/env; WLR_RENDERER=pixman'
    try() { echo "--- trial: $1"; me un timeout 60 podman exec -u 0 -e PATH=/run/wrappers/bin:/run/current-system/sw/bin desktop sh -c 'p=$(systemctl show -P MainPID user@$1); exec nsenter -m -t $p unshare -m sh -c "$3; exec setpriv --reuid=$1 --regid=$1 --init-groups --inh-caps=-all env HOME=/home/un XDG_RUNTIME_DIR=/run/user/$1 bash -lc \"\$0\"" "$2"' - "$(id -u un)" "$e; $2; timeout 13 sway -d 2>&1 | grep -E 'wlr\]|server.c' | grep -v ' @ '" "$3" 2>&1 | cut -c1-220 | head -40; }
    b=DBUS_SYSTEM_BUS_ADDRESS=unix:path=/run/outside/bus; try "as it is" "$b LIBSEAT_BACKEND=logind" :
    try "the bus at its usual place" "LIBSEAT_BACKEND=logind" "mount --bind /run/outside/bus /run/dbus/system_bus_socket"
    try "all logins of the host at their usual place" "LIBSEAT_BACKEND=logind" "mount --bind /run/outside/bus /run/dbus/system_bus_socket; mount --rbind /run/outside/systemd /run/systemd"
    try "the screen by name" "$b LIBSEAT_BACKEND=logind WLR_DRM_DEVICES=\$(ls /dev/dri/card* | head -1)" :
    loginctl terminate-session "$(sess un)"; again
}
# old <what>: with the channel of some weeks before, so that there is an update
old() { local f=/etc/desktop/nixos/build; cp $f /var/t/build; sed -i 's|https://channels.nixos.org/nixos-26.11 nixos|https://releases.nixos.org/nixos/26.11/nixos-26.11.3810.c0e0185d28c3 nixos|' $f
    s=$SECONDS; check "desktop share nixos ran to its end" "/etc/desktop/desktop share nixos > /var/t/lower 2>&1; r=\$?; tail -8 /var/t/lower | cut -c1-300; [ \$r = 0 ]"; cat /var/t/build > $f; }
prepare() {
    if [ "$low" ]; then old; echo "FACT: the shared store: $((SECONDS - s)) s, $(du -sh $low | cut -f1)"; ls -lZ $low $low/now/nix; [ -e $low/now ] || { grep -n rror /var/t/lower | cut -c1-300; echo "##### all done"; sync; systemctl poweroff; sleep 60; }
    else swayimage; echo $I > /var/t/I; user ua 14G sway $I; labels $I; fi; etc | comm -13 /var/t/etc.0 - | grep -i nixos
    user un 24G - nixos; local o=/home/un.host; mkdir -p $o/home/.config/systemd/user/session.service.d
    # no GPU here; and what the seat needs, step by step, before sway
    printf '[Service]\nEnvironment=WLR_RENDERER=pixman\nExecStartPre=-/run/current-system/sw/bin/bash -l /home/un/seat.sh\nExecStart=\nExecStart=/run/current-system/sw/bin/bash -lc "exec sway -d"\n' > $o/home/.config/systemd/user/session.service.d/vm.conf
    cp $d/seat.sh $o/home/; chown -R un: $o/home; restorecon -RF $o/home
    away un "before the first login"; [ "$low" ] || away ua "before the first login"; echo "--- restart"; semodule -DB; touch /var/t/ready; sync; systemctl reboot; sleep 60
}
# nlocked: sway of NixOS has no swayidle by itself, so swaylock is started as a key would do it
nlocked() {
    local s i; t2=$(date '+%F %T'); echo "--- lock: un, NixOS"; in_ un 'cat /etc/pam.d/swaylock' | grep home
    in_ un 'swaymsg -s $XDG_RUNTIME_DIR/sway-ipc.*.sock exec "swaylock -f"'; sleep 4; check "un: swaylock locks" locked; host shot un-lock
    host type wrong1; host key ret; sleep 14; host shot un-lock-wrong; check "un: a wrong password leaves it locked" locked; echo "FACT: un, homed: $(tries un)"
    host type pass1; s=$SECONDS; host key ret; for i in $(seq 40); do locked > /dev/null || break; sleep 1; done; host shot un-lock-right
    check "un: the password of the host's homed unlocks" "! locked"; echo "$((SECONDS - s)) s"; ! locked || awake
    in_ un "sudo journalctl -b --no-pager -o short-monotonic --since '-2min'" | grep -iE 'swaylock|pam_' | cut -c1-230 | tail; journalctl -b --no-pager -o short-monotonic --since "$t2" | grep -iE 'homed|homework' | cut -c1-200 | tail -20; line 'cp /etc/os-release unlocked'; typed un unlocked
}
nfirst() {
    check "un: the first login installed NixOS by itself" "ls -la /home/un.host/system/nixos; [ -d /home/un.host/$store ] && ! as un 'podman images -q' | grep ."
    echo "FACT: un: the home: $(used un); the store: $(as un "podman unshare du -sh ~/$store")"; as un 'systemctl --user show nixos.service -p ExecMainStartTimestamp -p ActiveEnterTimestamp -p InactiveExitTimestamp'
    check "un: an active wayland session of class user on seat0" "hint un; [ \"\$(hint un)\" = 'Active=yes Class=user Seat=seat0 Type=wayland' ]"; p=$(pgrep -u un -x sway | head -1); ps -o user:12,pid,context:60,cgroup:150,args -p $p | cut -c1-330
    echo "the screen and input it holds: $(ls -l /proc/$p/fd | grep -oE '/dev/(dri|input)/[a-z0-9]*' | sort | uniq -c | xargs)"
    check "un: sway runs in NixOS, rootless" "in_ un 'cat /etc/os-release' | grep -E '^(ID=nixos|PRETTY)' && readlink /proc/$p/exe | grep ^/nix/store/ && cat /proc/$p/uid_map && ! grep -qE '^ +[0-9]+ +0 +' /proc/$p/uid_map"
    echo "FACT: un: SELinux labels: $(stat -c '%C %n' /home/un.host/system/nixos /home/un.host/$store /home/un.host/system/nixos/root/nix/var/nix/profiles | sed 's/[a-z_]*:object_r://' | tr '\n' ';') PID 1 in there: $(ps -eo user:12,context,args | grep '[s]ystemd/lib/systemd/systemd' | head -2 | cut -c1-160 | xargs)"
    check "un: NixOS has its own system systemd, and nothing failed" "in_ un 'sudo systemctl is-system-running; sudo systemctl --failed --no-legend; sudo loginctl --no-legend; ! sudo systemctl --failed --no-legend | grep .'"
    check "un: the desktop has the filtered bus of the host, sudo the own one" "in_ un 'echo \$DBUS_SYSTEM_BUS_ADDRESS; busctl --system --no-legend list | cut -c1-60; echo; sudo busctl --system --no-legend list | cut -c1-60' > /var/t/b; cat /var/t/b; in_ un 'busctl --system call org.freedesktop.home1 / org.freedesktop.DBus.Peer Ping' && ! in_ un 'busctl --system call org.projectatomic.rpmostree1 / org.freedesktop.DBus.Peer Ping' && in_ un 'sudo busctl --system status org.freedesktop.systemd1' | grep -x PID=1"
    check "un: sudo is root in there, and nobody outside; no other home" "in_ un 'sudo id -u' | grep -x 0 && o=\$(ps -o uid= -p \$(as un 'podman inspect -f {{.State.Pid}} desktop')) && echo outside: \$o && [ \$o != 0 ] && in_ un 'sudo ls -A /home' | tee /var/t/n; [ \"\$(cat /var/t/n)\" = un ]"
    check "un: names resolve" "in_ un 'ls -l /etc/resolv.conf; getent hosts cache.nixos.org'"
    awake; host key meta_l-ret; sleep 5; line 'cp /etc/os-release typed'; typed un typed; plug un; host shot un-desktop
}
nrebuild() {
    printf '{ pkgs, ... }: { environment.systemPackages = [ pkgs.hello ];\n  systemd.services.mine = { wantedBy = [ "multi-user.target" ]; serviceConfig.ExecStart = "${pkgs.coreutils}/bin/sleep infinity"; };\n  systemd.settings.Manager.DefaultTimeoutStopSec = "33s"; }\n' > /home/un/mine.nix; chown un: /home/un/mine.nix
    in_ un 'cd /etc/nixos; sudo cp ~/mine.nix .; sudo sed -i "s|imports = \[|& ./mine.nix|" configuration.nix; cat configuration.nix'; g1=$(gen); p=$(pgrep -u un -x sway)
    nswitch switch; check "un: the new service runs, the program is there, PID 1 has its new setting, and the desktop went on" "in_ un 'sudo systemctl is-active mine; hello; sudo systemctl show -P DefaultTimeoutStopUSec' | tee /var/t/n; [ \"\$(xargs < /var/t/n)\" = 'active Hello, world! 33s' ] && [ \"\$(pgrep -u un -x sway)\" = $p ]"
    check "un: the host has none of it" "! systemctl cat mine"
    echo 'with import <nixpkgs> {}; runCommand "t" {} "id > $out; ls / >> $out"' > /home/un/t.nix
    g2=$(gen); check "un: a build in the sandbox, by the daemon" "T=600 in_ un 'cat \$(nix-build --no-out-link ~/t.nix)' | tee /var/t/n; grep nixbld /var/t/n && ! grep home /var/t/n"
    in_ un 'sudo sed -i s/hello/cowsay/ /etc/nixos/mine.nix'; nswitch boot; g3=$(gen); check "un: boot changes nothing yet" "in_ un 'command -v hello && ! command -v cowsay' && [ $g3 != $g2 ]"
}
upper() { as un 'cd ~/system/nixos; podman unshare du -sh store | xargs; echo "$(ls store | grep -vc "[.]drv$") without the .drv"; echo "in both: $(comm -12 <(ls store) <(ls /var/lib/nixos/now/nix/store) | wc -l)"' | xargs; }
# noverlay: with g3 waiting for the next login. The shared store goes to the channel of today, and gets cowsay, which un has already
noverlay() {
    check "un: the store is an overlay, on the one of the host" "in_ un 'findmnt -no FSTYPE,OPTIONS /nix/store; ls /nix/store | wc -l' | cut -c1-300 | tee /var/t/n; grep -q ^overlay /var/t/n"
    echo "FACT: un: the own part: $(upper)"; p=$(pgrep -u un -x sway); sed -i 's|^  programs.sway|  environment.systemPackages = [ (import <nixpkgs> { }).cowsay ]; # test\n&|' /etc/desktop/nixos/configuration.nix
    shared "the host updates it, with un logged in: a new one, and the old one stays" "" "[ \$(ls -d $low/[0-9]* | wc -l) = 2 ]"
    check "un: the desktop goes on, and builds" "[ \"\$(pgrep -u un -x sway)\" = $p ] && T=600 in_ un 'sudo systemctl is-system-running; \$(nix-build --no-out-link \"<nixpkgs>\" -A figlet)/bin/figlet on'"; awake
}
# shared <what> <argument> <test>: run lower
shared() { local s=$SECONDS; check "$1" "/etc/desktop/desktop share nixos $2 > /var/t/lower 2>&1; r=\$?; tail -4 /var/t/lower | cut -c1-300; ls -l $low $low/users | grep -v total; [ \$r = 0 ] && $3"; echo "FACT: share nixos $2: $((SECONDS - s)) s, $(du -sh $low | cut -f1) for $(ls -d $low/[0-9]* | wc -l)"; }
# nshared: after the next login
nshared() {
    echo "FACT: un: the own part, on the new one: $(upper)"; check "un: what the host has now is no longer in the own part" "upper | tee /var/t/n; grep -q 'in both: 0' /var/t/n"
}
# nprune: un is logged out. Their three systems are of the channel of the first fill, and cowsay is only in the shared store
nprune() {
    e0=$(readlink $low/now); e0=${e0%.*}; sed -i '/# test$/d' /etc/desktop/nixos/configuration.nix
    shared "the host prunes; what un needs stays" prune "grep -x 'Not moved yet: un' /var/t/lower && ls -d $low/$e0.* && ! ls $low/now/nix/store | grep -x '[a-z0-9]*-cowsay-[0-9.]*'"
    shared "it prunes again: the one in between goes, that of un stays" prune "ls -d $low/$e0.* && [ \$(ls -d $low/[0-9]* | wc -l) = 2 ]"
    check "what un leaves outside: one empty file" "find /var /etc -xdev -uid $U ! -path '/var/home/*' -ls | tee /var/t/n; [ \$(wc -l < /var/t/n) = 1 ] && [ -z \"\$(cat $low/users/*)\" ]"
}
whole() { check "un: $1: the store is whole" "T=900 in_ un 'sudo nix-store --verify --check-contents' > /var/t/n 2>&1; r=\$?; tail -4 /var/t/n | cut -c1-300; [ \$r = 0 ]"; }
# nmoved: the login after it
nmoved() {
    check "un: this login brought home what was missing" "journalctl -b -o short-monotonic --no-pager _UID=$U | grep -E 'Moving to the new|That failed|Started nixos' | tee /var/t/n; grep -q Moving /var/t/n && ! grep -q failed /var/t/n && basename \$(as un 'readlink ~/system/nixos/shared') | grep -xF \$(readlink $low/now) && [ ! -e /home/un.host/system/nixos/part ] && [ ! -e /home/un.host/system/nixos/renew ]"
    echo "FACT: un: the own part after a prune: $(upper)"; check "un: the same system runs, with what only the old one had" "in_ un 'sudo systemctl is-system-running; command -v cowsay && ! command -v hello'"; whole "after the move"
    nswitch "switch --rollback"; check "un: a rollback to a generation of before the prune" "[ \"\$(gen)\" = $g2 ] && in_ un 'hello && ! command -v cowsay && sudo systemctl is-active mine'"
    in_ un 'sudo nix-channel --add https://channels.nixos.org/nixos-26.11 nixos; sudo nix-channel --update' 2>&1 | tail -2; nswitch switch; echo "FACT: un: the own part, rebuilt: $(upper)"
    T=600 in_ un 'sudo nix-collect-garbage -d' > /var/t/gc 2>&1; echo "FACT: un: the garbage collector ended with $?, $(grep -c BUG /var/t/gc) lines with BUG, $(tail -1 /var/t/gc), $(grep -m1 ^error /var/t/gc)"; echo "FACT: un: the own part after it: $(upper)"; whole "after the collector"
}
# hostside: all of the host's side of the home of un but the systems in it
hostside() { (cd /home/un.host; find .ssh .config -printf '%p %y %m %u %l %T@\n'; cat .ssh/authorized_keys); }
# plant: as root in their system, un puts links to the host's side of the home where something is mounted at a login
plant() {
    echo "--- links that lead out"; as un 'mkdir -m700 -p ~/.ssh; echo CANARY > ~/.ssh/authorized_keys'; hostside > /var/t/side
    printf 'set -ex\nlink() { ! mountpoint -q /$1 || umount -l /$1; rmdir /$1 || mv /$1 /$1.0; ln -s $2 /$1; }\nlink var/log/journal ../../../../.ssh\n' > /home/un/plant.sh
    [ -z "$low" ] || printf 'mkdir /tmp/r\nmount --bind / /tmp/r\nmv /tmp/r/nix/store /tmp/r/nix/store.0\nln -s ../../../.config /tmp/r/nix/store\n' >> /home/un/plant.sh
    check "un: with sudo, links to the host's side of the home are where something gets mounted" "in_ un 'sudo unshare -m bash ~/plant.sh' && ls -l /home/un.host/system/nixos/root/var/log/journal | grep ssh"
    local nix=nixos/root/nix; [ -z "$low" ] || nix=nixos/shared/nix
    check "control: a volume from the inside of their system would show it" "as un 'mkdir ~/empty; podman run --rm --network none --user 0 --userns keep-id:size=65534 --security-opt label=disable -v ~/system/nixos/root/var/log/journal:/x:ro -v ~/$nix:/nix:ro --rootfs ~/empty /nix/var/nix/profiles/system/sw/bin/cat /x/authorized_keys' | grep -x CANARY"; as un 'podman unshare rm -rf ~/empty'
}
# leads: the login after it
leads() {
    if enter un sway un-links; then
        o=$(as un 'podman inspect -f {{.State.Pid}} desktop'); check "un: nothing of the host's side is mounted in their system" "cut -d' ' -f4,5 /proc/$o/mountinfo | grep 'un\.host\|user-home\|nixos'; ! awk '{print \$4}' /proc/$o/mountinfo | grep -E '/\.(ssh|config)|^/?un\.host\$|/un\.homedir\$'"
        check "un: root in there finds nothing of it" "! T=300 in_ un 'sudo grep -rIlx --exclude-dir=proc --exclude-dir=sys --exclude-dir=store --exclude-dir=lower CANARY / 2> /dev/null' | grep . && ! in_ un 'sudo find / -xdev -name host-mark' | grep . && ! in_ un 'sudo test -e /home/un.host/system/nixos'"
        check "un: their system is well" "in_ un 'sudo systemctl is-system-running; readlink /var/log/journal'"; out un; closes un "after the links"
    else again; fi
    homectl activate un < /dev/null; check "un: the host's side of the home is as it was" "hostside | diff /var/t/side -"; homectl deactivate un
}
# nforced: root does not wait for un, who is logged out
nforced() {
    shared "the host prunes once more" prune true; shared "and does not wait for un" force "[ \$(ls -d $low/[0-9]* | wc -l) = 1 ] && grep -x 'Not moved yet: un' /var/t/lower"
    logs un; for i in $(seq 40); do ! asks un say > /dev/null || break; sleep 1; done; sleep 3; host shot un-gone
    check "un: the login says that it needs a new one" "asks un say | tee /var/t/n; grep 'no longer has' /var/t/n"; host key ret; sleep 8; greets "after the message" || again; closes un "after the message"
    homectl activate un < /dev/null; as un 'mv ~/system/nixos ~/nixos.old'; homectl deactivate un
    if enter un sway un-anew; then check "un: a new one, and the old settings are there" "in_ un 'sudo systemctl is-system-running; ! command -v cowsay' && ls /home/un.host/nixos.old/root/etc/nixos/mine.nix"; out un; closes un "at the very end"; else again; fi
}
run() {
    shots=0 rk=0 bad= I=$(cat /var/t/I); U=$(id -u un); echo "--- 3. the login screen"; greets "after a restart" || greeterwhy
    if TRIES=900 enter un sway un-1; then nfirst; awake; unsound; awake; nlocked; awake; nrebuild; [ -z "$low" ] || noverlay; out un; closes un "after logout"; away un "after logout"; greets "after logout" || greeterwhy; else bad=1; again; trials; fi
    if [ "$bad" ]; then echo "no more logins of un"; elif enter un sway un-2; then
        check "un: the next login is the generation of nixos-rebuild boot" "in_ un 'command -v cowsay && ! command -v hello && sudo systemctl is-active mine'"; if [ "$low" ]; then nshared; else nswitch "boot --rollback"; fi; out un; closes un "after the second"; greets "after the second"
        if [ "$low" ]; then away un "before the prune"; nprune; if enter un sway un-3; then nmoved; out un; closes un "after the move"
                shared "nobody needs the old one any more" "" "[ \$(ls -d $low/[0-9]* | wc -l) = 1 ] && ! grep 'Not moved' /var/t/lower"
                if enter un sway un-4; then check "un: the login after that" "in_ un 'sudo systemctl is-system-running; cowsay on; nixos-version'"; echo "FACT: un: the own part at the end: $(upper); the home: $(used un)"; plant; out un; closes un "at the end"; away un "at the end"; leads; nforced; fi; fi
        elif enter un sway un-3; then check "un: the login after a rollback is the one before" "[ \"\$(gen)\" = $g2 ] && in_ un 'command -v hello && ! command -v cowsay'"; nswitch "switch --rollback"; check "un: a rollback of the running system" "[ \"\$(gen)\" = $g1 ] && ! in_ un 'command -v hello' && ! in_ un 'sudo systemctl is-active mine'"; echo "FACT: un: the home now: $(used un)"; plant; out un; closes un "at the end"; away un "at the end"; leads; fi
    else again; fi
    [ "$low" ] || { echo "--- ua, with bootc"; if TRIES=200 enter ua sway ua-1; then installed ua $I; proof ua sway; awake; host key meta_l-ret; sleep 5; line 'cp /etc/os-release typed'; typed ua typed; check "ua: bootc status" "in_ ua 'sudo -n bootc status' | grep -F $I"; out ua; closes ua "at the end"; else greeterwhy; fi; }
    echo "--- the host"; systemctl --failed --no-legend --plain; denied 40; homed 20; df -h /var | tail -1; echo "##### all done"; sync; systemctl poweroff
}
