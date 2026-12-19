// psboot in unkernel hands the entry it picks over vsock (psboot.handoff=vsock:<port>); the host boots it with the
// first runtime that takes its kernel, and psboot again when that kernel restarts.
import { decompress as unzstd } from "fzstd";
import { bundledBoot, createKernel } from "unkernel";
import { concat, latin1, pad4 } from "./bytes.mjs";

export const PORT = 4910;
// The exit code of a kernel that restarted.
const RESTARTED = 2;

/** `take(entry, host)`: a function of createKernel's options that boots the entry, or nothing. */
export const runtimes = [
  {
    name: "unkernel",
    async take({ kernel, initrd, cmdline }) {
      const m = await WebAssembly.compile(kernel).catch(() => null);
      if (m && WebAssembly.Module.imports(m).some((i) => i.module === "unkernel"))
        return (opts) => createKernel({ ...opts, kernel: m, initrd, cmdline });
    },
  },
  {
    // An arm64 Linux kernel: unkernel's kernel boots in its place, with the
    // entry's initramfs and command line, and runs its arm64 user space.
    name: "unkernel, for arm64 Linux",
    async take({ kernel, initrd, cmdline }, host) {
      if (!(await arm64(kernel))) return;
      const flat = flatten(initrd);
      const rd = concat(flat, new Uint8Array(-flat.length & 3), NO_HOOKS);
      return (opts) => createKernel({ ...opts, kernel: host.kernel, initrd: rd, cmdline: `${cmdline} console=hvc0` });
    },
  },
  {
    // An OS with no kernel or initramfs (a plain container image, which pull
    // marks so): unkernel's kernel and base initramfs mount its root= and
    // start its init, or its shell when it has none.
    name: "unkernel, for an OS without a kernel",
    async take({ kernel, cmdline }, host) {
      if (latin1(kernel, 0, ROOTFS.length) !== ROOTFS) return;
      const rd = concat(bundledBoot(host.kernel).initrd, ROOTFS_INIT);
      return (opts) => createKernel({ ...opts, kernel: host.kernel, initrd: rd, cmdline: `${cmdline} console=hvc0 rdinit=/rootfs-init` });
    },
  },
];

/** What pull writes as the kernel of an OS that has none. */
export const ROOTFS = "psboot rootfs\n";
const ROOTFS_INIT = newc([["rootfs-init", 0o100755, new TextEncoder().encode(`#!/bin/busybox sh
export PATH=/bin
mount -t devtmpfs devtmpfs /dev
mount -t proc proc /proc
mount -t sysfs sysfs /sys
for a in $(cat /proc/cmdline); do case $a in root=*) root=\${a#root=} ;; init=*) init=\${a#init=} ;; esac; done
mkdir /r
mount -o rw "$root" /r || { echo "rootfs: cannot mount $root"; exec sh; }
for i in $init /sbin/init /usr/lib/systemd/systemd /init /bin/sh; do
    [ -e "/r$i" ] || [ -L "/r$i" ] && break
    i=
done
[ -n "$i" ] || { echo "rootfs: $root has neither an init nor /bin/sh: its root is on /r"; exec sh; }
[ "$i" = /bin/sh ] && echo "rootfs: $root has no init: a shell"
for d in dev proc sys; do mkdir -p "/r/$d" && mount --move "/$d" "/r/$d"; done
exec switch_root /r "$i"
`)]]);

// The arm64 Image header's magic, plain or gzipped (Image.gz, as Alpine and
// Debian install it), or an EFI zboot image (an Image inside).
const image = (b) => latin1(b, 0x38, 4) === "ARM\x64";
const arm64 = async (b) =>
  image(b) || (latin1(b, 0, 2) === "MZ" && latin1(b, 4, 4) === "zimg") || (b[0] === 0x1f && b[1] === 0x8b && image(await gunzipHead(b, 64)));

async function gunzipHead(b, n) {
  const r = new Blob([b]).stream().pipeThrough(new DecompressionStream("gzip")).getReader();
  const parts = [];
  for (let have = 0; have < n; ) {
    const { value, done } = await r.read().catch(() => ({ done: true }));
    if (done) break;
    parts.push(value);
    have += value.length;
  }
  r.cancel().catch(() => {});
  return concat(...parts);
}

/**
 * Boots psboot from `stage1` (its cpio, laid over unkernel's base initramfs
 * from `kernel`), then each entry it hands over. `opts` go to every
 * createKernel (disks, memoryMiB, display), `osOpts` only to the entries'
 * (a GPU); `disksFor(cmdline)` adds disks for an entry; `attach(vm, what)`
 * sees each kernel. Resolves with how the last one ended, unless it restarted.
 */
export async function boot({ kernel, stage1, cmdline = "", opts = {}, osOpts = {}, disksFor = async () => [], attach = () => {} }) {
  const base = bundledBoot(kernel);
  const initrd = concat(base.initrd, stage1);
  const args = `console=hvc0 quiet rdinit=/psboot-init psboot.handoff=vsock:${PORT} ${cmdline}`.trim();
  for (;;) {
    let next = null;
    const vm = await createKernel({ ...opts, kernel, initrd, cmdline: args });
    attach(vm, "psboot");
    vm.vsock.listen(PORT, (conn) => take(conn, { kernel }).then((e) => (next = e)));
    const end = await vm.exited;
    if (end.code !== RESTARTED || !next) return end;
    const os = await next.boot({ ...opts, ...osOpts, disks: [...(opts.disks ?? []), ...(await disksFor(next.cmdline))] });
    attach(os, next.name);
    const done = await os.exited;
    if (done.code !== RESTARTED) return done;
  }
}

