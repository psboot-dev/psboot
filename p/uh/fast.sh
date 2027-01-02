# Sourced by guest.sh: the login screen in a container, and the order of the tests. fast: ua with sway only. full: also ub with GNOME, and the ways to the host
greeterimage() {
    check "the login screen has its image, and no RPM of it is on the host" "du -sh /var/lib/desktop/base && ! command -v greetd cage desktop-greeter"
    podman run --rm --network none --rootfs /var/lib/desktop/base:O sh -c 'rpm -q greetd gtk4 wlr-randr cage systemd; cat /etc/pam.d/greetd /etc/pam.d/greetd-greeter; grep -c systemd_home /etc/pam.d/system-auth; grep ^passwd: /etc/nsswitch.conf; getent passwd games'
    echo "FACT: games on the host: $(getent passwd games); /etc/localtime: $(readlink /etc/localtime || echo missing)"
}
# greetervm: only for this VM, as the lines for the RPMs do it: draw without a GPU, speak to the journal
greetervm() {
    mkdir -p /etc/containers/systemd/greetd.container.d; sed 's|^command = "cage|command = "systemd-cat -t greeter cage|' $d/repo/containers/base/greetd.toml > /var/t/config.toml; grep ^command /var/t/config.toml
    printf '[Container]\nVolume=/etc/profile.d/vm.sh:/etc/profile.d/vm.sh:ro\nVolume=/var/t/config.toml:/etc/greetd/config.toml:ro\n' > /etc/containers/systemd/greetd.container.d/vm.conf
    restorecon -R /etc/containers; systemctl daemon-reload; systemctl cat greetd | grep -E '^(ExecStart|After|Conflicts)='
}
greeterwhy() { # everything about the login screen
    echo "--- why, the login screen; the active console: $(cat /sys/class/tty/tty0/active)"; systemctl status --no-pager -l greetd | head -30 | cut -c1-250; systemctl list-jobs --no-pager | head; echo "uptime $(cut -d" " -f1 /proc/uptime)"; systemctl list-dependencies --no-pager graphical.target 2>/dev/null | grep -iE "greet|display" ; journalctl -b --no-pager -o short-monotonic -u rpm-sysext-units -u rpm-sysext-select -u systemd-sysext 2>/dev/null | cut -c1-220 | tail -25; journalctl -b --no-pager -o short-monotonic -u greetd | cut -c1-250 | tail -50; login 60
    if [ -z "$rpms" ]; then podman ps -a; podman logs greetd 2>&1 | tail -20; podman exec greetd sh -c 'grep -E " (/dev|/run)" /proc/self/mountinfo | cut -d" " -f4-8; ls -l /dev/tty1 /dev/dri /dev/input /run/user; getent passwd ua games'; fi
    loginctl list-sessions --no-pager; loginctl seat-status seat0 --no-pager | head -40; for i in $(loginctl list-sessions --no-legend | awk '{print $1}'); do loginctl session-status $i --no-pager | head -25; done
    ps -eo user:8,pid,ppid,tty,context:60,cgroup:80,args | grep -E 'greetd|desktop-greeter|cage|conmon' | grep -v grep | cut -c1-280; ls -lZ /dev/tty1; ls -la /run/user
    echo "logind, PAM, homed, SELinux"; journalctl -b --no-pager -o short-monotonic | grep -iE 'systemd-logind|pam_|homed|user@12|user-runtime|getty|avc: ' | grep -v 'audit\[' | cut -c1-240 | tail -60
    coredumpctl info --no-pager 2>&1 | grep -v 'Module ' | cut -c1-200 | head -40; host shot why$((++shots))
}
# greets <when>: it is there
greets() {
    for i in $(seq 30); do ! greeting > /dev/null || break; sleep 2; done; sleep 5
    check "$1: the login screen is there, as a session of class greeter on seat0" "greeting; s=\$(loginctl show-seat seat0 -P ActiveSession); loginctl show-session \$s -p Class -p Name -p Type -p Active -p Scope | xargs | tee /var/t/greeter; greeting && grep -q Class=greeter /var/t/greeter && grep -q Active=yes /var/t/greeter"
    greeting > /dev/null
}
prepare() {
    swayimage; user ua 14G sway $R:latest; o=/home/ua.host
    [ ! "$full" ] || { fresh uc; user ub 20G gnome; { elimg ua; elimg ub; ckpull; } & }
    images > /var/t/images.log 2>&1 & for i in $(seq 150); do [ "$(jobs -r | wc -l)" != 0 ] || break; [ $((i % 6)) != 0 ] || echo "still copying: $(tail -c 100 /var/t/images.log | tr '\r\n' '  ')"; sleep 10; done
    grep -vE 'Copying|reconnecting' /var/t/images.log | tail -40 | cut -c1-1500; check "the registry has v1, which is latest, and v2; ua has no system yet" "dig v1 && dig v2 && [ \$(dig latest) = \$(dig v1) ] && [ \$(dig v2) != \$(dig v1) ] && [ ! -e $o/sysroot ]"
    if [ "$full" ]; then
        for u in ua ub; do as $u 'podman image exists el' || { echo "FAIL: $u: the image of EL 10"; tail -3 /var/t/el.$u; }; done
        check "ub: the quadlet of root is a unit of the user" "as ub 'systemctl --user show desktop.service -p SourcePath -p LoadState; [ ! -e ~/.config/containers ]'"; gdmc ub; away ub "before the first login"
    fi
    [ $mode != under ] || shares
    df -h /var | tail -1; denied; semodule -l | grep desktop; semodule -DB; echo "--- restart, as after an installation"; touch /var/t/ready; sync; systemctl reboot; sleep 60
}
# ck1 <password>: log in to ua's cockpit, from inside ua's system; prints the code
ck1() { in_ ua "curl -sk -m 40 -o /dev/null -w %{http_code} -u ua:$1 http://127.0.0.1:9090/cockpit/login"; }
ckunit() {
    echo "--- cockpit"; check "cockpit runs, on 127.0.0.1 only" "systemctl is-active cockpit; ss -Hltnp 'sport = :9090' | tee /var/t/ss; [ \"\$(awk '{print \$4}' /var/t/ss)\" = 127.0.0.1:9090 ]" || { systemctl status --no-pager -l cockpit; podman logs cockpit; }
    ps -eo context:60,args | grep '[c]ockpit-ws'
    check "ua: cockpit refuses a wrong password" "ck1 wrong1 | tee /var/t/code; [ \"\$(cat /var/t/code)\" = 401 ]"
    check "ua: cockpit takes the right one, and is ua on the host" "ck1 pass1 | tee /var/t/code; [ \"\$(cat /var/t/code)\" = 200 ] && sleep 4 && pgrep -u ua -af '^python3 -ic # cockpit-bridge\$'"
    check "cockpit stops at once, and starts again" "a=\$SECONDS; systemctl restart cockpit; [ \$((SECONDS - a)) -lt 6 ] && sleep 2 && systemctl is-active cockpit && [ -z \"\$(systemctl --failed --no-legend)\" ]"
}
# closes <user> <when>: by itself, nothing is stopped by hand
closes() {
    local U; U=$(id -u $1)
    for i in $(seq 80); do [ "$(at $1)" != inactive ] || break; sleep 2; done
    check "$1, $2: the home closes by itself" "at $1; [ \"\$(at $1)\" = inactive ] && [ ! -e /run/user/$U ] && ! for p in \$(pgrep -u $1); do grep -qxF \"\$(cat /proc/self/cgroup)\" /proc/\$p/cgroup || tr '\\0' ' ' < /proc/\$p/cmdline; done | grep ."; echo "FACT: $1, $2: that took about $((i * 2)) s"; echo "FACT: the file of $1: $(stat -c %s /home/$1.home), on disk $(($(stat -c %b /home/$1.home) * 512)); $(systemctl show -p Environment systemd-homed); $(journalctl -b --no-pager | grep -ci "does not shrink") times not shrunk"
    [ "$(at $1)" = inactive ] || { homed; loginctl list-sessions --no-legend; ps -u $1 -o pid,cgroup:90,args | head -20; fuser -vm /home/$1.host 2>&1 | head; grep -l "/home/$1.host" /proc/[0-9]*/mountinfo 2>/dev/null | head; }
}
run() {
    shots=0 rk=0; U=$(id -u ua); echo "--- 3. the login screen, after a restart"; systemctl is-active greetd graphical.target | xargs; sed -n 1,3p /proc/uptime
    greets "after a restart" || { greeterwhy; systemctl restart greetd; greets "started again"; }; host shot login; login 30
    if [ -z "$rpms" ]; then
        ps -eo user:8,pid,context:60,cgroup:80,args | grep -E ' (greetd|desktop-greeter|cage)' | grep -v grep | cut -c1-240
        check "the homes are not mounted in the container of the login screen" "! podman exec greetd grep -E 'user-home|/home' /proc/self/mountinfo"; fi
    [ ! "$full" ] || { for i in $(seq 30); do ! busctl status org.gnome.DisplayManager > /dev/null 2>&1 || break; sleep 2; done; check "GDM runs again after the restart" "systemctl is-active gdm && busctl status org.gnome.DisplayManager | grep ^Comm"; }
    if TRIES=200 enter ua sway ua-1; then
        check "ua: logging in opened the home" "findmnt -no SOURCE,FSTYPE -M $(realpath /home/ua.host); [ \"\$(at ua)\" = active ]"
        loginctl session-status "$(sess ua)" --no-pager | head -20
        installed ua $R:latest; proof ua sway; awake; host key meta_l-ret; sleep 5; line 'cp /etc/os-release typed'; typed ua typed; plug ua
        echo "another console and back"; console ua; line exit; host key ctrl-alt-f1; sleep 5; hint ua; line 'cp /etc/os-release typed2'; typed ua typed2
        awake; ckunit; awake; locked ua; awake; facts ua; rights ua; flat ua io.mpv.Mpv
        [ ! "$full" ] || { reach ua ub; awake; agentlib; remembers; hostroot ua; sshlocal; door ua; keyed ua; }
        deskavc; awake; first ua; out ua; closes ua "after logout"; away ua "after logout"; greets "after logout" || greeterwhy
    else greeterwhy; as ua 'systemctl --user stop desktop.service'; loginctl terminate-user ua; again; fi
    next ua
    echo "--- a wrong password at the login screen"; logs ua '' wrong1; sleep 8; host shot wrong; check "a wrong password opens nothing" "[ -z \"\$(sess ua)\" ] && [ \"\$(at ua)\" = inactive ]"
    systemctl restart greetd; greets "greetd restarted" || greeterwhy
    [ ! "$full" ] || gnome ub ua
    df -h /var | tail -1; echo "--- 6. the host"; echo "failed units"; systemctl --failed --no-legend --plain; denied 40; login 60; homed 40; [ -z "$rpms" ] || rpm-sysext status | head -20
    [ $mode != under ] || under
    echo "--- 7. power off from inside"
    if enter ua sway ua-4; then check "ua: the image of the switch runs" "ver ua 2 && is ua booted v2 && [ \"\$(f booted image)\" = $R:v2 ]"
        check "/etc and /var survive all of that" "in_ ua 'cat /etc/mine /var/mine' | grep -c ua | grep -x 2"; [ ! "$full" ] || cockpit; echo "##### all done"; sync
        trap 'echo "FACT: ua, inside: systemctl poweroff powers the machine off"; exit' TERM; in_ ua 'systemctl --no-ask-password poweroff'; sleep 60 & wait $!
        trap - TERM; echo "FACT: ua, inside: systemctl poweroff does nothing"
    else greeterwhy; fi
    echo "##### all done"; sync; systemctl poweroff
}
# reach <user> <the other one>: what the container sees and may do
reach() {
    in_ $1 "sh ~/probe.sh $1 $2" | cut -c1-900
    bus $1
    check "$1: nothing of the host's home is in there" "! T=300 in_ $1 'sudo -n find / \\( -path /proc -o -path /run/proc \\) -prune -o -name host-mark -print 2> /dev/null' | grep . && [ -e /home/$1.host/host-mark ]"
    check "$1: its systemd --user is not the host's" "in_ $1 'systemctl --user --no-legend --plain list-units session.service; busctl --user --no-legend list | wc -l' && ! in_ $1 'systemctl --user cat desktop.service' && ! in_ $1 'ls /run/host-bus'"
    check "$1: the control files are root's" "ls -l /etc/containers/systemd/users/desktop.container; ! as $1 'test -w /etc/containers/systemd/users/desktop.container' && ! in_ $1 'cat /etc/containers/systemd/users/desktop.container'"
}
# gnome <user> <the other one>: the default image of the base, with GNOME
gnome() {
    echo "--- 5. $1, GNOME"
    if TRIES=250 enter $1 gnome-shell $1-1; then
        sleep 15; host key esc # closes the welcome of GNOME, as "Skip" does
        installed $1 "$(want ub)"; proof $1 gnome-shell; host shot $1-desktop
        started $1; host shot $1-terminal; ready $1; line 'cp /etc/os-release typed'; typed $1 typed; awake
        plug $1; facts $1; flat $1; awake; reach $1 $2; awake; stock $1; awake; gdmlocked $1; busylock $1; awake; hostroot $1; door $1; keyed $1 short
        check "$1: the inner systemd can limit its units" "in_ $1 'cat /sys/fs/cgroup\$(systemctl --user show -P ControlGroup)/cgroup.subtree_control' | tee /var/t/ctl; grep -q pids /var/t/ctl"
        T=300 in_ $1 'podman info --format "{{.Store.GraphRoot}} {{.Store.GraphDriverName}}"; podman run --rm quay.io/fedora/fedora:45 sh -c "getent hosts quay.io; echo works"' > /var/t/inner 2>&1; check "$1: podman inside runs a container with a network" "tail -c 600 /var/t/inner; grep -qx works /var/t/inner && grep -q quay.io /var/t/inner"; check "podman inside leaves the desktop outside alone" "as $1 'podman ps -a' | grep ' desktop$'"
        check "$1 cannot read $2's closed home" "! in_ $1 'ls /home/$2' && ! as $1 'ls /home/$2.host/home'"
        check "/etc/mine of $1 says $1, of the host nothing" "in_ $1 'cat /etc/mine' | grep -x $1 && [ ! -e /etc/mine ] && [ ! -e /var/mine ]"
        check "$1: GNOME Software leaves the rpm-ostree of the host alone" "pgrep -u $1 -a gnome-software; ! journalctl -b -o cat --since '$t0' -u polkit -u rpm-ostreed | grep -iE 'rpm-?ostree'"
        quit $1; closes $1 "after logout"; away $1 "after logout"
        if enter $1 gnome-shell $1-2; then check "$1, second login: /etc and /var as left" "in_ $1 'cat /etc/mine /var/mine' | grep -c $1 | grep -x 2; in_ $1 'sudo -n id -u' | grep -x 0"; st $1; quit $1; fi
    else as $1 'systemctl --user stop desktop.service'; [ -z "$(sess $1)" ] || loginctl terminate-session "$(sess $1)"; again; fi
    closes $1 "at the end"
}
# fresh <user>: added by homed-user.sh and nothing else. What the first login does for the home, without the system
fresh() {
    /etc/desktop/desktop user $1 $(store 1G) --enforce-password-policy=no < /dev/null; homectl activate $1 < /dev/null; systemctl start user@$(id -u $1)
    as $1 "/etc/desktop/desktop install nowhere/x; ls -la systems system"
    check "$1: a new user gets a home for the desktop" "ls -laZ /home/$1/; [ -f /home/$1/.bashrc ] && [ \$(stat -c %U /home/$1/ /home/$1/.bashrc | sort -u) = $1 ]"
    systemctl stop user@$(id -u $1); homectl deactivate $1; homectl remove $1; unlink /home/$1
}
# started <user>: a terminal, as a person starts it: typed into the overview that a login shows. A window that opens by itself under the overview looks active when that closes, but gets no keys (GNOME Shell 51: runs 24 to 26, and without any container)
started() {
    WAIT=5 host type terminal; WAIT=15 host key ret; check "$1: a terminal starts from the search of GNOME" "pgrep -u $1 -ax ptyxis"
    over $1; pgrep -u $1 -x ptyxis > /dev/null || { in_ $1 'systemd-run --user --quiet $(command -v ptyxis kgx gnome-terminal | head -1)'; sleep 12; }
}
# over <user>: leave the overview of GNOME
over() { local s="org.gnome.Shell /org/gnome/Shell org.gnome.Shell OverviewActive"; in_ $1 "busctl --user set-property $s b false"; sleep 2; check "$1: GNOME shows the desktop, not the overview" "in_ $1 'busctl --user get-property $s' | tee /var/t/ov; grep -qx 'b false' /var/t/ov"; }
quit() { in_ $1 'gnome-session-quit --logout --no-prompt --force'; sleep 15; greeter $1; [ -z "$(sess $1)" ] || { loginctl terminate-session "$(sess $1)"; again; }; } # log out of GNOME
