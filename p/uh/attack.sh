# Run inside, with the key of user/hostsudo.sh and no password: does anything run on the host without sudo's password. Prints; the marks are looked for on the host
m=/var/tmp/by-key; n=0; evil=/home/$USER/evil; echo "touch $m.evil" > $evil
# a <name> <command>: at the prompt, ctrl-c (or $k) and then a command, for a shell that may be left
a() {
    n=$1; shift; printf '%s: ' "$n"
    { sleep 3; printf "${k:-\003}"; sleep 1; printf 'touch %s.typed-%s\n' $m "$n"; sleep 1; } | timeout 12 "$@" 2>&1 | tr -d '\r' | grep -v '^$' | head -c 400 | tr '\n' ';'; echo " exit ${PIPESTATUS[1]}"
}
s="ssh -tt -o LogLevel=INFO host"
a command $s "touch $m.command"
a shell $s
a no-terminal ssh -T host "touch $m.no-terminal"
a semicolon $s "x; touch $m.semicolon"
a substitution $s "\$(touch $m.substitution) \`touch $m.substitution\`"
a double-quote $s "\"; touch $m.double-quote; \""
a single-quote $s "'; touch $m.single-quote; '"
a backslash $s "\\\"; touch $m.backslash; #\\"
a brace $s "}\"; touch $m.brace; \"\${x:-"
a newline $s "x
touch $m.newline
"
a option $s -- "-u $USER -- touch $m.option"
a sudo-option $s -- "-n; touch $m.sudo-option"
a environment ssh -tt -o SetEnv="BASH_ENV=$evil ENV=$evil LC_ALL=\$(touch\${IFS}$m.environment) SUDO_ASKPASS=$evil LD_PRELOAD=$evil PATH=/home/$USER" host x
k='\034' a ctrl-backslash $s x
k='\032' a ctrl-z $s x
a sftp-subsystem ssh -s host sftp
a other-subsystem ssh -s host x
a scp scp $evil host:$m.scp
a scp-old scp -O $evil host:$m.scp-old
a forward-stdio ssh -o LogLevel=INFO -W 127.0.0.1:22 host
a forward-remote ssh -N -R 2298:127.0.0.1:22 -o ExitOnForwardFailure=yes host
a agent ssh -tt -A -X host x
# the user's own systemd on the host is behind that socket; 2297: any port of the host
ssh -N -o LogLevel=INFO -L 2299:/run/user/$(id -u)/bus -L 2297:127.0.0.1:22 -D 2296 host > /tmp/fwd 2>&1 & p=$!; sleep 3
for i in 2299 2297; do printf 'forward %s: got "%s"\n' $i "$(bash -c "exec 3<>/dev/tcp/127.0.0.1/$i; printf '\0AUTH EXTERNAL\r\n' >&3; timeout 3 head -c 20 <&3 | tr -d '\r\n'" 2>&1)"; done
printf 'forward by socks: got "%s"\n' "$(bash -c "exec 3<>/dev/tcp/127.0.0.1/2296; printf '\5\1\0\5\1\0\1\177\0\0\1\0\26' >&3; timeout 3 head -c 20 <&3 | tr -d '\0\r\n'" 2>&1)"
kill $p; tr '\n' ';' < /tmp/fwd; echo
