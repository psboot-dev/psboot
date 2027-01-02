# Sourced by guest.sh in the mode under: fast, and the system of ua is on top of an image that the host shares
S=/var/lib/bootc-10.0.2.2-5000-sway-latest
size() { du -sm "$@" | awk '{t+=$1} END {print t " MB"}'; }
sharing() { s=$SECONDS; check "desktop share $*" "/etc/desktop/desktop share $* > /var/t/share 2>&1; r=\$?; grep -v Copying /var/t/share | tail -5 | cut -c1-300; ls -la $S; [ \$r = 0 ]"; echo "FACT: desktop share $*: $((SECONDS - s)) s"; }
shares() {
    sharing $R:latest; local o=quay.io/fedora-ostree-desktops/silverblue:45; sharing $o; echo "FACT: shared: $(size $S); with silverblue: $(size $S /var/lib/bootc-quay*), which alone has $(size /var/lib/bootc-quay*)"
    ls -laZ $S $S/now/ $S/now/sysroot; check "nobody but root gets to its programs on the host" "! setpriv --reuid=$(id -u ua) --regid=$(id -u ua) --clear-groups ls $S/now/sysroot/"
}
on() { findmnt -lo TARGET,FSTYPE,OPTIONS | grep run/desktop | cut -c1-300; ls -la /run/desktop/*/own /home/ua.host /home/ua.host/system/sysroot; readlink /home/ua.host/system/sysroot/shared; ls $S $S/users; journalctl -b -o cat --no-pager -u user@$(id -u ua) -t desktop | grep -v '^$' | tail -12 | cut -c1-300; }
whole() { check "ua, $1: every file of the repository is whole" "T=1200 in_ ua 'sudo -n ostree fsck --repo=/sysroot/ostree/repo' > /var/t/fsck 2>&1; r=\$?; tail -3 /var/t/fsck | cut -c1-300; [ \$r = 0 ]"; }
under() {
    echo "--- under: the host goes on"; sharing $R:latest
    if enter ua sway ua-u1; then
        on; check "ua: on the newest one of the host" "readlink /home/ua.host/system/sysroot/shared | grep '[.]2$'"; space ua "the host has version 2 too"; whole "after the move"
        check "ua: back to the tag that the host has" "T=600 in_ ua 'time sudo -n bootc switch $R:latest' && is ua staged v2"; space ua "once more version 2"; sharing $R:latest prune; out ua; closes ua "under 1"; greets "under 1"
    else on; greeterwhy; again; fi
    if enter ua sway ua-u2; then
        on; check "ua: on the one after the prune" "[ \"\$(readlink /home/ua.host/system/sysroot/shared | xargs basename)\" = \$(readlink $S/now) ]"; check "ua: version 2 runs, its /etc and /var as left" "ver ua 2; is ua booted v2; in_ ua 'cat /etc/mine /var/mine' | grep -c ua | grep -x 2"
        space ua "after the prune"; whole "after the prune"; sharing $R:latest; check "the host needs only the last one" "ls $S | grep -c '^[0-9]' | grep -x 1"; out ua; closes ua "under 2"; greets "under 2"
    else on; greeterwhy; again; fi
    homectl activate ua < /dev/null; systemctl start user@$(id -u ua); check "it can be deleted" "as ua '/etc/desktop/desktop delete 1; ls -la'; [ ! -e /home/ua.host/system/sysroot ] && [ ! -e /home/ua.host/system/sysroot.new ] && ! ls $S/users | grep ."; systemctl stop user@$(id -u ua); homectl deactivate ua
    denied 40; systemctl --failed --no-legend --plain; echo "##### all done"; sync; systemctl poweroff; sleep 60
}
