# Sourced by guest.sh, mode one: un with NixOS unstable, um with namiOS, on two stores of the host that have their common files once
N=/var/lib/nixos-unstable M=/var/lib/namios
row() { case $1 in un) echo 5 ;; um) echo 6 ;; esac; }
in_() { me $1 timeout ${T:-60} podman exec -u 0 -e PATH=/run/wrappers/bin:/run/current-system/sw/bin desktop sh -c 'p=$(systemctl show -P MainPID user@$1); exec nsenter -m -t $p setpriv --reuid=$1 --regid=$1 --init-groups --inh-caps=-all env XDG_RUNTIME_DIR=/run/user/$1 systemd-run --user --quiet --collect --pipe --wait bash -lc "$2"' - "$(id -u $1)" "$2"; }
dir() { [ $1 = un ] && echo nixos || echo namios; }
why() {
    echo "--- why, $1"; local c h=/home/$1.host/$(dir $1); c=$(at $1); [ "$c" = active ] || homectl activate $1 < /dev/null; systemctl start user@$(id -u $1)
    ls -la $h $h.new; findmnt | grep run/desktop; journalctl -b --no-pager -o short-monotonic _UID=$(id -u $1) | grep -vE '  [a-z0-9]{32}-|^(building|copying)' | cut -c1-300 | tail -90; as $1 'podman ps -a; podman logs desktop 2>&1 | tail -30'
    for f in $h/journal/*/; do journalctl -D $f --no-pager -o short-monotonic -b | grep -v pids.max | cut -c1-240 | tail -120; done; denied; [ "$c" = active ] || { systemctl stop user@$(id -u $1); homectl deactivate $1; }
} 2>&1
out() {
    local i; [ $1 = un ] && pkill -TERM -u un -x sway || in_ um 'export NIRI_SOCKET=$(ls $XDG_RUNTIME_DIR/niri.*.sock | head -1); niri msg action quit --skip-confirmation'
    for i in $(seq 40); do [ -n "$(sess $1)" ] || break; sleep 1; done; echo "FACT: $1: logged out after $i s"; greeter $1; [ -z "$(sess $1)" ] || { loginctl terminate-session "$(sess $1)"; again; }; closes $1 "after logout"
}
# both: what the two stores take, and what they would without the links
both() { echo "FACT: $1: nixos-unstable $(du -sh $N/now/nix/store | cut -f1), namios $(du -sh $M/now/store | cut -f1), both $(du -shc $N/now/nix/store $M/now/store | tail -1 | cut -f1); in $N $(du -sh $N | cut -f1), in all $(du -shc $N $M | tail -1 | cut -f1); most links of one file: $(find $N/now/nix/store $M/now/store -type f -printf '%n\n' | sort -n | tail -1)"; }
# share <what> <name> <how> <test>
share() { local s=$SECONDS; check "$1" "/etc/desktop/desktop share $2 $3 > /var/t/lower 2>&1; r=\$?; grep -vE '^  [a-z0-9]{32}-' /var/t/lower | tail -5 | cut -c1-300; ls -l /var/lib/$2 | grep -v total; [ \$r = 0 ] && ! grep 'more room' /var/t/lower && $4"; echo "FACT: share $2 $3: $((SECONDS - s)) s"; }
same() { check "$1: a program of both is one file" "f=\$(cd $M/now/store; for i in *-glibc-2.*[0-9]/lib/libc.so.6; do [ ! -e $N/now/nix/store/\$i ] || echo \$i; done | head -1); echo \$f; [ \$f ] && [ $M/now/store/\$f -ef $N/now/nix/store/\$f ]"; }
whole() { check "un: $1: the store is whole" "T=900 in_ un 'sudo nix-store --verify --check-contents' > /var/t/n 2>&1; r=\$?; tail -4 /var/t/n | cut -c1-300; [ \$r = 0 ]"; }
listed() { check "um: $1: all that nami knows is there" "in_ um 'cd /nami/state/db; n=0; for i in *.json; do n=\$((n + 1)); [ -e /nix/store/\${i%.json} ] || echo missing \$i; done; echo \$n known; sudo systemctl is-system-running' | tee /var/t/n; ! grep missing /var/t/n && grep known /var/t/n && grep running /var/t/n"; }
upper() { local d; d=$(dir $1); as $1 "cd ~/$d; podman unshare du -sh store | xargs; echo in both: \$(comm -12 <(ls store) <(ls shared/nix/store shared/store 2> /dev/null | sort) | wc -l)" | xargs; }
prepare() {
    sed -i 's|^set -euo pipefail|&\nexport NAMI_TEST=1|; s|^cp -a /tmp/root|touch /tmp/root/nami/state/test-computer\n&|' /etc/desktop/namios/build # not a person's computer
    rpm -q util-linux; command -v hardlink
    share "the host makes the store of NixOS unstable" nixos-unstable "" "[ -e $N/now/nix/store ]"
    share "and the one of namiOS" namios "" "[ -e $M/now/store ]"; both "the first two"; same "at first"
    check "desktop share takes no other names" "! /etc/desktop/desktop share desktop && ! /etc/desktop/desktop share nixos-x/../y && [ ! -e /var/lib/desktop/users ] && ls -d /var/lib/n*os*"
    for u in un um; do
        user $u 30G - -; local o=/home/$u.host s=home/.config/systemd/user; mkdir -p $o/$s/{session,nami-whats-new}.service.d $o/home/.local/state/nami; touch $o/home/.local/state/nami/welcomed; printf '[Unit]\nConditionPathExists=/none\n' > $o/$s/nami-whats-new.service.d/off.conf
        [ $u = um ] || printf '[Service]\nEnvironment=WLR_RENDERER=pixman\n' > $o/$s/session.service.d/vm.conf # no GPU here
        chown -R $u: $o/home; restorecon -RF $o/home; away $u "before the first login"
    done
    echo "--- restart"; touch /var/t/ready; sync; systemctl reboot; sleep 60
}
nixos() { check "un: $1: NixOS unstable, on an overlay, nothing failed" "in_ un 'nixos-version; cat /root/.nix-channels; sudo cat /root/.nix-channels; findmnt -no FSTYPE /nix/store; sudo systemctl --failed --no-legend; sudo systemctl is-system-running' | tee /var/t/n; grep -q '^27.05pre' /var/t/n && grep -qx overlay /var/t/n && grep -q channels/nixos-unstable -r /var/t/n || grep -q nixos-unstable /var/t/n; grep -qx running /var/t/n"; echo "FACT: un: the own part: $(upper un); the home: $(used un)"; }
nami() { check "um: $1: namiOS, on an overlay, nothing failed" "in_ um 'nami --version; findmnt -no FSTYPE /nix/store; sudo systemctl --failed --no-legend; systemctl --user --failed --no-legend; sudo systemctl is-system-running' | tee /var/t/n; grep -qx overlay /var/t/n && grep -qx running /var/t/n"; listed "$1"; echo "FACT: um: the own part: $(upper um); the home: $(used um)"; }
run() {
    shots=0 rk=0; greets "after a restart" || greeterwhy
    if TRIES=300 enter un sway un-1; then nixos "the first login"; check "un: /var/lib/nixos-unstable has their mark" "ls -ln $N/users | grep $(id -u un)"
        host key meta_l-ret; sleep 5; line 'cp /etc/os-release typed'; typed un typed; whole "first"
        check "un: builds" "T=600 in_ un 'sudo true; \$(nix-build --no-out-link \"<nixpkgs>\" -A figlet)/bin/figlet on'"; out un; away un "after logout"; else again; fi
    if TRIES=300 enter um niri um-1; then nami "the first login"
        # the host goes on while um is logged in: NixOS with one more program, then namiOS without the rest of before
        sed -i 's|^  programs.sway|  environment.systemPackages = [ (import <nixpkgs> { }).cowsay ];\n&|' /etc/desktop/nixos/configuration.nix; sed -i 's/^\tloupe$/&\n\tcowsay/; s/^\t\tloupe$/&\n\t\tcowsay/' /etc/desktop/namios/system.nami
        share "the host updates NixOS" nixos-unstable "" "ls -d $N/*.2 && ls $N/now/nix/store | grep cowsay"
        share "the host prunes namiOS" namios prune "grep -x 'Not moved yet: um' /var/t/lower && ls $M/now/store | grep cowsay"; both "after both"; same "after both"
        check "um: the desktop goes on" "in_ um 'sudo systemctl is-system-running; export NIRI_SOCKET=\$(ls \$XDG_RUNTIME_DIR/niri.*.sock | head -1); niri msg version'"; listed "with a new one beside"
        # un at the same time, without a screen: their NixOS, on its overlay
        homectl activate un < /dev/null; systemctl start user@$(id -u un)
        cat > /home/un.host/x <<'X'
mkdir -p $XDG_RUNTIME_DIR/nixos; /etc/desktop/desktop start nixos; . <(sed 's/=\(.*\)/="\1"/' $XDG_RUNTIME_DIR/nixos/unit)
podman run --rm --network host --log-driver none --user 0 --userns keep-id:size=65534 --cap-add all --security-opt unmask=all --security-opt label=disable $STORE --rootfs ~/system/nixos/root /bin/sh -c 'export HOME=/root PATH=/nix/var/nix/profiles/system/sw/bin NIX_CONFIG="sandbox = false"; findmnt /nix/store; nix-store --verify --check-contents; $(nix-build --no-out-link "<nixpkgs>" -I nixpkgs=/nix/var/nix/profiles/per-user/root/channels/nixos -A figlet)/bin/figlet on'
X
        chmod 755 /home/un.host/x; check "un: at the same time, on the other store: whole, and builds" "me un timeout 900 bash /home/un.host/x > /var/t/n 2>&1; r=\$?; tail -12 /var/t/n | cut -c1-200; [ \$r = 0 ]"
        listed "while un used theirs"
        systemctl stop user@$(id -u un); homectl deactivate un; out um
    else again; fi
    [ "$full" ] || { echo "##### all done"; sync; systemctl poweroff; sleep 60; }
    if enter um niri um-2; then check "um: this login moved to the new store" "journalctl -b --no-pager -o cat _UID=$(id -u um) | grep -E 'Moving to the new|That failed' | tee /var/t/n; grep -q Moving /var/t/n && ! grep -q failed /var/t/n"; nami "after the prune"; out um; else again; fi
    if enter un sway un-2; then nixos "on the second store"; check "un: their own part has nothing of the shared one" "upper un | grep 'in both: 0'"; whole "at the end"; out un; else again; fi
    share "the old ones go" namios "" "[ \$(ls -d $M/[0-9]* | wc -l) = 1 ]"; both "at the end"
    echo "--- a store is deleted: the other one stays whole"; rm -rf $M; both "without namiOS"; if enter un sway un-3; then whole "without the store of namiOS"; out un; else again; fi
    echo "--- the host"; systemctl --failed --no-legend --plain; denied 40; homed 20; df -h /var | tail -1; echo "##### all done"; sync; systemctl poweroff
}
