# Plugin ABI, 6.0

`/usr/lib/psboot/plugins/<name>.so` in the initramfs, or in a plugin file (`*.psb`), is a shared object psboot loads
and talks to in lines of JSON. The crate `crates/loader/psboot-plugin` is the ABI in Rust: a type that implements
`Plugin`, and `plugin!`. A plugin in another language keeps to this page.

## Versions

A u32, the major in its low 16 bits, the minor in the high ones: 6.0 is `6`. psboot takes a plugin of its own major
and of its minor or an older one. Any other is not run; the log says which version it is for, and the menu names it.

A major changes or takes away what is here. A minor only adds: a hook, a call, a key in an object, a word, a menu's
id, an exported symbol, a relocation, a field at `Host`'s end. So both sides

- pass over a key they do not know, and take a word they do not know (`role`, `os`) as none;
- answer a hook they do not know with `{"none":true}`, a call with `{"unknown":true}`; a `boot` whose `kernel` is not
  known is such a call.

`plugin!(P, needs = 0)` runs under 6.0 also when built with the crate of a later minor; it looks at `minor()` before
it uses what came later. In Rust, a struct literal ends with `..Default::default()` (`..Launch::new()`), a `match`
with `_`: the crate's structs and enums grow with a minor.

## The shared object

ELF64, `ET_DYN`, x86_64 or aarch64, its segments aligned to the kernel's pages (link with `-z max-page-size=65536` on
aarch64), none both writable and executable. Link it with `-nostdlib` (from a Rust crate's build.rs,
`cargo:rustc-cdylib-link-arg=-nostdlib`): the C start files a linker adds by default have constructors. psboot applies
the relocations RELATIVE, 64/ABS64, GLOB_DAT and JUMP_SLOT, also packed ones (RELR), and PT_GNU_RELRO. It runs no
constructors and refuses a file that has some, has no thread-local storage for it, and loads no other library.

It defines

| symbol | |
|---|---|
| `psboot_plugin_version` | the version it is for, a `u32` in its data, read before it is linked; every major has it |
| `psboot_plugin_start` | `void (const Host *)`: called once, first; `Host` stays where it is |
| `psboot_plugin_hook` | `uint8_t *(const uint8_t *line, size_t len, size_t *answer_len)`: a hook; its answer is from `Host.alloc` with align 1 |

and may need of psboot what `psboot_plugin::IMPORTS` lists: `memcpy`, `memmove`, `memset`, `memcmp`, `bcmp`, `strlen`,
`syscall`, `__errno_location`, `getauxval`, `__stack_chk_fail`, `__stack_chk_guard`, `_Unwind_Resume` and
`rust_eh_personality` (these two abort).

```c
struct Host {
    uint32_t version, size;                 /* psboot's; the struct's bytes */
    void *(*alloc)(size_t size, size_t align);
    void (*free)(void *, size_t size, size_t align);
    uint8_t *(*call)(const uint8_t *line, size_t len, size_t *answer_len);  /* the answer: free it with align 1 */
};
```

A line is one JSON object with one key, which says what it is, in UTF-8. Numbers are JSON numbers, exact to 2^53.
`true` stands for a value that says nothing.

## Hooks

They run on psboot's main thread, but `thread` on its own, and `get` and `stop` on any. Only in `picked`, `address`
and `open` may a plugin show something, boot or restart.

| hook | when | answer |
|---|---|---|
| `early`: true | before the disks are looked for; for one from a plugin file, as it is loaded | `done` |
| `scanning`: {`dev`, `root`} | each file system, mounted on `root`; one from a plugin file is loaded after the scan that finds it and has missed that: use `scanned` and `disks` | `done` |
| `scanned`: [root] | the disks are scanned, each time | `done` |
| `roots`: true | roots besides the disks' | `roots` |
| `arguments`: [root] | kernel arguments for every entry | `words`: [text] |
| `start`: true | the menu is up, the first time; not for one loaded later | `done` |
| `items`: place | what it has in a part of the menu; often, so answer from what is known | `items`: [item] |
| `picked`: {`place`, `id`} | its item was picked | `done`, `roots`, `rescan` |
| `prepare`: boot | an entry is about to boot | `boot`: boot with its `kernel`, `initrd`, `options` and `extra` changed, or `none` |
| `stop`: true | psboot is about to leave, in any way | `done` |
| `kexec`: true | the kexec is now, all unmounted; not when the root stays mounted | `done` |
| `thread`: id | from the call `spawn` | `done` |
| `get`: {`url`, `to`, `max`, `headers`?} | a download no one before it took: `url` into the file `to`, `max` bytes at most, `headers` to its host only | `size`: bytes, `status`, `error`: text; `none`: not such a URL |
| `address`: text | typed in the Network menu, and no http, https or tftp URL | as `picked`; `none`: not its own |
| `offers`: path | a file another plugin lists: what `open` would do with it; shows nothing | `items`: [item]; `none` |
| `open`: path | a file another plugin was asked to open | as `picked`; `none`: not its own |

