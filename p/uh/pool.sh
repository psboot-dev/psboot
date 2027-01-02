# Sourced by guest.sh, mode pool: LUKS homes with btrfs inside share one small disk. No desktop. $homes: ext4, btrfs (the file system of the disk), discard (no space taken before it is used)
G=$((1 << 30))
free() { df -B1 --output=avail $1 | tail -1 | xargs; }
gib() { awk -v b=$1 'BEGIN{printf "%.1f", b / 2^30}'; }
# pools <when>: the file of each home, and what each open home and the disk have left
pools() {
    local u l="FACT: $1:"; sync
    for u in pa pb pc; do [ -e /home/$u.home ] || continue; l+=" $u file $(gib $(stat -c %s /home/$u.home)) (on disk $(gib $(($(stat -c %b /home/$u.home) * 512))))"; ! mountpoint -q /home/$u.host || l+=", free $(gib $(free /home/$u.host))"; l+=";"; done
    echo "$l disk free $(gib $(free /home))"
}
fill() { runuser -u $1 -- dd if=/dev/urandom of=/home/$1.host/$2 bs=1M count=$3 conv=fsync 2>&1 | tail -1; [ "$(stat -c %s /home/$1.host/$2)" = $(($3 << 20)) ]; } # <user> <file> <MiB>
balance() { local s=$SECONDS; sleep 2; timeout 60 homectl rebalance; echo "homectl rebalance: exit $?, $((SECONDS - s)) s"; }
make() { local s=$SECONDS; /etc/desktop/desktop user $1 "${opts[@]}" --enforce-password-policy=no < /dev/null 2>&1 | grep -v quality; echo "FACT: $1 made in $((SECONDS - s)) s"; pools "$1 made"; }
open() { local s=$SECONDS; check "$1 opens" "homectl activate $1 < /dev/null && [ \$(at $1) != inactive ] && mountpoint /home/$1.host"; echo "FACT: opening $1: $((SECONDS - s)) s"; pools "$1 open"; sleep 3; pools "$1 open for 3 s"; }
shut() { local s=$SECONDS; homectl deactivate $1; echo "FACT: closing $1: exit $?, $((SECONDS - s)) s"; pools "$1 closed"; }
pooltest() {
    local disk=$homes; opts=()
    export NEWPASSWORD=pass1 PASSWORD=pass1; mkdir -p /run/systemd/system/systemd-homed.service.d; printf '[Service]\nEnvironment=SYSTEMD_LOG_LEVEL=debug\n' > /run/systemd/system/systemd-homed.service.d/d.conf; systemctl daemon-reload
    echo "--- a disk of 12 GiB with $disk: ${opts[*]}"; truncate -s 12G /var/pool.img; mkfs.$disk -q /var/pool.img; mount -o loop /var/pool.img /var/home; restorecon /var/home; systemctl restart systemd-homed
    rpm -q systemd; make pa; make pb; homectl inspect pa --no-pager | grep -iE 'file system|disk|rebalance|resize|discard'
    open pa; open pb; balance; pools "both open, shared out"; b0=$(free /home/pb.host)
    check "pa writes 3 GiB" "fill pa one 3072"; sum=$(sha256sum < /home/pa.host/one); balance; pools "pa wrote 3"; b1=$(free /home/pb.host)
    check "pb has less left for it" "echo $b0 $b1; [ $((b0 - b1)) -gt $((G / 2)) ]"
    for i in 1 2 3 4; do fill pa more$i 1024 || echo "no room at $i"; balance; pools "pa and more$i"; done
    check "pa got 7 GiB, more than half of the disk" "du -sm /home/pa.host; [ \$(du -sm /home/pa.host | cut -f1) -ge 7100 ]"
    echo "--- a third user, made and opened while the others are open"; make pc; open pc; balance; pools "three open"
    echo "--- all at once, more than pb has left"; n=$(($(free /home/pb.host) / 1048576 + 200)); fill pb burst $n; echo "FACT: $n MiB at once: exit $?"; pools "after it"; balance; pools "shared out"
    rm -f /home/pb.host/burst /home/pa.host/more*; sync; sleep 32; b0=$(free /home/pb.host); pools "both deleted, nobody asks homed"; s=$SECONDS
    for i in $(seq 50); do [ $(($(free /home/pb.host) - b0)) -lt $((G / 2)) ] || break; sleep 10; done; echo "FACT: pb has more room by itself after $((SECONDS - s)) s, at most 500"; pools "waited"; balance; pools "asked"
    check "what pa deleted goes to pb, who writes 3 GiB" "fill pb big 3072"; sumb=$(sha256sum < /home/pb.host/big)
    shut pb; check "a closed home takes what is in it" "stat -c '%s %b' /home/pb.home; [ \$((\$(stat -c %b /home/pb.home) * 512)) -lt $((4 * G)) ]"; balance; pools "shared out"
    echo "--- the host fills the disk"; dd if=/dev/zero of=/home/hostfile bs=1M 2>&1 | tail -1; pools "host full"; fill pa late 1500; echo "FACT: pa writes 1.5 GiB then: exit $?"; pools "pa wrote"
    check "pa's home still takes a write after that" "rm -f /home/pa.host/late; sync; runuser -u pa -- sh -c 'echo x > ~/x && sync ~/x' ; findmnt -no OPTIONS /home/pa.host | cut -c1-60; runuser -u pa -- sh -c 'cat /home/pa.host/x'"
    open pb; pools "pb opened on a full disk"; shut pb; rm /home/hostfile; shut pc; shut pa; open pa; open pb
    whole() { mountpoint /home/$1.host && btrfs scrub start -B /home/$1.host && btrfs device stats --check /home/$1.host > /dev/null && [ "$2" ] && sha256sum < /home/$1.host/$3 && [ "$2" = "$(sha256sum < /home/$1.host/$3)" ]; }
    check "pa: what they kept is whole after all of that" "whole pa '$sum' one"; check "pb: too" "whole pb '$sumb' big"
    shut pa; shut pb; denied; journalctl -k -b --no-pager | grep -iE 'btrfs.*(error|crit|warn|forced|abort)|I/O error|loop.*err' | cut -c1-200 | head -20
    echo "--- homed"; journalctl -b -o short-monotonic --no-pager -u systemd-homed | grep -iE 'rebalanc|Ready to|phase|space|fail|busy|rate' | cut -c1-200 | head -250
    echo "##### all done"; sync; systemctl poweroff; sleep 60
}
# churn: one home on the disk of the VM, opened, written to and closed again and again. $homes: churn (homed's own way: as small as it gets at every logout), grow (no shrinking then)
churn() {
    export NEWPASSWORD=pass1 PASSWORD=pass1; mkdir -p /run/systemd/system/systemd-homed.service.d; printf '[Service]\nEnvironment=SYSTEMD_LOG_LEVEL=debug\n' > /run/systemd/system/systemd-homed.service.d/d.conf; [ $homes != ours ] || { ROUNDS=40; mkdir -p /etc/desktop; cp $d/ours/desktop /etc/desktop/; semodule -i $d/ours/desktop.cil; restorecon -R /etc/desktop; mkdir -p /etc/systemd/system/systemd-homed.service.d; cp $d/ours/desktop.conf /etc/systemd/system/systemd-homed.service.d/; restorecon -R /etc/systemd/system; ls -lZ /etc/desktop; }
    systemctl daemon-reload; systemctl restart systemd-homed; getenforce; systemctl show -p Environment systemd-homed; ps -eo label,comm | grep homed
    uname -r; rpm -q systemd btrfs-progs; opts=(--storage=luks --fs-type=btrfs --disk-size=1G --rebalance-weight=100 --enforce-password-policy=no); [ $homes != grow ] || opts+=(--auto-resize-mode=grow)
    for u in pa pb; do homectl create $u "${opts[@]}" < /dev/null 2>&1 | grep -v quality; done
    local i s o c slow=0
    for i in $(seq ${ROUNDS:-2}); do
        s=$(date +%s%N); homectl activate pa < /dev/null || { echo "FACT: round $i: does not open"; break; }; o=$((($(date +%s%N) - s) / 1000000)); m=/home/pa
        mkdir $m/d$i; cp -r /usr/share/doc /usr/share/licenses /usr/lib/python3*/site-packages $m/d$i/ 2> /dev/null; dd if=/dev/urandom of=$m/d$i/r bs=1M count=$((RANDOM % 120 + 5)) status=none; rm -rf $m/d$((i - 3))
        case $i in 20) for k in $(seq 12); do dd if=/dev/urandom of=$m/big$k bs=1M count=1000 status=none; done ;; 25) rm $m/big[13579] ;; esac; touch $m/last$i || echo "FAIL: round $i: read-only"
        a=$(du -sm $m | cut -f1); s=$(date +%s%N); homectl deactivate pa & for k in $(seq 60); do [ "$(at pa)" != inactive ] || break; sleep 1; done; c=$((($(date +%s%N) - s) / 1000000))
        echo "FACT: round $i: opens in $o ms, $a MiB in it, closes in $c ms, the file $(gib $(stat -c %s /home/pa.home)), on disk $(gib $(($(stat -c %b /home/pa.home) * 512)))"
        [ "$(at pa)" != inactive ] || continue; slow=$((slow + 1)); echo "--- not closed after 60 s"
        for k in 1 2 3; do p=$(pgrep -x systemd-homewor | tail -1); cat /proc/$p/stack; grep -E 'State|ctxt' /proc/$p/status; sleep 5; done; top -b -n1 | head -14; dmesg | tail -20 | cut -c1-200
        journalctl -b -o short-monotonic --no-pager -u systemd-homed | tail -60 | cut -c1-230
        for k in $(seq 100); do [ "$(at pa)" != inactive ] || break; sleep 6; done; echo "FACT: round $i: $(at pa) after $((($(date +%s%N) - s) / 1000000000)) s"; [ "$(at pa)" = inactive ] || break
    done
    echo "FACT: $slow of $i rounds took more than a minute to close"
    journalctl -b -o cat --no-pager -u systemd-homed | grep -oE "Bisection loop completed after [0-9]+ iterations|didn't work, not enough" | sort | uniq -c | sort -rn | head; dmesg | grep -iE 'btrfs.*(error|crit|warn|forced)|hung' | cut -c1-200 | head
    journalctl -b -o cat --no-pager | grep -iE 'does not shrink|avc.*(home|desktop)' | sort | uniq -c | cut -c1-300 | head -20; homectl inspect pa --no-pager | grep -iE 'state|size|usage|resize|rebal|sign'
    w8() { for k in $(seq 60); do case $(at $1) in active|inactive) break ;; esac; sleep 2; done; sleep 2; }
    if [ "$(at pa)" = inactive ]; then # another home takes the room
        homectl activate pb < /dev/null; w8 pb; pools2; f=$(df -B1 --output=avail /home/pb | tail -1); fallocate -l $((f * 85 / 100)) /home/pb/big; sync; df -h /home/pb | tail -1; pools2
        for t in 1 2; do homectl activate pa < /dev/null; echo "FACT: pa opens while pb holds most: exit $?"; w8 pa; pools2; df -h /home/pa | tail -1; homectl deactivate pa; w8 pa; pools2; sleep 90; done
        journalctl -b -o short-monotonic --no-pager -u systemd-homed | tail -60 | cut -c1-230
        homectl deactivate pb; w8 pb; pools2; homectl activate pa < /dev/null; echo "FACT: pa opens with pb closed: exit $?"; w8 pa; pools2; homectl deactivate pa; w8 pa
        homectl activate pb < /dev/null; echo "FACT: pb opens again: exit $?"; w8 pb; pools2; stat -c '%s %n' /home/pb/big; homectl deactivate pb
    fi
    echo "##### all done"; sync; timeout 60 systemctl poweroff; sleep 60; echo o > /proc/sysrq-trigger
}
pools2() { local u; for u in pa pb; do echo "FACT: $u: $(at $u), file $(gib $(stat -c %s /home/$u.home)), on disk $(gib $(($(stat -c %b /home/$u.home) * 512)))"; done; df -h /var | tail -1; }
