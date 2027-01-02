# sudo p/lv.sh: live.container without a VM: does it start, its size, and a picture of GNOME Shell on a virtual monitor
set -x
apt-get install -y -qq xdg-dbus-proxy uidmap dbus-user-session musl-tools > /dev/null
git clone -q --depth 1 -b claude/many-systems https://github.com/eseiker/isolated-template /tmp/repo; cd /tmp/repo
export PATH=$PATH:/home/runner/.cargo/bin RUSTUP_HOME=/home/runner/.rustup CARGO_HOME=/tmp/cargo
T=$(uname -m)-unknown-linux-musl; (rustup target add $T; cargo build -q --release --target $T) & 
podman build -q -t base -f containers/base/Containerfile . || { podman build -t base -f containers/base/Containerfile . 2>&1 | tail -40; exit 1; }
wait; podman images
D=/var/lib/desktop; mkdir -p $D/base $D/mesa /run/polkit; podman export $(podman create base true) | tar -x --numeric-owner -C $D/base; du -sh $D/base; ls -la $D/base/etc/{resolv.conf,hosts,hostname,passwd,machine-id} $D/base/var/log
cp -r etc/desktop /etc/; cp target/$T/release/desktop /etc/desktop/; mkdir -p /etc/containers/systemd/users /usr/libexec/podman; cp etc/containers/systemd/users/live.container /etc/containers/systemd/users/
ls -la /usr/libexec/podman/catatonit || ln -s $(command -v catatonit || find /usr -name catatonit | head -1) /usr/libexec/podman/catatonit
: > /etc/environment; rm -rf /etc/environment.d/* /etc/skel/.config
useradd -m alice; loginctl enable-linger alice; U=$(id -u alice); R=/run/user/$U; sleep 3
as() { runuser -u alice -- env -i PATH=/usr/bin:/usr/sbin USER=alice HOME=/home/alice XDG_RUNTIME_DIR=$R DBUS_SESSION_BUS_ADDRESS=unix:path=$R/bus "$@"; }
as mkdir -p $R/live $R/desktop-bus; as xdg-dbus-proxy unix:path=/run/dbus/system_bus_socket $R/desktop-bus/socket & sleep 1
printf "root:x:0:0::/root:/bin/sh\nalice:x:$U:$U:alice:/home/alice:/bin/bash\n" | as tee $R/live/passwd; printf "root:x:0:\nalice:x:$U:\n" | as tee $R/live/group
as mkdir -p $R/live/systemd/user/org.gnome.Shell@.service.d; printf '[Service]\nExecStart=\nExecStart=/usr/bin/gnome-shell --headless --unsafe-mode --virtual-monitor 1280x800\n' | as tee $R/live/systemd/user/org.gnome.Shell@.service.d/x.conf
as systemctl --user start live; as systemctl --user status live --no-pager -l | head -30; journalctl --no-pager -o cat _UID=$U | tail -60
e() { as podman exec live bash -c "export HOME=/home/alice XDG_RUNTIME_DIR=/run/user/$U DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$U/bus; $1"; }
e 'id; whoami; getent hosts github.com; touch /etc/x; ls -la ~ /run/user/*; systemctl --user list-units --state=failed --no-pager; cat /proc/self/mountinfo | cut -d" " -f5,9- | head -60'
shot() { e "gdbus call --session -d org.gnome.Shell.Screenshot -o /org/gnome/Shell/Screenshot -m org.gnome.Shell.Screenshot.Screenshot false false /home/alice/Downloads/$1.png"; }
sleep 12; shot a; sleep 15; shot b; e 'ps ax -o args | head -60; busctl --user get-property org.gnome.Shell /org/gnome/Shell org.gnome.Shell OverviewActive; gdbus call --session -d org.gnome.Shell -o /org/gnome/Shell -m org.gnome.Shell.Eval "global.display.focus_window?.title + String(Main.overview.visible)"; systemctl --user --failed --no-pager'
as systemctl --user status live --no-pager | head; journalctl --no-pager -o short-monotonic _UID=$U | tail -120
set +x; for i in a b; do [ -s /home/alice/home/Downloads/$i.png ] && echo "@jpg live-$i $(convert /home/alice/home/Downloads/$i.png -quality 80 jpg:- | base64 -w0)"; done
echo "all done"
