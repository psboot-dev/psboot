// psboot in unkernel under Node: it finds entries on an ext4 disk, or on an
// HTTP server the host answers for, and hands the one asked for to the host,
// which boots it; a reboot there comes back to psboot; a kernel no runtime
// takes is refused; with a display, psboot's menu draws on it; with no
// command line, it boots a GPT disk's root by itself. Needs mkfs.ext4 and
// sfdisk.
// Usage: node test.mjs <psboot for aarch64, static>
import { execFileSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, truncateSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { gzipSync, zstdCompressSync } from "node:zlib";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { bundledBoot, fetchRoutes, openDisk } from "unkernel/node";
import { cpio, stage1 as stage1Of } from "./cpio.mjs";
import { boot, flatten, within } from "./host.mjs";
import { judge } from "./prompt.mjs";

const w = mkdtempSync(join(tmpdir(), "psboot-unkernel-"));
const cat = (...parts) => Buffer.concat(parts);

const wasm = readFileSync(fileURLToPath(import.meta.resolve("unkernel/unkernel.wasm")));
const kernel = await WebAssembly.compile(wasm);
const stage1 = stage1Of(process.argv[2]);

// The entries' system: unkernel's base with an init that says what it got.
writeFileSync(join(w, "test-init"), `#!/bin/busybox sh
/bin/busybox mount -t proc proc /proc
echo "booted: $(/bin/busybox cat /proc/cmdline)"
h=/var/lib/dracut/hooks/cmdline/90-parse-iscsiroot.sh
[ -f $h ] && echo "iscsi hook: $(/bin/busybox wc -c < $h) bytes"
/bin/busybox mount -t sysfs sysfs /sys
echo "drm: $(/bin/busybox ls /sys/class/drm 2>/dev/null | /bin/busybox tr "\n" " ")"
case "$(/bin/busybox cat /proc/cmdline)" in *test=again*) /bin/busybox reboot -f ;; esac
/bin/busybox poweroff -f
`);
const root = join(w, "root");
mkdirSync(join(root, "loader/entries"), { recursive: true });
writeFileSync(join(root, "unkernel.wasm"), wasm);
writeFileSync(join(root, "os.cpio"), cat(bundledBoot(kernel).initrd, cpio([["file", "test-init", join(w, "test-init"), 0o755]])));
writeFileSync(join(root, "vmlinuz"), "MZ not a kernel");
// An arm64 kernel's header, gzipped, and its initramfs as dracut makes it: an early
// cpio, zstd, then gzip.
const image = Buffer.alloc(64);
image.write("ARM\x64", 0x38, "latin1");
writeFileSync(join(root, "Image.gz"), gzipSync(image));
writeFileSync(join(root, "os.zst"),
  cat(cpio([["dir", "early", 0o755]]), zstdCompressSync(readFileSync(join(root, "os.cpio"))), Buffer.alloc(4), gzipSync(cpio([
    ...["late", "var", "var/lib", "var/lib/dracut", "var/lib/dracut/hooks", "var/lib/dracut/hooks/cmdline"].map((d) => ["dir", d, 0o755]),
    ["file", "var/lib/dracut/hooks/cmdline/90-parse-iscsiroot.sh", join(w, "test-init"), 0o755]]))));
const entry = (id, linux, test, initrd = "os.cpio") =>
  writeFileSync(join(root, `loader/entries/${id}.conf`),
    `title ${id}\nlinux /${linux}\ninitrd /${initrd}\noptions console=hvc0 rdinit=/test-init root=LABEL=psboot-test test=${test}\n`);
entry("os", "unkernel.wasm", "os");
entry("again", "unkernel.wasm", "again");
entry("native", "vmlinuz", "native");
entry("arm64", "Image.gz", "arm64", "os.zst");
writeFileSync(join(root, "entries.txt"), "loader/entries/os.conf\n");
execFileSync("mkfs.ext4", ["-q", "-L", "psboot-test", "-d", root, join(w, "disk.img"), "64M"]);
// The same file system as the one partition of a GPT disk, an arm64 root, as web/build.sh makes the Alpine sample.
writeFileSync(join(w, "gpt.img"), "");
truncateSync(join(w, "gpt.img"), 66 << 20);
execFileSync("sfdisk", ["-q", join(w, "gpt.img")], {
  input: "label: gpt\nstart=2048, size=131072, type=B921B045-1DF0-41C3-AF44-4C6F280D3FAE\n",
});
execFileSync("dd", [`if=${join(w, "disk.img")}`, `of=${join(w, "gpt.img")}`, "bs=1M", "seek=1", "conv=notrunc", "status=none"]);

// The disk's files over HTTP, as a chunked body (no Content-Length).
const served = fetchRoutes(undefined, {
  "psboot.test": (req) => new Response(readFileSync(join(root, new URL(req.url).pathname))),
});

// With `bare`, the GPT disk and no command line, as login.mjs boots a disk; stopped after a minute.
async function run(id, until, display, net, bare) {
  console.log(`\n=== ${bare ? "no command line" : (id ?? "menu")}${net ? " from the network" : ""}`);
  let out = "";
  let vm, timer;
  const boots = [];
  const modes = [];
  const end = await boot({
    kernel,
    stage1,
    // psboot.quiet=0: its lines on the console, which the checks read.
    cmdline: bare ? "" : `psboot.quiet=0 ${net ? "psboot.url=http://psboot.test/entries.txt psboot.root=net" : "psboot.root=LABEL=psboot-test"} ${
      id ? `psboot.entry=${id}` : "psboot.menu=1"
    }`,
    opts: {
      memoryMiB: 256,
      disks: net ? [] : [await openDisk(join(w, bare ? "gpt.img" : "disk.img"), { readOnly: true })],
      ...(net && { net: served }),
      ...(display && { display: { width: 640, height: 400 }, onDisplay: (m) => modes.push(`${boots.at(-1)}:${!!m}`) }),
    },
    osOpts: { gpu: true },
    attach(v, what) {
      vm = v;
      if (bare) timer ??= setTimeout(() => vm.stop(), 60000);
      boots.push(what);
      vm.onOutput((b) => {
        out += new TextDecoder().decode(b);
        process.stdout.write(b);
        if (until?.(out, boots)) vm.stop();
      });
      if (until?.(out, boots)) vm.stop();
    },
  });
  clearTimeout(timer);
  return { end, out, boots, modes };
}

const fails = [];
const check = (ok, what) => (ok ? console.log(`\nok: ${what}`) : fails.push(what));

let r = await run("os");
check(r.end.code === 0 && /booted: .*test=os/.test(r.out), "an entry is handed over and boots with its command line");
check(/booted: .*root=\/dev\/wda /.test(r.out), "root= by its node, which udev does not name by label or UUID");
check(r.boots.join() === "psboot,unkernel", "psboot, then the entry's kernel");
check(/drm: card0 /.test(r.out), "the entry has a GPU");

r = await run("os", null, false, true);
check(r.boots.join() === "psboot,unkernel" && /network: entries from/.test(r.out) && /booted: .*test=os/.test(r.out),
  "an entry from an HTTP server boots, with no disks");

r = await run("again", (_, boots) => boots.length === 3);
check(r.boots.join() === "psboot,unkernel,psboot" && /test=again/.test(r.out), "a reboot there comes back to psboot");

r = await run("arm64");
check(r.boots.join() === "psboot,unkernel, for arm64 Linux" && /booted: .*test=arm64/.test(r.out),
  "an arm64 kernel's entry boots on unkernel's kernel, with its zstd initramfs");
check(/iscsi hook: 0 bytes/.test(r.out), "dracut's iscsi hook, which dies with no modules, is emptied");

r = await run("native", (out) => out.includes("will not boot it"));
check(/will not boot it: no runtime here boots this kernel/.test(r.out) && r.boots.join() === "psboot",
  "a kernel no runtime takes is refused, and psboot says so");

r = await run(null, null, true);
check(r.modes.includes("psboot:true") && /booted: .*test=os/.test(r.out), "the menu draws on the display, then boots the default");

r = await run(null, null, false, false, true);
check(r.boots.join() === "psboot,unkernel" && /booted: .*test=os/.test(r.out),
  "with no command line and no key, psboot boots a GPT disk's default entry by itself");

const rd = readFileSync(join(root, "os.zst"));
const corrupt = Buffer.from(rd);
corrupt.write("zzzzzzzz", 54, "latin1");
const refused = (b) => {
  try {
    flatten(b);
  } catch (e) {
    return /cut short or corrupt/.test(e.message);
  }
};
check(refused(rd.subarray(0, 4096)) && refused(corrupt), "an initramfs cut short or corrupt is refused");
const page = "https://h/p/index.html?x";
check(within("/a/b", page)?.href === "https://h/p/a/b" && ["/https://o/x", "///o/x", "//x"].every((p) => !within(p, page)),
  "a guest's path for the page's files stays on its host and under its directory");
const ends = (expected, ...texts) => texts.map(judge(expected)).at(-1);
check(ends("login", "Welcome\n", "alpine login: ") === "ok" && ends("shell", "~ # \x1b[6n") === "ok" && ends("login", "~ # ") === "wrong" && !ends("login", "booting"),
  "login.mjs passes a boot at the prompt asked for, not at the other");
check(ends("shell", "psboot: dropping to a shell\n", "/ # ") === "failed" && ends("login", "Entering emergency mode.\n", "x".repeat(400), "sh-5.2# ") === "failed",
  "and never at a shell after the boot said it failed");

rmSync(w, { recursive: true, force: true });
if (fails.length) {
  console.log(`\nFAILED: ${fails.join("; ")}`);
  process.exit(1);
}
