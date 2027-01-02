# Sourced by guest.sh: the system bus of the host behind its filter. That the login, the screen, the lock and power off work with it, the other tests show
reaches() { echo "busctl --system call $1 / org.freedesktop.DBus.Peer Ping"; }
# bus <user>: logged in
bus() {
    local n b=org.freedesktop f; echo "--- the filtered system bus: $1"
    check "$1: the filter runs outside, in the login session" "ps -u $1 -o pid,cgroup:90,args | grep '/session-$(sess $1)\.scope .*[x]dg-dbus-proxy'"
    echo "FACT: $1, inside: what logind takes the caller for: $(in_ $1 "busctl --system call $b.login1 /$(tr . / <<< $b)/login1 $b.login1.Manager GetSession s self" 2>&1), the session is $(sess $1)"
    for n in $b.login1 $b.home1 $b.PolicyKit1 $b.UDisks2; do check "$1: reaches $n" "in_ $1 '$(reaches $n)'"; done
    check "$1: nmcli shows the network" "in_ $1 'nmcli general; nmcli -t device' | tee /var/t/nm; grep -q connected /var/t/nm"
    for n in org.projectatomic.rpmostree1 $b.fwupd $b.sysupdate1 $b.oom1; do check "$1: does not reach $n, nor with sudo" "! in_ $1 '$(reaches $n)' && ! in_ $1 'sudo -n $(reaches $n)'"; done
    f="$b.hostname1 /org/freedesktop/hostname1 $b.hostname1"
    check "$1: reads the name of the host" "in_ $1 'busctl --system get-property $f Hostname'"
    check "$1: cannot set it" "! in_ $1 'busctl --system call $f SetHostname sb guest false' && ! in_ $1 'hostnamectl --no-ask-password hostname guest' && [ \$(uname -n) != guest ]"
    # Two ways, which must both find the filtered socket. A file mounted over another keeps the type of that one in its directory, so "find -type s" would miss it (run 28)
    in_ $1 'sudo -n id -u' > /dev/null; T=300 in_ $1 'sudo -n find / \( -path /proc -o -path /run/proc -o -path /sys -o -path /sysroot -o -path /usr \) -prune -o ! -type d -exec sh -c "for f; do [ ! -S \"\$f\" ] || stat -c \"%d:%i %n\" \"\$f\"; done" - {} + 2> /dev/null' > /var/t/sockets
    in_ $1 'cut -d" " -f4,5 /proc/self/mountinfo' > /var/t/mounts; host=$(stat -Lc %d:%i /run/dbus/system_bus_socket); own=$(stat -c %d:%i /run/user/$(id -u $1)/desktop-bus/socket); echo "FACT: $1, inside: $(grep -c . /var/t/sockets) sockets; the bus of the host is $host, the filtered one $own"
    check "$1: the search finds the filtered bus, where the system bus is expected" "grep -x '$own /run/dbus/system_bus_socket' /var/t/sockets && grep -x '/desktop-bus/socket /run/dbus/system_bus_socket' /var/t/mounts"
    check "$1: and nowhere the bus of the host" "[ -n '$host' ] && [ -s /var/t/sockets ] && ! grep '^$host ' /var/t/sockets && ! grep -E '^(/run)?/dbus(/system_bus_socket)? ' /var/t/mounts"
    check "$1: nor the other doors of the host's systemd" "ls /run/systemd/io.systemd.Manager && ! grep ' /run/systemd/io.systemd' /var/t/sockets && ! grep /private /var/t/sockets | grep ' /run/systemd'"
}
# dialog <user>: a terminal is open, the user is in wheel. An action of logind that needs the password of an administrator, and harms nothing: that "daemon" does not
# linger, which is only a file that is gone after it. Not SetWallMessage: who may power off may do that without a password (org.freedesktop.policykit.imply)
dialog() {
    local w="call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager SetUserLinger ubb $(id -u daemon) false" f=/var/lib/systemd/linger/daemon no="--allow-interactive-authorization=no"
    mkdir -p ${f%/*}; touch $f; restorecon -R ${f%/*}; check "$1: without a password it is refused" "! in_ $1 'busctl --system $no $w false' && [ -e $f ]"
    P=busctl r0 $1 linger "busctl --system --timeout=180 $w true" /dev/null
    check "$1: the password dialog works through the filter" "echo 'waited: $seen; the helper ran $p times; busctl: $(cat /home/$1/linger.exit)'; [ '$seen' = yes ] && [ '$p' -ge 1 ] && [ ! -e $f ]"
    # polkit remembers the password for the process that asked, which is now the filter
    touch $f; restorecon $f; in_ $1 "busctl --system $no $w false"; echo "FACT: $1: within 5 minutes another program may do the same without a password: $([ -e $f ] && echo no || echo yes)"; rm -f $f
}
