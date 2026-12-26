#!/bin/sh
# A first user, asked for on the console, unless someone can log in already: a user, or root by a password or an SSH
# key. From 60001 to 60513 are systemd-homed's; services' dynamic users come after them.
for u in $(getent passwd | cut -d: -f3); do
	[ "$u" -lt 1000 ] || [ "$u" -gt 60513 ] || exit 0
done
if [ -s /root/.ssh/authorized_keys ] || grep -q '^root:\$' /etc/shadow; then exit 0; fi

ask() { # <prompt> [hidden]: the answer in $a
	printf '%s' "$1"
	[ -z "$2" ] || stty -echo 2>/dev/null
	IFS= read -r a || exit 1
	[ -z "$2" ] || { stty echo 2>/dev/null; echo; }
}
plymouth quit 2>/dev/null
# useradd reads /etc/group only, and an image may have wheel in /usr/lib/group.
grep -q '^wheel:' /etc/group || grep -s '^wheel:' /usr/lib/group >> /etc/group
printf '\nThis system has no user yet. Its first one, an administrator:\n'
while :; do
	ask 'User name: '
	name="$a"
	ask 'Password: ' hidden
	password="$a"
	ask 'Password again: ' hidden
	if [ -z "$a" ] || [ "$a" != "$password" ]; then
		echo 'Not the same password twice.'
	elif useradd -m -G wheel -- "$name"; then
		printf '%s:%s\n' "$name" "$password" | chpasswd && break
		userdel -r -- "$name"
	fi
done
