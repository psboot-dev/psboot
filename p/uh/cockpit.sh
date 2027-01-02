# Sourced by guest.sh: cockpit from its container image, for the browsers inside, at the very end of the run. Only prints
# A: a container of root, base/cockpit.container. B: a container of the user, nothing on the base. Both log in to the host by ssh and send their bridge along, for its python3
# ckpull [user]
ckpull() { local i p="podman pull -q quay.io/cockpit/ws"; for i in 1 2 3; do if [ "$1" ]; then as $1 "$p"; else $p; fi && break; sleep 15; done; }
# ck <user whose system> <image with curl> <login> <password> [root]: log in as the page does, at $url, for variant $v
ck() {
    local o c b=no i; c=$(date '+%F %T')
    o=$(as $1 "timeout 60 podman run --rm --userns keep-id:size=65534 --network host --security-opt label=disable $2 curl -sk -m 40 -D - -w '\ncode %{http_code}\n' -u $3:$4 ${5:+-H X-Superuser:any} $url/login" 2>&1 | tr -d '\r')
    for i in 1 2 3 4 5; do sleep 2; pgrep -u root -f '^python3 -ic # cockpit-bridge --privileged' > /dev/null && { b=yes; break; }; [ "$5" ] || break; done
    echo "FACT: cockpit $v, from the system of $1 ($2) as $3, password $4${5:+, asks for root}: code $(sed -n 's/^code //p' <<< "$o"); cookie: $(grep -iE '^set-cookie: ' <<< "$o" | grep -v =deleted | grep -q . && echo yes || echo no); csrf token: $(grep -q csrf-token <<< "$o" && echo yes || echo no); bridge of $3 on the host: $(pgrep -u $3 -f '^python3 -ic # cockpit-bridge$' > /dev/null 2>&1 && echo yes || echo no); bridge of root: $b"
    grep -iE '^HTTP|^www-auth' <<< "$o" | cut -c1-120; sed -n 's/^[Ww][Ww][Ww]-Authenticate: X-Conversation [^ ]* //p' <<< "$o" | base64 -d 2>/dev/null | tr '\n' ' ' | sed 's/.*/    it asks: &\n/'; grep -q '^code [2-4]' <<< "$o" || tail -5 <<< "$o"
    journalctl -b --no-pager -o short-monotonic --since "$c" | grep -iE 'cockpit|sshd|sudo|pam_|homed|python|avc: ' | grep -vE 'podman\[|audit(d|\[|\()|runuser' | cut -c1-240 | tail -20
    pkill -f '^python3 -ic # cockpit-bridge'; sleep 2
}
# cks: all logins, for $v at $url
cks() {
    local i
    for i in $(seq 15); do curl -sk -o /dev/null $url/login && break; sleep 2; done; echo "FACT: cockpit $v: listens on: $(ss -ltnp | grep -E ':909[01] ' | awk '{print $4, $6}' | xargs)"
    homectl update ua --member-of= < /dev/null; ck ua el ua wrong1; ck ua el nobody1 pass1; ck ua el ua pass1; ck ua el ua pass1 root
    homectl update ua --member-of=wheel < /dev/null; echo "ua in wheel: $(getent group wheel)"; ck ua el ua wrong1 root; ck ua el ua pass1 root; homectl update ua --member-of= < /dev/null
    echo "FACT: cockpit $v: the home of ub before: $(at ub)"; ck ua el ub pass1; echo "FACT: cockpit $v: the home of ub after that login: $(at ub)"
    homectl activate ub < /dev/null; timeout 60 systemctl start user@$(id -u ub); ck ub el ub pass1
    timeout 60 systemctl stop user@$(id -u ub); for i in $(seq 15); do [ "$(at ub)" != inactive ] || break; sleep 2; done; echo "FACT: cockpit $v: the home of ub closes while it runs: $(at ub)"
}
cockpit() {
    local s=$SECONDS c v url im=quay.io/cockpit/ws; as ua "systemctl --user stop cockpit"; c=$(date '+%F %T'); echo "--- cockpit"; etc > /var/t/etc.c
    echo "FACT: cockpit: python3 on the host: $(command -v python3 || echo missing), $(python3 -V 2>&1); in the base before anything was added: $(grep -E '^python3-[0-9]' /var/t/rpm.0 || echo no)"
    homectl activate ua < /dev/null; timeout 60 systemctl start user@$(id -u ua) # if the desktop did not come up
    podman image exists $im || ckpull; echo "FACT: cockpit: image: $(podman images --format '{{.Size}}, {{.CreatedAt}}' $im), $(podman image inspect -f '{{index .Labels "org.opencontainers.image.version"}}' $im)"; echo "FACT: cockpit: its label RUN: $(podman container runlabel --display RUN $im 2>&1 | xargs)"

    v=A url=https://localhost:9090/cockpit; echo "--- cockpit A: a container of root"
    timeout 120 systemctl start cockpit; sleep 5
    echo "FACT: cockpit A: $(systemctl is-active cockpit)"; systemctl is-active -q cockpit || { systemctl status --no-pager -l cockpit | tail -20; journalctl -b -o cat -u cockpit | tail -30; }; podman logs cockpit-ws 2>&1 | tail -15
    etc | comm -13 /var/t/etc.c - | awk '{print "HOST: cockpit A: /etc/" $2}'; echo "HOST: cockpit A: the image, in root's podman"
    ! systemctl is-active -q cockpit || cks; podman logs cockpit-ws 2>&1 | tail -15; timeout 60 systemctl stop cockpit; etc > /var/t/etc.c

    v=B url=https://localhost:9091/cockpit+=127.0.0.1; echo "--- cockpit B: a container of ua, not privileged"
    as ua "podman image exists $im" || ckpull ua
    as ua "podman run -d --name cockpit --network host $im /container/label-run --address=127.0.0.1 --port=9091"; sleep 5; echo "FACT: cockpit B: $(as ua 'podman ps -a --filter name=cockpit --format "{{.Status}}"')"; as ua 'podman logs cockpit' 2>&1 | tail -15
    cks; as ua 'podman logs cockpit' 2>&1 | tail -15
    v="B, host localhost" url=https://localhost:9091/cockpit+=localhost; ck ua el ua pass1; v="B, no host given" url=https://localhost:9091/cockpit; ck ua el ua pass1 # only for 127.0.0.1 it takes the key of sshd without asking
    echo "HOST: cockpit B: $(etc | comm -13 /var/t/etc.c - | grep . || echo nothing)"; as ua 'podman rm -f -t 3 cockpit'

    echo "FACT: cockpit: trouble with SELinux: $(journalctl -b -o cat --since "$c" | grep -E 'avc: +denied' | grep -v chcon | grep -o '{.*' | sed 's/pid=[0-9]* //' | sort | uniq -c | sort -rn | head -12 | tr '\n' ';' | grep . || echo none)"
    loginctl list-sessions --no-legend; echo "cockpit took $((SECONDS - s)) s" # others logged in would forbid the power off
}
