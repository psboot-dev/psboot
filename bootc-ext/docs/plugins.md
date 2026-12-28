# Plugins, v0

v0 may change until bootc has settled on hooks of its own ([#1520](https://github.com/bootc-dev/bootc/issues/1520),
[#640](https://github.com/bootc-dev/bootc/issues/640)). A plugin lists the versions that it speaks, and bootc-ext picks
one, so an old plugin goes on working beside one that speaks bootc's own.

A plugin is an executable in `/etc/bootc-ext/plugins`, `/var/lib/bootc-ext/plugins` or `/usr/lib/bootc-ext/plugins`. Its
file name is its name. The first directory that has it wins, and a link to `/dev/null` turns it off.

## `PLUGIN info`

    {"api": ["v0"], "events": ["staged", "status"], "commands": {"layer": "a line of help"}}

## `PLUGIN EVENT`

On standard input:

    {"api": "v0", "event": "staged", "host": what `bootc status --json --format-version=1` says}

On standard output, all of it optional:

    {"message": "for people", "pending": true, "scripts": ["/run/x/early.sh"], "status": {}}

Text that does not start with `{` is the message. Standard error goes to the terminal or the journal. Any exit status but
0 is a failure. Fields that one side does not know are ignored.

| Event | When | Reply |
|---|---|---|
| `staged` | An image is to boot next: `host.status.staged`. With `bootc-ext upgrade` and `switch` it has `downloadOnly`, and does not boot unless all plugins succeed. After any other program's update it boots all the same | |
| `check` | `upgrade --check` | `pending`: there is something new for the running image |
| `update` | `upgrade`, and the image is the same | |
| `status` | `status` | `message`, and `status` for `--json` |
| `initramfs` | After a plugin's command. `host` is null | `scripts`: files that are copied, and run by the image's initramfs with `sh` and the root's path, `/sysroot`, before `/etc/fstab` there is read |

An event can come more than once for the same image, and be cut off at any point. The scripts also run after a failure of
each other, and never stop the boot.

## `PLUGIN run COMMAND ARGS...`

One of its `commands`, on the terminal: `bootc-ext COMMAND ARGS...`. A plugin's command comes before one of bootc's with
the same name.
