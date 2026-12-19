// Byte helpers of the host side.

export function concat(...parts) {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) out.set(p, (at += p.length) - p.length);
  return out;
}

/** `n` bytes at `at`, a character each. */
export const latin1 = (b, at, n) => new TextDecoder("latin1").decode(b.subarray(at, at + n));
/** The UTF-8 text of `n` bytes at `at`, up to the first NUL. */
export const cstr = (b, at, n) => new TextDecoder().decode(b.subarray(at, at + n)).replace(/\0.*$/s, "");
export const pad4 = (n) => n + (-n & 3);
export const hex = (b) => [...b].map((x) => x.toString(16).padStart(2, "0")).join("");
