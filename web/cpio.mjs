// newc archives under Node, of `["file", path, source, mode]` and `["dir", path, mode]`, and the stages the page
// lays over unkernel's initramfs: psboot's (stage1.cpio) and pull's (pull.cpio).
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { newc } from "./host.mjs";

export const cpio = (entries) =>
  newc(entries.map(([kind, path, a, b]) => {
    if (kind === "file") return [path, 0o100000 | b, readFileSync(a)];
    if (kind === "dir") return [path, 0o40000 | a];
    throw new Error(`cpio: ${kind}`);
  }));

const here = fileURLToPath(new URL(".", import.meta.url));
export const stage1 = (psboot) => cpio([["file", "psboot-init", `${here}psboot-init`, 0o755], ["file", "bin/psboot", psboot, 0o755]]);
export const pullStage = () => cpio([["file", "pull", `${here}pull`, 0o755], ["file", "pull-dhcp", `${here}pull-dhcp`, 0o755]]);
