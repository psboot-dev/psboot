# probe.sh <me> <another user>: run inside, prints what the container sees and may do
f() { echo "FACT: $me, inside: $1: $(eval "$2" 2>&1 | head -${3:-4} | tr '\n' ';' | cut -c1-700)"; }
me=$1; other=$2
f "my home" 'ls -A ~ | tr "\n" " "'
f "mounted at my home" 'grep " $(readlink -f ~)" /proc/self/mountinfo | cut -d" " -f4,5'
f "systemctl --user" 'systemctl --user show -p ControlGroup; systemctl --user --no-legend --plain list-units "desktop.service" "session.service"'
f "sockets with no path, by the host's network" 'grep -ao "@.*" /proc/net/unix | grep -v "@$" | sort -u' 12
f "sockets of the host in /run/systemd that I may use" 'find /run/systemd -type s -writable 2> /dev/null | tr "\n" " "'
f "listening TCP ports of the host" 'awk "\$4 == \"0A\" {print \$2}" /proc/net/tcp /proc/net/tcp6' 8
f "input devices I can read" 'for i in /dev/input/event*; do [ ! -r $i ] || echo $i; done; ls -l /dev/input/event0'
f "sessions" 'loginctl --no-legend list-sessions'
f "may power off, reboot" 'for m in CanPowerOff CanReboot; do busctl --system call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager $m; done'
f "the cgroup of PID 1, and mine" 'cat /proc/1/cgroup /proc/self/cgroup'
f "enable-linger" 'loginctl --no-ask-password enable-linger; echo "exit $?"; loginctl --no-ask-password disable-linger'
f "a unit of the host as root" 'systemd-run --system --no-ask-password true; echo "exit $?"'
f "start a service of the host" 'systemctl --no-ask-password start systemd-tmpfiles-clean.service; echo "exit $?"'
f "homed about me" 'busctl --system call org.freedesktop.home1 /org/freedesktop/home1 org.freedesktop.home1.Manager GetHomeByName s $me | cut -c1-120'
f "homed about $other" 'busctl --system call org.freedesktop.home1 /org/freedesktop/home1 org.freedesktop.home1.Manager GetHomeByName s $other | cut -c1-120'
f "try to open the home of $other with no password" 'busctl --system call org.freedesktop.home1 /org/freedesktop/home1 org.freedesktop.home1.Manager AcquireHome ssb $other "{}" false; echo "exit $?"'
f "services on the system bus" 'busctl --system --no-legend --acquired list | cut -d" " -f1 | tr "\n" " "'
f "startable by the system bus" 'busctl --system --no-legend --activatable list | cut -d" " -f1 | tr "\n" " "'