/** One handoff: the entry, once the host has said it will boot it. */
async function take(conn, host) {
  const r = reader(conn.readable);
  const w = conn.writable.getWriter();
  const answer = (s) => w.write(new TextEncoder().encode(s + "\n")).then(() => w.close());
  try {
    if (new TextDecoder().decode(await r.exact(9)) !== "psboot 1\n") throw new Error("not psboot 1");
    const entry = { kernel: await r.field(), initrd: await r.field(), cmdline: new TextDecoder().decode(await r.field()) };
    for (const rt of runtimes) {
      const boot = await rt.take(entry, host);
      if (boot) {
        await answer("ok");
        return { name: rt.name, cmdline: entry.cmdline, boot };
      }
    }
    throw new Error("no runtime here boots this kernel");
  } catch (e) {
    await answer(String(e.message ?? e));
    return null;
  }
}

/** The URL of `path`, which a guest names, under the directory of `page`; null if it leads to another host or out of it. */
export function within(path, page) {
  const dir = new URL(".", page);
  const u = new URL(path.slice(1), dir);
  return u.origin === dir.origin && u.pathname.startsWith(dir.pathname) ? u : null;
}

/**
 * The initramfs as unkernel's kernel unpacks it, cpio or gzip: dracut's are
 * zstd, often behind an uncompressed early cpio and before a gzip one.
 */
export function flatten(b) {
  const parts = [];
  let at = 0;
  while (at < b.length) {
    if (b[at] === 0) at++;
    else if (latin1(b, at, 5) === "07070") parts.push(b.subarray(at, (at = cpioEnd(b, at))));
    else if (b.subarray(at, at + 4).join() === "40,181,47,253") parts.push(unzstd(b.subarray(at, (at = zstdEnd(b, at)))));
    else if (b[at] === 0x1f && b[at + 1] === 0x8b) return concat(...parts, b.subarray(at));
    else throw new Error(`an initramfs part this host cannot unpack (${latin1(b, at, 6)})`);
  }
  return concat(...parts);
}

/** A newc cpio of `[name, mode, data]`, `mode` with the file's type (0o100644, 0o40755). */
export function newc(entries) {
  const enc = new TextEncoder();
  const parts = [...entries, ["TRAILER!!!", 0]].map(([name, mode, data = new Uint8Array(0)], i) => {
    const n = enc.encode(`${name}\0`);
    const head = [i + 1, mode, 0, 0, 1, 0, data.length, 0, 0, 0, 0, n.length, 0];
    const h = enc.encode(`070701${head.map((x) => x.toString(16).padStart(8, "0")).join("")}`);
    const at = pad4(h.length + n.length);
    const out = new Uint8Array(pad4(at + data.length));
    out.set(h);
    out.set(n, h.length);
    out.set(data, at);
    return out;
  });
  return concat(...parts);
}

// dracut hooks that end the boot on unkernel's kernel, which has no modules
// to load: emptied by files of the same name laid over the initramfs.
// dracut's iscsi hook dies without iscsi_tcp, wanted or not.
const NO_HOOKS = newc(["var/lib/dracut/hooks", "lib/dracut/hooks"].map((d) => [`${d}/cmdline/90-parse-iscsiroot.sh`, 0o100644]));

// An entry's files are anyone's: a part that ends past the initramfs is refused, not walked for ever.
const cut = () => {
  throw new Error("an initramfs part is cut short or corrupt");
};

/** Where the zstd frame at `at` ends: its header, blocks and checksum. */
function zstdEnd(b, at) {
  const fhd = b[at + 4];
  const [single, check, dict, size] = [(fhd >> 5) & 1, (fhd >> 2) & 1, fhd & 3, fhd >> 6];
  at += 5 + (single ? 0 : 1) + [0, 1, 2, 4][dict] + (size ? 1 << size : single);
  for (;;) {
    if (at + 3 > b.length) cut();
    const h = b[at] | (b[at + 1] << 8) | (b[at + 2] << 16);
    at += 3 + (((h >> 1) & 3) === 1 ? 1 : h >> 3);
    if (h & 1) {
      at += check ? 4 : 0;
      return at <= b.length ? at : cut();
    }
  }
}

function cpioEnd(b, at) {
  for (;;) {
    const field = (o) => parseInt(latin1(b, at + o, 8), 16);
    const [size, nlen] = [field(54), field(94)];
    const name = latin1(b, at + 110, nlen - 1);
    const end = pad4(at + 110 + nlen) + size;
    // Not a number, from a header that is not hex, is neither; the last padding may be missing.
    if (!(end > at && end <= pad4(b.length))) cut();
    at = Math.min(pad4(end), b.length);
    if (name === "TRAILER!!!" || at === b.length) return at;
  }
}

function reader(stream) {
  const rd = stream.getReader();
  let buf = new Uint8Array(0);
  const exact = async (n) => {
    const parts = [buf];
    let have = buf.length;
    while (have < n) {
      const { value, done } = await rd.read();
      if (done) throw new Error("short handoff");
      parts.push(value);
      have += value.length;
    }
    const all = concat(...parts);
    buf = all.slice(n);
    return all.subarray(0, n);
  };
  const field = async () => {
    const len = new DataView((await exact(8)).slice().buffer).getBigUint64(0, true);
    return exact(Number(len));
  };
  return { exact, field };
}
