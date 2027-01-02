# Sourced by guest.sh: the ways from inside to the side of the host: run0 with the password dialog of GNOME, and ssh. Only prints
# polkitd: is the socket of its helper there. Its debug mode (run 9) breaks every answer: polkit-pkla-compat then prints it too
polkitd() {
    echo "--- polkit"; systemctl cat polkit-agent-helper.socket | grep -E '^(Listen|Socket)'; ls -laZ /run/polkit
    echo "HOST: enabled polkit-agent-helper.socket, a unit of Fedora's polkit: $(find /etc/systemd/system -name 'polkit-agent-helper*')"; echo "HOST: in desktop.container: $(grep polkit: /etc/containers/systemd/users/desktop.container)"
    [ -d /run/polkit ] || { echo "FACT: polkit: no /run/polkit"; sed -i /polkit:/d /etc/containers/systemd/users/desktop.container; } # a missing directory would keep the desktops from starting
    mkdir -p /etc/systemd/system/polkit.service.d; printf '[Service]\nExecStart=\nExecStart=%s --no-debug --log-level=info\n' "$(systemctl cat polkit | sed -n 's/^ExecStart=\([^ ]*\).*/\1/p' | head -1)" > /etc/systemd/system/polkit.service.d/vm.conf # only in this VM: tells who registers
    restorecon -R /etc/systemd/system/polkit.service.d; systemctl daemon-reload; systemctl restart polkit; systemctl is-active polkit
    echo "HOST: authselect with-group-merging: $(grep ^group: /etc/nsswitch.conf)"
}
# r0 <user> <name> <command> <file on the host>: typed in the terminal that is open; the password follows if something asks. P: the program that waits.
# Leaves seen: did it wait, and p: how often the host's helper ran
r0() {
    local w=no h= i= k P=${P:-run0}; printf "%s\n" "$3" > /home/$1/$2.cmd
    printf "if command -v script > /dev/null; then script -qec \"sh %s.cmd\" %s.tty; else sh %s.cmd; fi; echo \"exit \$?\" > ~/%s.exit\n" $2 $2 $2 $2 > /home/$1/$2; chown $1: /home/$1/$2 /home/$1/$2.cmd
    echo "--- run0, $1, $2: $3"; ready $1; t3=$(date "+%F %T"); line "sh $2"; sleep 6; host shot $1-run0-$2
    if pgrep -u $1 -x $P > /dev/null; then w=yes; h=$(pgrep -u $1 -x $P | head -1); i=$(sed -n "s/^NSpid://p" /proc/$h/status | xargs); host type ${pw:-pass1}; host key ret; for k in $(seq 30); do pgrep -u $1 -x $P > /dev/null || break; sleep 1; done; host shot $1-run0-$2-then; fi
    if pgrep -u $1 -ax $P; then w="yes, and still after one"; host key esc; sleep 3; pgrep -u $1 -x $P > /dev/null && { host shot $1-run0-$2-esc; host key ctrl-c; pkill -u $1 -x $P; sleep 2; }; fi
    journalctl -b --no-pager -o short-monotonic --since "$t3" > /var/t/j; p=$(grep -c 'Starting polkit-agent-helper@' /var/t/j)
    seen=$w
    echo "FACT: run0, $1, $2: waited for a password: $w; $(cat /home/$1/$2.exit 2>/dev/null || echo 'no exit code'); the host's helper ran $p times; on the host: $(head -c 600 "$4" 2>/dev/null | tr '\n' ';' | grep . || echo nothing)"
    echo "FACT: run0, $1, $2: the terminal: $(tr -d "\r" < /home/$1/$2.tty 2>/dev/null | sed "s/\x1b\[[0-9;]*m//g" | grep -avE "^Script |^$" | tr "\n" ";" | cut -c1-600 | grep . || echo "not recorded, or empty")"
    [ -z "$h" ] || echo "FACT: run0, $1, $2: run0 is PID $i, first outside, then inside; polkitd registered agents for: $(grep -o " Registered Authentication Agent for [a-z-]*:[0-9:]*" /var/t/j | cut -d" " -f6 | xargs)"
    grep -iE 'polkit|run0|run-[pu]|pam_|homed|avc: ' /var/t/j | grep -vE 'podman\[|audit(d|\[|\()' | cut -c1-260 | tail -30
}
# hostroot <user>: a terminal is open
hostroot() {
    echo "--- host root from inside: $1"; id $1; getent group wheel
    echo "FACT: run0, $1: agents that polkit knows: $(journalctl -b -o cat -u polkit | grep 'egistered Authentication Agent' | grep -v pkttyagent | tail -3 | cut -c1-200 | tr '\n' ';' | grep . || echo none)"
    journalctl -b -o cat _UID=$(id -u $1) | grep -iE 'polkit|AuthenticationAgent' | sort | uniq -c | cut -c1-250 | head
    local f=/var/t/by-run0-$1 no="--allow-interactive-authorization=no" b=org.freedesktop.systemd1; local w="call $b /${b//./\/} $b.Manager" t; t=$(date '+%F %T')
    r0 $1 nowheel "run0 sh -c 'id -u > $f-nowheel'" $f-nowheel; check "$1: not in wheel, run0 is refused" "[ '$seen' = yes ] && [ ! -e $f-nowheel ]"; awake
    homectl update $1 --member-of=wheel < /dev/null; echo "HOST: homectl update $1 --member-of=wheel: $(id -nG $1); $(getent group wheel)"
    r0 $1 wheel "run0 sh -c 'id -u > $f'" $f; check "$1: in wheel, run0 is root of the host after one password" "echo 'waited: $seen; the helper ran $p times'; [ '$seen' = yes ] && [ '$p' -ge 1 ] && grep -qx 0 $f"
    # The point: nothing rides on that password
    check "$1: right after it, no program gets another unit without a password" "! in_ $1 'run0 --no-ask-password sh -c \"id -u > $f-free\"'; ! in_ $1 'systemd-run --system --no-ask-password touch $f-free'; ! in_ $1 'busctl --system $no $w StartTransientUnit \"ssa(sv)a(sa(sv))\" free-$1.service fail 1 ExecStart \"a(sasb)\" 1 /usr/bin/touch 2 touch $f-free false 0'; sleep 2; [ ! -e $f-free ]"
    r0 $1 again "run0 sh -c 'id -u > $f-again'" $f-again; check "$1: a second run0 right after asks again" "echo 'waited: $seen; the helper ran $p times'; [ '$seen' = yes ] && [ '$p' -ge 1 ] && grep -qx 0 $f-again"; awake
    P=systemd-run r0 $1 other "systemd-run --system --wait sh -c 'id -u > $f-other'" $f-other; check "$1: another program is asked too" "echo 'waited: $seen; the helper ran $p times'; [ '$seen' = yes ] && [ '$p' -ge 1 ] && grep -qx 0 $f-other"
    manages $1
    check "$1: polkit remembered no password for units of the host" "! journalctl -b -o cat -u polkit --since '$t' | grep -E 'TEMPORARY.*systemd1\\.' && journalctl -b -o cat -u polkit --since '$t' | grep -c 'ONE-SHOT.*systemd1\\.manage-units'"
    dialog $1
}
# manages <user>: in wheel, but only new units are within reach
manages() {
    local u=/run/systemd/system/vm-mine.service b=org.freedesktop.systemd1 c n=0; printf '[Service]\nExecStart=/usr/bin/sleep infinity\n' > $u; restorecon $u; systemctl daemon-reload; systemctl start vm-mine
    for c in "systemctl --system stop vm-mine" "systemctl --system restart vm-mine" "systemctl --system kill vm-mine" "systemctl --system daemon-reload" "systemctl --system set-environment VM=1" "systemctl --system list-units" "busctl --system call $b /${b//./\/} $b.Manager StopUnit ss vm-mine.service replace" "busctl --system call $b /${b//./\/} $b.Manager MaskUnitFiles asbb 1 vm-mine.service true false" "busctl --system call $b /${b//./\/}/unit/vm_2dmine_2eservice $b.Unit Stop s replace"; do
        ! in_ $1 "timeout 20 $c" > /var/t/m 2>&1 || { echo "inside, this works: $c"; n=1; }; ! in_ $1 "timeout 20 sudo -n $c" >> /var/t/m 2>&1 || { echo "inside, with sudo, this works: $c"; n=1; }; echo "$c: $(cut -c1-150 /var/t/m | xargs -d '\n')"
    done
    check "$1: cannot stop, restart, kill or mask a unit of the host, nor list them" "[ $n = 0 ] && systemctl is-active vm-mine && ! systemctl show-environment | grep VM=1"
    systemctl stop vm-mine; in_ $1 'timeout 20 systemctl --system start vm-mine'; check "$1: nor start one" "! systemctl is-active vm-mine"; rm -f $u; systemctl daemon-reload
}
# remembers: which actions within reach of the desktops keep a password for 5 minutes, by the defaults of the host
remembers() {
    pkaction --verbose | awk '/^[a-zA-Z].*:$/ {a = substr($1, 1, length($1) - 1)} /implicit active:.*_keep/ {print a, $3}' | grep -E '^org\.(freedesktop\.(login1|home1|NetworkManager|UDisks2|udisks2|upower|UPower)|bluez|gnome|blueman)' > /var/t/keep
    echo "FACT: polkit remembers the password for 5 minutes for $(grep -c . /var/t/keep) actions within reach: $(sed 's/^org\.//' /var/t/keep | xargs)"
    echo "FACT: actions that stand for units of the host too: $(pkaction --verbose | awk '/^[a-zA-Z].*:$/ {a = $1} /policykit.imply/ && /systemd1/ {print a, $0}' | xargs)"; ls -l /etc/polkit-1/rules.d /usr/share/polkit-1/rules.d
}
# stage <user> <name>: the script of door has come that far
stage() { for i in $(seq 25); do grep -qx $2 /home/$1.host/stage 2>/dev/null && return; sleep 1; done; echo "never came to $2"; return 1; }
# door <user>: ssh to the host from the terminal that is open, and root there; the user is in wheel since hostroot
door() {
    local o=/home/$1.host; echo "--- ssh to the host from inside: $1"; echo "FACT: ssh, $1: the client in the image: $(in_ $1 'command -v ssh' || echo missing)"
    cat > $o/door <<'E'
{ id; grep ^ID= /etc/os-release; echo "HOME=$HOME, in $PWD, session $XDG_SESSION_ID"; ls -d ~/host-mark ~/home; cd /home/$USER && echo "in /home/$USER, which is $(pwd -P): $(ls | xargs)"; podman images; systemctl --user is-active desktop; } > ~/door.out 2>&1
echo run0 >> ~/stage
run0 sh -c 'echo "$(id -u) $(grep ^ID= /etc/os-release) $(pwd)" > /var/t/door.run0'; echo "exit $?" > ~/door.run0
run0 --no-ask-password true; echo "exit $?" > ~/door.again
echo sudo >> ~/stage
sudo sh -c 'echo "$(id -u) $(grep ^ID= /etc/os-release) $(pwd)" > /var/t/door.sudo'; echo "exit $?" > ~/door.sudo
echo done >> ~/stage
E
    printf '%s\n' "ssh -t -o StrictHostKeyChecking=accept-new localhost 'bash ~/door'" 'echo "exit $?" > ~/ssh.exit' > /home/$1/s; chown $1: $o/door /home/$1/s
    echo nothing > /var/t/door.run0; echo nothing > /var/t/door.sudo
    ready $1; t3=$(date '+%F %T'); line "sh s"; sleep 5; host shot $1-ssh; host type pass1; host key ret
    if stage $1 run0; then
        echo "FACT: ssh, $1: a shell on the host, with the password that homed knows"; cat $o/door.out
        sleep 3; host shot $1-ssh-run0; host type pass1; host key ret; stage $1 sudo || { host key ctrl-c; sleep 3; }
        sleep 3; host shot $1-ssh-sudo; host type pass1; host key ret; stage $1 done || { host key ctrl-c; sleep 3; }
    else echo "FACT: ssh, $1: no shell on the host"; fi
    host shot $1-ssh-end; if pgrep -u $1 -x ssh > /dev/null; then host key ctrl-c; sleep 2; pkill -u $1 -x ssh; fi
    echo "FACT: ssh, $1: run0 there: $(cat $o/door.run0 /var/t/door.run0 | xargs); a second one right after, without a password: $(cat $o/door.again); sudo there: $(cat $o/door.sudo /var/t/door.sudo | xargs); ssh itself: $(cat /home/$1/ssh.exit)"
    journalctl -b --no-pager -o short-monotonic --since "$t3" | grep -iE 'sshd|polkit|sudo|run0|pam_|avc: ' | grep -vE 'podman\[|audit(d|\[|\()' | cut -c1-240 | tail -40
    homectl update $1 --member-of= < /dev/null; echo "wheel after it: $(getent group wheel)"
}
# agentlib: can an agent in the sway image use the helper of the host: only if its library knows the socket
agentlib() { echo "FACT: run0, sway: the library of agents knows the socket of the helper: $(in_ ua "grep -c agent-helper.socket /usr/lib64/libpolkit-agent-1.so.0") (0: no agent there can work); $(in_ ua "pgrep -af policykit" | xargs)"; }
