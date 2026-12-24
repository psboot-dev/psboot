// A Cloudflare Worker that lets the page read public container images:
// registries send no CORS headers. GET and HEAD of /<registry>/v2/<name>/
// (manifests|blobs|tags)/... only, for the registries below; it takes the
// anonymous token itself and follows blob redirects. Nothing the client sends
// but Accept and Range reaches the registry, and only PASSED of its headers
// come back. ORIGINS only keeps other web pages out: any other client can
// send one of them as its Origin. With LOCALHOST set, as .dev.vars sets it
// for a proxy run on this machine (wrangler dev), pages on localhost may too.
// Requests are limited per client address (an IPv6 one's /64) by the REQUESTS
// binding, refused ones included, and docker.io manifests also by
// DOCKER_MANIFESTS: Docker Hub counts those per address, and through the
// Worker the address is Cloudflare's. Past a limit (wrangler.toml), 429.
const REGISTRIES = new Map([["ghcr.io", "ghcr.io"], ["quay.io", "quay.io"], ["docker.io", "registry-1.docker.io"]]);
const PATH = /^\/v2\/[a-z0-9._\/-]+\/(manifests|blobs|tags)\/[A-Za-z0-9._:+-]+$/;
const LOCAL = /^http:\/\/(localhost|127\.0\.0\.1)(:\d+)?$/;
const PASSED = ["content-type", "content-length", "content-range", "docker-content-digest"];
// Pull tokens by registry and repository, the newest last: at most TOKENS.
const tokens = new Map();
const TOKENS = 500;

// Whom a request counts for: an IPv6 client has a whole /64 of addresses.
function client(ip) {
  if (!ip.includes(":")) return ip;
  const [head, tail] = ip.split("::").map((s) => s.split(":").filter(Boolean));
  const groups = tail ? [...head, ...Array(Math.max(0, 8 - head.length - tail.length)).fill("0"), ...tail] : head;
  return `${groups.slice(0, 4).map((g) => parseInt(g, 16).toString(16)).join(":")}::/64`;
}

export default {
  async fetch(req, env) {
    const origin = req.headers.get("origin") ?? "";
    // No Origin is not in the list, even an unset or empty one (which splits to one empty name).
    const allowed = origin && ((env.LOCALHOST && LOCAL.test(origin)) || (env.ORIGINS ?? "").split(",").map((o) => o.trim()).includes(origin));
    const cors = allowed ? {
      "access-control-allow-origin": origin,
      "access-control-expose-headers": "content-length, content-range, content-type, docker-content-digest, retry-after",
      vary: "origin",
    } : {};
    const key = client(req.headers.get("cf-connecting-ip") ?? "");
    const over = async (limit) => !(await limit.limit({ key })).success;
    const tooMany = () => new Response("too many requests\n", { status: 429, headers: { ...cors, "retry-after": "60" } });
    // A page cannot read a preflight's 429: the request after it gets one.
    const preflight = allowed && req.method === "OPTIONS";
    if (!preflight && (await over(env.REQUESTS))) return tooMany();
    if (!allowed) return new Response("origin not allowed\n", { status: 403 });
    if (preflight) {
      return new Response(null, {
        status: 204,
        headers: { ...cors, "access-control-allow-methods": "GET, HEAD", "access-control-allow-headers": "accept, range", "access-control-max-age": "86400" },
      });
    }
    if (req.method !== "GET" && req.method !== "HEAD") return new Response("GET or HEAD\n", { status: 405, headers: cors });
    const url = new URL(req.url);
    const [, name, ...rest] = url.pathname.split("/");
    const host = REGISTRIES.get(name);
    const path = `/${rest.join("/")}`;
    const kind = PATH.exec(path)?.[1];
    if (!host || !kind || path.includes("..")) return new Response("not a registry path\n", { status: 404, headers: cors });
    if (name === "docker.io" && kind === "manifests" && (await over(env.DOCKER_MANIFESTS))) return tooMany();
    let res;
    try {
      // Only a tag list takes parameters (n, last).
      res = await registry(req, `https://${host}${path}${kind === "tags" ? url.search : ""}`);
    } catch (e) {
      return new Response(`${e.message}\n`, { status: 502, headers: cors });
    }
    const headers = new Headers(cors);
    // The body is decoded if the registry compressed it: its length is not the one the registry sent.
    const decoded = res.headers.has("content-encoding");
    for (const h of PASSED) if (res.headers.has(h) && !(decoded && h === "content-length")) headers.set(h, res.headers.get(h));
    return new Response(req.method === "HEAD" ? null : res.body, { status: res.status, headers });
  },
};

// The registry's answer, with an anonymous token when it asks for one and
// redirects (to blob storage) followed without it.
async function registry(req, target) {
  const headers = {};
  for (const h of ["accept", "range"]) if (req.headers.has(h)) headers[h] = req.headers.get(h);
  const send = (auth) => fetch(target, { method: req.method, headers: { ...headers, ...auth }, redirect: "manual" });
  let res = await send(cached(target));
  if (res.status === 401) {
    const auth = await token(target, res.headers.get("www-authenticate") ?? "");
    if (auth) res = await send(auth);
  }
  for (let i = 0; i < 5 && [301, 302, 303, 307, 308].includes(res.status); i++) {
    const location = res.headers.get("location");
    if (!location) break;
    const next = new URL(location, target);
    if (next.protocol !== "https:") break;
    res = await fetch(next, { method: req.method, headers, redirect: "manual" });
  }
  return res;
}

const repo = (target) => new URL(target).pathname.replace(/\/(?:manifests|blobs|tags)\/[^/]+$/, "");
const cached = (target) => {
  const t = tokens.get(new URL(target).host + repo(target));
  return t && t.until > Date.now() ? { authorization: `Bearer ${t.token}` } : {};
};

// Bearer realm="https://...",service="...",scope="..." -> a pull token.
async function token(target, challenge) {
  const p = Object.fromEntries([...challenge.matchAll(/(\w+)="([^"]*)"/g)].map((m) => [m[1], m[2]]));
  if (!/^bearer /i.test(challenge) || !p.realm?.startsWith("https://")) return null;
  const u = new URL(p.realm);
  if (p.service) u.searchParams.set("service", p.service);
  u.searchParams.set("scope", p.scope ?? `repository:${repo(target).slice(4)}:pull`);
  const r = await fetch(u);
  if (!r.ok) return null;
  const j = await r.json();
  const t = j.token ?? j.access_token;
  if (!t) return null;
  const key = new URL(target).host + repo(target);
  tokens.delete(key);
  tokens.set(key, { token: t, until: Date.now() + ((j.expires_in ?? 60) - 10) * 1000 });
  for (const [k, old] of tokens) if (tokens.size > TOKENS || old.until <= Date.now()) tokens.delete(k);
  return { authorization: `Bearer ${t}` };
}
