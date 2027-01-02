# Sourced by guest.sh: run 15, root of the host with a key that reaches only sudo's prompt, user/hostsudo.sh
# sshlocal: sshd only for this machine
sshlocal() {
    echo "--- sshd only for this machine"; ss -ltnp | grep sshd; sshd -T | grep -iE '^(acceptenv|authorizedkeys|strictmodes|permituserenv|passwordauth|disableforw)'; grep -rn userdbctl /etc/ssh/sshd_config.d /usr/lib/systemd/sshd_config.d /etc/ssh/sshd_config
    printf 'ListenAddress 127.0.0.1\nListenAddress ::1\n' > /etc/ssh/sshd_config.d/local.conf; chmod 600 /etc/ssh/sshd_config.d/local.conf; restorecon /etc/ssh/sshd_config.d/local.conf; sshd -t && systemctl restart sshd; sleep 2; echo "HOST: /etc/ssh/sshd_config.d/local.conf"
    check "sshd listens on 127.0.0.1 and ::1 only" "ss -ltnp | grep sshd | awk '{print \$4}' | LC_ALL=C sort | tee /var/t/ss; [ \"\$(xargs < /var/t/ss)\" = '127.0.0.1:22 [::1]:22' ]"
    local a; a=$(ip -4 -o addr show scope global | awk '{print $4}' | cut -d/ -f1 | head -1); echo "FACT: sshd, at $a: $(timeout 5 bash -c "exec 3<>/dev/tcp/$a/22" 2>&1 | grep -o 'Connection refused' || echo open)"
}
keyasks() { pgrep -f '^/usr/bin/sudo -k -- /bin/sh' > /dev/null; } # on the host: sudo runs, for the key
# hs <user> <name> <password>: typed in the terminal that is open
hs() {
    local w=no m=no f=/var/t/hs-$1-$2; ready $1; t3=$(date '+%F %T'); echo "--- hostsudo, $1, $2"; line "hostsudo bash /home/$1/mark $f"; sleep 5; host shot $1-hs-$2; [ ! -e $f ] || echo "FACT: hostsudo, $1, $2: ran BEFORE a password"
    if keyasks; then w=yes; host type $3; host key ret; sleep 6; host shot $1-hs-$2-then; if keyasks; then m=yes; fi; fi
    for i in 1 2 3 4 5 6 7 8; do pgrep -u $1 -x ssh > /dev/null || break; host key ctrl-c; sleep 4; done # PAM takes its time after a wrong one
    echo "FACT: hostsudo, $1, $2: sudo asked: $w; asked again after one password: $m; on the host: $(tr '\n' ';' < $f 2>/dev/null | grep . || echo nothing)"
    journalctl -b --no-pager -o short-monotonic --since "$t3" | grep -iE 'sshd|sudo|pam_|avc: ' | grep -vE 'podman\[|audit(d|\[|\()' | cut -c1-240 | tail -20
}
# root_by <user> <name>: did that become root of the host
root_by() { [ "$(sed -n 1p /var/t/hs-$1-$2 2>/dev/null)" = 0 ] && grep -qx ID=fedora /var/t/hs-$1-$2; }
# hskey <user>: a terminal is open. The key, made as a user would
hskey() {
    local o=/home/$1.host; echo "--- the key: $1"; cp $d/user/hostsudo.sh $d/attack.sh /home/$1/; printf 'exec > $1\nid -u; grep ^ID= /etc/os-release; pwd; echo "HOME=$HOME"; tty\n' > /home/$1/mark; chown $1: /home/$1/{hostsudo.sh,attack.sh,mark}
    ready $1; t3=$(date '+%F %T'); line 'bash hostsudo.sh'; sleep 5; host shot $1-key; host type pass1; host key ret; sleep 6; host shot $1-key-then; line '. .bashrc'
    ls -laZ $o/.ssh; ls -la /home/$1/.ssh; cut -c1-200 $o/.ssh/authorized_keys; matchpathcon $o/.ssh/authorized_keys
    check "$1: the key is on the host's side, bound to sudo, and that file cannot be seen from inside" "grep -q '^restrict,pty,.*sudo -k -- ' $o/.ssh/authorized_keys && ! in_ $1 'ls ~/.ssh/authorized_keys'"
    in_ $1 'ssh -o BatchMode=yes -T host true' > /var/t/key 2>&1; echo "FACT: hostsudo, $1: the key alone, without a terminal: $(xargs < /var/t/key)"
    journalctl -b --no-pager -o short-monotonic --since "$t3" | grep -iE 'sshd|pam_|userdbctl|avc: ' | grep -vE 'podman\[|audit(d|\[|\()' | cut -c1-240 | tail -20
}
# attacks <user>: in wheel, so that only the password is missing
attacks() {
    echo "--- what else the key can do: $1"; me $1 timeout 400 podman exec -u $(id -u $1):$(id -g $1) desktop bash -c "cd; USER=$1 bash ~/attack.sh" | tee /var/t/attack
    check "$1: with the key and no password, nothing ran on the host, no forwarding" "find /var/tmp -maxdepth 1 -name 'by-key*' | tee /var/t/marks; [ ! -s /var/t/marks ] && [ \$(wc -l < /var/t/attack) -gt 20 ] && ! grep -aE 'got .*(SSH-|OK|REJECTED|DATA)|^forward-stdio: SSH|^forward-remote.*exit 124' /var/t/attack"
    echo "FACT: attacks, $1: ended at sudo without a password: $(grep -acE 'sudo: a (terminal|password) is required' /var/t/attack) of $(grep -ac ' exit ' /var/t/attack), the others as printed above"
}
# el <user>: the client of EL 10, in a container with the network and the .ssh of the desktop; not typed but piped to a terminal of ssh
el() {
    local p f
    for p in wrong1 pass1; do
        f=/var/t/hs-$1-el-$p; printf '{ sleep 5; echo %s; sleep 6; printf "\\003"; sleep 1; } | podman run --rm -i --userns keep-id --network host --security-opt label=disable --passwd-entry "%s:*:$(id -u):$(id -g)::/home/%s:/bin/bash" -v ~/home/.ssh:/home/%s/.ssh:ro el sh -c "grep PRETTY /etc/os-release; ssh -V; ssh -tt host bash /home/%s/mark %s"\n' $p $1 $1 $1 $1 $f > /home/$1.host/el-$p
        as $1 "timeout 90 bash ~/el-$p" 2>&1 | tr -d '\r'
    done
    check "$1: the client of EL 10 comes to root of the host by sudo's prompt, not with a wrong password" "cat /var/t/hs-$1-el-pass1; root_by $1 el-pass1 && [ ! -e /var/t/hs-$1-el-wrong1 ]"
}
# keyed <user> [short]: everything about the key; the user is in no group before and after
keyed() {
    hskey $1; echo "wheel: $(getent group wheel)"
    [ "$2" ] || { hs $1 no pass1; check "$1: hostsudo is refused outside wheel" "[ ! -e /var/t/hs-$1-no ]"; }
    homectl update $1 --member-of=wheel < /dev/null; echo "wheel: $(getent group wheel)"
    [ "$2" ] || { hs $1 wrong wrong1; check "$1: hostsudo is refused with a wrong password" "[ ! -e /var/t/hs-$1-wrong ]"; }
    hs $1 yes pass1; check "$1: hostsudo is root of the host, after one password" "cat /var/t/hs-$1-yes; root_by $1 yes"
    if [ ! "$2" ]; then
        hs $1 again pass1; sudo -l -U $1 | tail -3; ls -l /run/sudo/ts
        echo "--- hostsudo without a command"; ready $1; line hostsudo; sleep 5; host type pass1; host key ret; sleep 4; line 'cp /proc/self/status /var/t/hs-shell'; sleep 2; host shot $1-hs-shell; line exit; sleep 2; echo "FACT: hostsudo, $1, no command: a shell with $(grep ^Uid /var/t/hs-shell | xargs || echo nothing)"
        el $1; attacks $1
    fi
    homectl update $1 --member-of= < /dev/null; echo "wheel after it: $(getent group wheel)"
}
elimg() { mkdir -p /home/$1.host/el; cp $d/el/Containerfile /home/$1.host/el/; chown -R $1: /home/$1.host/el; for i in 1 2 3; do as $1 'podman build -t el ~/el' > /var/t/el.$1 2>&1 && break; sleep 15; done; }