`rescan`: the disks changed, psboot scans them again. `status` is {`code`, `authenticate`?}: HTTP's, with
WWW-Authenticate.

## Calls

| call | what it does | answer |
|---|---|---|
| `log`: text | a line of psboot's log | `ok` |
| `spawn`: id | runs the hook `thread` on a new thread | `ok` |
| `disks`: true | the devices with a file system | `disks`: [{`dev`, `label`, `fs`, `uuid`}] |
| `drives`: true | the whole disks, blank ones too | `drives`: [drive] |
| `mount`: device | mounts it read-only until psboot ends; also an image file on a disk mounted so | `text`: where |
| `uki`: path or true | the arguments a UKI has; true: the one psboot was started from | `text` |
| `resolve`: host | its IPv4 address, once the network is up | `text` |
| `get`: as the hook | a download by psboot or the plugin that takes the URL; one for a plugin waits until the first scan's `scanned` hooks are done, 60 s at most, so ask for none before on the main thread | `size`, `status` |
| `may_boot`: true | whether `boot` is allowed (Secure Boot) | `ok` |
| `panic`: text | ends psboot with a message | |
| `choose`: {`head`, `items`, `default`} | a list to pick from | `chose`: its number, `back`: Esc |
| `ask`: {`label`, `note`, `text`, `secret`} | a line to type, starting as `text` | `typed`: text, `back` |
| `busy`: {`text`, `note`} | shown until the hook returns or calls `choose`, `ask`, `tell`, `boot`, `restart` or `open` | `ok` |
| `tell`: {`label`, `note`} | shown until a key | `ok` |
| `boot`: {`title`, `kernel`, `initrd`, `options`?, `root`} | boots it; it comes back only when that failed | `error` |
| `restart`: true | restarts the machine | `error` |
| `offers`: path | the hook, of the first other plugin that offers something | `items`: one or none |
| `open`: path | the hook, of the first other plugin that takes it; what that brought counts for the item picked | `ok` |

Any may answer `error`: text. A thread the plugin made itself gets it for every call; a hook that may show nothing
gets it for those from `choose` on.

`boot`'s `kernel` is {`file`: path} of a kernel or a UKI, `"own"`, the UKI psboot was started from, or `"running"`: no
kexec, the one archive in `initrd` is unpacked over psboot's initramfs and its /init takes psboot's place. `initrd` is
a list of files, a UKI's after its own. `options` is a list of arguments; without it a UKI has its own. `root` is the
device the system is on, or "".

## Objects

- place: `"entries"`, `"advanced"`, `"corner"` (small icons that show a state, asked for each second; picked from
  their rows in Settings), `"power"` (Advanced's Power menu), or a menu's id: `"network"` and `"settings"`
  stay for the major, others come and go.
- item: `id`, `title`, `sub`?, `value`?, `icon`? (a theme's icon id), `off`? (grey), `role`? (`restart`, `firmware`,
  `poweroff`, `shell`), `os`? (`linux`, `windows`, `macos`). The menu's keys go by `role` and `os`. An `id` that
  starts `auto-` is systemd-boot's for such an entry, by which bootctl and `psboot.entry=` name it and loader.conf's
  `auto-entries` hides it.
- root: `dev`, `spec`, `name`, `icon`. For one a plugin adds, `dev` is a directory with BLS entries
  (`loader/entries/*.conf`) and their files.
- boot (of `prepare`): `dev`, `spec`, `id`, `title`, `kernel`, `initrd`, `options` (the entry's, as edited), `extra`
  (from psboot's command line and the plugins).
- drive: `name` (its node is /dev/`name`), `size`, `sector`, `removable`, `usb`, `model`, `psboot` (psboot's directory
  is on it), `table` (`gpt`, `mbr` or ""), `first`, `end` (a GPT's room for partitions), `fs`, `label`, `parts`:
  [{`n`, `start`, `size`, `name`, `type` (a GUID, or an MBR's two hex digits), `fs`, `label`}]. In bytes.

A plugin has no hook for a system's versions, for a menu of its own (it shows one with `choose`), or for headings,
marks and checks in a list.
