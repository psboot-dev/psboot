#!/bin/sh
# A first user, asked for on the console, unless someone can log in already: a user, or root by a password or an SSH
# key. From 60001 to 60513 are systemd-homed's; services' dynamic users come after them.
# Ubuntu's container image comes with a user nobody can log in as.
unused=''
! grep -q '^ubuntu:!:' /etc/shadow || [ -s /home/ubuntu/.ssh/authorized_keys ] || unused=ubuntu
for u in $(getent passwd | grep -v "^$unused:" | cut -d: -f3); do
	[ "$u" -lt 1000 ] || [ "$u" -gt 60513 ] || exit 0
done
if [ -s /root/.ssh/authorized_keys ] || grep -q '^root:\$' /etc/shadow; then exit 0; fi

ask() { # <prompt> [hidden]: the answer in $a
	printf '%s' "$1"
	[ -z "$2" ] || stty -echo 2>/dev/null
	IFS= read -r a || exit 1
	[ -z "$2" ] || { stty echo 2>/dev/null; echo; }
}
# This kernel came up: a machine switched off at the question has not failed to start.
[ ! -e /run/psboot-kernel/good.sh ] || /bin/sh /run/psboot-kernel/good.sh
plymouth quit 2>/dev/null
# The groups that sudo or polkit makes administrators of: Debian's sudo, the others' wheel. useradd reads /etc/group
# only, and an image may have them in /usr/lib/group. A sudo rule for single commands makes none.
groups=''
for g in sudo wheel; do
	grep -rqsE "^%${g}[[:space:]].*[[:space:]:)=]ALL[[:space:]]*(#.*)?\$|unix-group:$g\"" \
		/etc/sudoers /etc/sudoers.d /usr/etc/sudoers /usr/etc/sudoers.d /etc/polkit-1/rules.d /usr/share/polkit-1/rules.d || continue
	grep -q "^$g:" /etc/group || grep -s "^$g:" /usr/lib/group >> /etc/group || continue
	groups="$groups,$g"
done
if [ -n "$groups" ]; then
	printf '\nThis system has no user yet. Its first one, an administrator:\n'
else
	# As Arch without sudo: a user could not become root.
	printf '\nNobody can log in to this system yet. A password for root:\n'
fi
while :; do
	name=root
	[ -z "$groups" ] || { ask 'User name: '; name="$a"; }
	ask 'Password: ' hidden
	password="$a"
	ask 'Password again: ' hidden
	if [ -z "$a" ] || [ "$a" != "$password" ]; then
		echo 'Not the same password twice.'
	elif [ -z "$groups" ] || useradd -m -G "${groups#,}" -- "$name"; then
		printf '%s:%s\n' "$name" "$password" | chpasswd && break
		[ -z "$groups" ] || userdel -r -- "$name"
	fi
done
