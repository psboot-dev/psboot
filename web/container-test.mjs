// A container image booted the way the page does it, under Node: a registry
// on localhost serves a two-layer arm64 image (gzip and zstd, with
// whiteouts), pull unpacks it onto an empty disk, and psboot boots the
// entry it wrote. Images with no kernel (unkernel's busybox, with an init
// and without) boot on unkernel's. What is not what its digest names is
// refused. The layer filter is also run alone. Needs tar.
// Usage: node container-test.mjs <psboot for aarch64, static>
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { linkSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { gzipSync, zstdCompressSync } from "node:zlib";
import { bundledBoot, createImageFromKwsparse, openDisk } from "unkernel/node";
import { filter, newState, normalRef, pull, relabel } from "./container.mjs";
import { cpio, pullStage, stage1 as stage1Of } from "./cpio.mjs";
import { boot } from "./host.mjs";

const w = mkdtempSync(join(tmpdir(), "psboot-container-"));
const kernel = await WebAssembly.compile(readFileSync(fileURLToPath(import.meta.resolve("unkernel/unkernel.wasm"))));
const stage1 = stage1Of(process.argv[2]);
const stage = pullStage();

// The image's initramfs says what its root holds.
writeFileSync(join(w, "init"), `#!/bin/busybox sh
export PATH=/bin
mount -t proc proc /proc
mount -t devtmpfs devtmpfs /dev
mkdir /r
for a in $(cat /proc/cmdline); do case $a in root=*) r=\${a#root=} ;; esac; done
mount -o ro "$r" /r
echo "etc: $(ls /r/etc | tr '\\n' ' ')keep=$(cat /r/etc/keep) x: $(ls /r/opt/x | tr '\\n' ' ')$(grep ^root: /r/etc/shadow) autologin: $(grep -l 'autologin root' /r/etc/systemd/system/*/psboot.conf | wc -l) $(grep -c '^GSK_RENDERER=gl$' /r/etc/environment) env"
echo "big: $(sha256sum /r/opt/big | cut -c1-16) $(cat $(find /r/opt/long -name name))"
echo "booted: $(cat /proc/cmdline)"
poweroff -f
`);
const put = (dir, path, data, mode) => (mkdirSync(dirname(join(w, dir, path)), { recursive: true }), writeFileSync(join(w, dir, path), data, { mode }));
const image = Buffer.alloc(64);
image.write("ARM\x64", 0x38, "latin1");
// 1.10 is the newest kernel: 1.9, which has none, sorts before it.
put("lower", "usr/lib/modules/1.9/modules.dep", "");
put("lower", "usr/lib/modules/1.10/vmlinuz", gzipSync(image));
put("lower", "usr/lib/modules/1.10/initramfs.img", zstdCompressSync(Buffer.concat([bundledBoot(kernel).initrd, cpio([["file", "init", join(w, "init"), 0o755]])])));
put("lower", "usr/bin/gnome-shell", "");
put("lower", "etc/shadow", "root:!locked:20000::::::\n");
put("lower", "etc/old", "gone\n");
put("lower", "etc/keep", "lower\n");
put("lower", "opt/x/a", "gone\n");
put("upper", "etc/.wh.old", "");
put("upper", "etc/keep", "upper\n");
put("upper", "etc/new", "new\n");
put("upper", "opt/x/.wh..wh..opq", "");
put("upper", "opt/x/b", "b\n");
// Many zstd blocks, which reach the stream in many chunks.
const big = Buffer.concat(Array.from({ length: 12288 }, (_, i) => createHash("sha256").update(String(i)).digest()).flatMap((d) => [d, Buffer.from(d.toString("hex"))]));
put("upper", "opt/big", big);
put("upper", `opt/${"long/".repeat(30)}name`, "long\n");
// The images with no kernel: unkernel's busybox as /bin/sh, and an init for one.
const busybox = ((b) => {
  const text = (at, n) => new TextDecoder().decode(b.subarray(at, at + n));
  for (let at = 0; at < b.length; ) {
    const [size, nlen] = [54, 94].map((o) => parseInt(text(at + o, 8), 16));
    const data = (at + 110 + nlen + 3) & ~3;
    if (text(at + 110, nlen - 1) === "bin/busybox") return b.subarray(data, data + size);
    at = (data + size + 3) & ~3;
  }
})(bundledBoot(kernel).initrd);
put("plain", "bin/busybox", busybox, 0o755);
symlinkSync("busybox", join(w, "plain/bin/sh"));
put("withinit", "sbin/init", `#!/bin/sh
echo "init: pid $$ root $(busybox grep ' / ext4 ' /proc/mounts | busybox cut -d' ' -f1,4) $(busybox cat /etc/environment 2>/dev/null | busybox wc -l) env"
busybox poweroff -f
`, 0o755);
const tar = (dir, ...opts) => execFileSync("tar", [...opts, "--numeric-owner", "--owner=0", "--group=0", "-C", join(w, dir), "-cf", "-", "."], { maxBuffer: 1 << 28 });
// pax headers with no name, as ostree writes them.
const unnamed = (t) => {
  for (let o = 0; o + 512 <= t.length; o += 512 + Math.ceil(parseInt(t.toString("latin1", o + 124, o + 136), 8) / 512) * 512 || 512) {
    if (t[o + 156] !== 0x78) continue;
    t.fill(0, o, o + 100).fill(0x20, o + 148, o + 156);
    t.write(`${t.subarray(o, o + 512).reduce((a, x) => a + x, 0).toString(8).padStart(6, "0")}\0`, o + 148, "latin1");
  }
  return t;
};

// The registry: an index with an amd64 and an arm64 image.
const blobs = new Map();
const add = (type, data) => {
  const digest = `sha256:${createHash("sha256").update(data).digest("hex")}`;
  blobs.set(digest, data);
  return { mediaType: type, digest, size: data.length };
};
const layers = [
  add("application/vnd.oci.image.layer.v1.tar+gzip", gzipSync(tar("lower"))),
  add("application/vnd.oci.image.layer.v1.tar+zstd", zstdCompressSync(unnamed(tar("upper", "--format=pax")))),
];
const config = add("application/vnd.oci.image.config.v1+json", Buffer.from("{}"));
const arm64 = add("application/vnd.oci.image.manifest.v1+json",
  Buffer.from(JSON.stringify({ schemaVersion: 2, mediaType: "application/vnd.oci.image.manifest.v1+json", config, layers })));
const index = Buffer.from(JSON.stringify({ schemaVersion: 2, mediaType: "application/vnd.oci.image.index.v1+json", manifests: [
  { ...arm64, digest: `sha256:${"0".repeat(64)}`, platform: { os: "linux", architecture: "amd64" } },
  { ...arm64, platform: { os: "linux", architecture: "arm64" } },
] }));
// And an image with no index, for amd64 only.
const amd64 = Buffer.from(JSON.stringify({ schemaVersion: 2, mediaType: "application/vnd.oci.image.manifest.v1+json",
  config: add("application/vnd.oci.image.config.v1+json", Buffer.from('{"architecture":"amd64","os":"linux"}')), layers }));
const plain = add("application/vnd.oci.image.layer.v1.tar+gzip", gzipSync(tar("plain")));
const kernelless = (...l) => Buffer.from(JSON.stringify({ schemaVersion: 2, mediaType: "application/vnd.oci.image.manifest.v1+json", config, layers: l }));
const withInit = kernelless(plain, add("application/vnd.oci.image.layer.v1.tar+gzip", gzipSync(tar("withinit"))));
// And one of the first layer only, for badlayer; one with no config; one whose layer the registry does not have.
const one = Buffer.from(JSON.stringify({ schemaVersion: 2, mediaType: "application/vnd.oci.image.manifest.v1+json", config, layers: [layers[0]] }));
const noConfig = Buffer.from(JSON.stringify({ schemaVersion: 2, mediaType: "application/vnd.oci.image.manifest.v1+json", layers }));
const missing = add("application/vnd.oci.image.layer.v1.tar+gzip", gzipSync(Buffer.alloc(1024)));
blobs.delete(missing.digest);
let askedMissing = 0;
// What busyos was asked for already.
const asked = new Set();
const server = createServer((req, res) => {
  const m = /^\/docker\.io\/v2\/library\/(testos|amd64os|badmanifest|badlayer|shellos|initos|noconfig|gone|busyos|lostconfig)\/(manifests|blobs)\/(.+)$/.exec(req.url);
  // The proxy's answer for a registry it does not reach.
  if (!m) return res.writeHead(404).end("not a registry path\n");
  if (m[3] === missing.digest) askedMissing++;
  // busyos: 429 to the first request for each thing. lostconfig: its config never comes.
  if (m[1] === "busyos" && !asked.has(m[3])) return asked.add(m[3]), res.writeHead(429, { "retry-after": "1" }).end();
  if (m[1] === "lostconfig" && m[3] === config.digest) return res.writeHead(502).end();
  const body = m[3] === "latest"
    ? { amd64os: amd64, badlayer: one, shellos: kernelless(plain), initos: withInit, noconfig: noConfig, gone: kernelless(missing), busyos: kernelless(plain) }[m[1]] ?? index
    : blobs.get(m[3]);
  // badmanifest's arm64 manifest and badlayer's layer are of the right size, and not what their digests name.
  if (body && [`badmanifest ${arm64.digest}`, `badlayer ${layers[0].digest}`].includes(`${m[1]} ${m[3]}`))
    return res.writeHead(200).end(Buffer.concat([body.subarray(1), body.subarray(0, 1)]));
  const from = Number(/^bytes=(\d+)-$/.exec(req.headers.range ?? "")?.[1] ?? 0);
  // The first download of the biggest layer is cut halfway.
  if (body && m[3] === layers[1].digest && !cut++)
    return res.writeHead(200, { "content-length": body.length }).write(body.subarray(0, body.length >> 1), () => res.destroy());
  if (from) return res.writeHead(206).end(body.subarray(from));
  res.writeHead(body ? 200 : 404).end(body ?? "");
});
let cut = 0;
await new Promise((ok) => server.listen(0, "127.0.0.1", ok));
const proxy = `http://127.0.0.1:${server.address().port}`;

const fails = [];
const check = (ok, what) => (ok ? console.log(`\nok: ${what}`) : fails.push(what));

console.log("\n=== references");
const sha = `sha256:${"a".repeat(64)}`;
check(normalRef("alpine") === "docker.io/library/alpine:latest" && normalRef("docker.io/library/alpine:latest") === "docker.io/library/alpine:latest" &&
  normalRef("quay.io/fedora/fedora-bootc:45") === "quay.io/fedora/fedora-bootc:45" && normalRef(`localhost:5000/a@${sha}`) === `localhost:5000/a@${sha}`,
  "two ways to write one image are one reference");

console.log("\n=== filter");
// The paths the filter passes of each layer's tar, top layer first.
const passed = async (...tars) => {
  const state = newState();
  const lists = [];
  for (const t of tars) {
    const out = Buffer.from(await new Response(new Blob([t]).stream().pipeThrough(filter(state))).arrayBuffer());
    lists.push(execFileSync("tar", ["-t"], { input: out }).toString().split("\n").map((p) => p.replace(/^\.\//, "")).filter(Boolean));
  }
  return lists;
};
put("fupper", "opt/d", "file\n");
put("fupper", "usr/bin/sh", "new\n");
symlinkSync("usr/bin", join(w, "fupper/bin"));
put("flower", "bin/sh", "old\n");
put("flower", "opt/d/x", "x\n");
put("flower", "opt/e", "e\n");
const [, below] = await passed(tar("fupper"), tar("flower"));
check(!below.some((p) => /^(bin|opt\/d)\//.test(p)) && below.includes("opt/e"), "a file or symlink in an upper layer hides the directory it replaces");
put("hupper", "usr/bin/perl", "new\n");
put("hlower", "usr/bin/perl", "old\n");
linkSync(join(w, "hlower/usr/bin/perl"), join(w, "hlower/usr/bin/perl5"));
const linked = execFileSync("tar", ["--numeric-owner", "-C", join(w, "hlower"), "-cf", "-", "usr/bin/perl", "usr/bin/perl5"]);
const link = await passed(tar("hupper"), linked).catch((e) => e.message);
check(link === "usr/bin/perl5: a hard link to usr/bin/perl, which an upper layer replaces, is not supported",
  "a hard link to a file an upper layer replaces is refused");
// A path an upper layer has files under, with no entry for the directory itself.
put("iupper", "opt/d/x", "x\n");
put("ilower", "opt/e/y", "y\n");
symlinkSync("e", join(w, "ilower/opt/d"));
const implied = await passed(execFileSync("tar", ["-C", join(w, "iupper"), "-cf", "-", "opt/d/x"]), tar("ilower")).catch((e) => e.message);
check(implied === "opt/d: not a directory, and an upper layer has files under it: not supported", "a symlink where the guest has an upper layer's directory is refused by name");
// A size only the pax header has.
put("sized", "a", "a".repeat(1000));
put("sized", "b", "b\n");
const both = execFileSync("tar", ["--format=ustar", "-C", join(w, "sized"), "-cf", "-", "a", "b"]);
const record = Buffer.alloc(1024);
both.copy(record, 0, 0, 512);
record.fill(0, 0, 100).write("pax", 0);
record.write("00000000015\0", 124);
record.write("x", 156);
record.write("13 size=1000\n", 512);
both.fill(0, 124, 136);
const unpackedSizes = Buffer.from(await new Response(new Blob([record, both]).stream().pipeThrough(filter(newState()))).arrayBuffer());
// Without the pax header, as busybox tar reads it.
check(execFileSync("tar", ["-tv"], { input: unpackedSizes.subarray(1024) }).toString().split("\n").filter(Boolean).map((l) => l.split(/\s+/)[2]).join() === "1000,2",
  "a size only a pax header gives is the entry's");
let out = "";
const show = (vm) => vm.onOutput((b) => ((out += new TextDecoder().decode(b)), process.stdout.write(b)));

console.log("\n=== pull");
await createImageFromKwsparse(join(w, "disk.img"), bundledBoot(kernel).datadisk);
const disk = await openDisk(join(w, "disk.img"));
await relabel(disk, "psb-test");
// The browser's disk stores only what a flush saves: count the writes after it.
let flushes = 0;
let unsaved = 0;
const watched = new Proxy(disk, {
  get(d, k) {
    if (["write", "discard", "writeZeroes"].includes(k) && d[k]) return (...a) => (unsaved++, d[k](...a));
    if (k === "flush") return () => ((flushes++, (unsaved = 0)), d.flush?.());
    const v = d[k];
    return typeof v === "function" ? v.bind(d) : v;
  },
});
let pulled = null;
try {
  pulled = await pull({ kernel, stage, disk: watched, ref: "testos", proxy, label: "psb-test", title: "Test OS", attach: show, log: console.log });
} catch (e) {
  console.log(e.message);
}
const other = await pull({ kernel, stage, disk, ref: "amd64os", proxy, label: "psb-test" }).catch((e) => e.message);
const badManifest = await pull({ kernel, stage, disk, ref: "badmanifest", proxy, label: "psb-test" }).catch((e) => e.message);
// Each on a disk of its own.
const kernellessDisk = async (ref, label) => {
  await createImageFromKwsparse(join(w, `${label}.img`), bundledBoot(kernel).datadisk);
  const d = await openDisk(join(w, `${label}.img`));
  await relabel(d, label);
  await pull({ kernel, stage, disk: d, ref, proxy, label, attach: show }).catch((e) => console.log(e.message));
  return d;
};
const shellDisk = await kernellessDisk("shellos", "psb-shell");
const initDisk = await kernellessDisk("initos", "psb-init");
const badLayer = await pull({ kernel, stage, disk, ref: "badlayer", proxy, label: "psb-test", attach: show }).catch((e) => e.message);
const noConfigPull = await pull({ kernel, stage, disk, ref: "noconfig", proxy, label: "psb-test" }).catch((e) => e.message);
const gone = await pull({ kernel, stage, disk, ref: "gone", proxy, label: "psb-test", attach: show }).catch((e) => e.message);
const waits = [];
await createImageFromKwsparse(join(w, "busy.img"), bundledBoot(kernel).datadisk);
const busy = await pull({ kernel, stage, disk: await openDisk(join(w, "busy.img")), ref: "busyos", proxy, label: "psb-busy", attach: show,
  log: (m) => /asks to wait 1 s$/.test(m) && waits.push(m) }).catch((e) => e.message);
const lostConfig = await pull({ kernel, stage, disk, ref: "lostconfig", proxy, label: "psb-test" }).catch((e) => e.message);
const elsewhere = await pull({ kernel, stage, disk, ref: "example.org/os", proxy, label: "psb-test" }).catch((e) => e.message);
server.close();
check(other === "amd64os is for amd64 only, not arm64", "an image for another architecture is refused before it is pulled");
check(badManifest === `${arm64.digest}: the registry sent something else`, "a manifest that is not what its digest names is refused");
check(badLayer === `badlayer was not unpacked: ${layers[0].digest}: the registry sent something else`,
  "a layer that is not what its digest names is not unpacked, and the pull fails");
check(noConfigPull === "noconfig: not an image manifest", "a manifest with no config is not an image's");
check(gone === "gone was not unpacked: the registry answered 404" && askedMissing === 1, "a layer the registry does not have is asked for once");
check(/^sha256:/.test(busy) && waits.length === 3, "a manifest, a config and a layer answered with 429 are asked for again after the wait it names");
check(lostConfig === "lostconfig: the registry answered 502 for the image's config", "a config that does not come fails the pull");
check(elsewhere === "example.org/os: the proxy does not reach example.org, or does not take this name", "a registry the proxy does not reach is named");
check(pulled === arm64.digest, "pull unpacks the arm64 image of an index onto the disk");
check(cut === 2, "a download cut halfway goes on where it stopped");
check(flushes > 1 && !unsaved, "the disk is saved between layers and after the last write");
if (!pulled) (console.log(`\nFAILED: ${fails.join("; ")}`), process.exit(1));

console.log("\n=== boot");
out = "";
await boot({ kernel, stage1, cmdline: "psboot.root=LABEL=psb-test psboot.entry=container", opts: { memoryMiB: 256, disks: [disk] }, attach: (vm) => show(vm) });
check(/booted: .*root=\/dev\/wda rw enforcing=0 fsck.mode=skip/.test(out), "psboot boots the entry pull wrote, root= by its node");
check(/etc: environment keep new shadow systemd keep=upper /.test(out), "upper layers win, and .wh. files remove what is below");
check(/autologin: 3 1 env/.test(out), "the consoles log in as root; GNOME draws right on the page's GPU");
check(/x: b root::20000:/.test(out), "an opaque directory hides what is below; root has no password");
check(out.includes(`big: ${createHash("sha256").update(big).digest("hex").slice(0, 16)}`), "a zstd layer of many blocks unpacks intact");
check(/big: \S+ long/.test(out), "a pax header with no name gives a long path");

console.log("\n=== no kernel");
out = "";
await boot({ kernel, stage1, cmdline: "psboot.root=LABEL=psb-init psboot.entry=container", opts: { memoryMiB: 256, disks: [initDisk] }, attach: show });
check(/init: pid 1 root \/dev\/wda rw(,\S+)? 0 env/.test(out), "an image with no kernel boots on unkernel's: its root mounted, its init as PID 1; with no GNOME, no GNOME fixes");
out = "";
let typed = false;
await boot({ kernel, stage1, cmdline: "psboot.root=LABEL=psb-shell psboot.entry=container", opts: { memoryMiB: 256, disks: [shellDisk] },
  attach: (vm) => vm.onOutput((b) => {
    out += new TextDecoder().decode(b);
    process.stdout.write(b);
    if (typed || !out.includes("has no init: a shell")) return;
    typed = true;
    setTimeout(() => vm.write("echo \"shell: pid $$ root $(busybox grep ' / ext4 ' /proc/mounts | busybox cut -d' ' -f1,4)\"; busybox poweroff -f\n"), 500);
  }) });
check(/shell: pid 1 root \/dev\/wda rw/.test(out), "an image with neither a kernel nor an init: its shell as PID 1");

rmSync(w, { recursive: true, force: true });
if (fails.length) {
  console.log(`\nFAILED: ${fails.join("; ")}`);
  process.exit(1);
}
