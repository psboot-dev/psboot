// worker.js under Node, with the registries faked: who it answers, what it forwards, its tokens and redirects.
// Usage: node test.mjs
import worker from "./worker.js";

// The rate-limiting bindings: `limited` names those that refuse; `counted` records their keys.
let limited = [];
let counted = [];
const limiter = (name) => ({ limit: async ({ key }) => (counted.push(`${name} ${key}`), { success: !limited.includes(name) }) });
const env = { ORIGINS: "https://psboot.dev", REQUESTS: limiter("REQUESTS"), DOCKER_MANIFESTS: limiter("DOCKER_MANIFESTS") };
const ORIGIN = "https://psboot.dev";
// The registries: `answer(url, headers)` gives each request's Response; `sent` records them.
let answer = () => new Response("{}", { headers: { "content-type": "application/json" } });
let sent = [];
globalThis.fetch = async (u, o = {}) => {
  const headers = Object.fromEntries(new Headers(o.headers ?? {}));
  sent.push({ url: String(u), headers, method: o.method ?? "GET" });
  return answer(String(u), headers);
};
const ask = (path, { origin = ORIGIN, method = "GET", headers = {}, e = env } = {}) => {
  sent = [];
  return worker.fetch(new Request(`https://proxy.test${path}`, { method, headers: origin ? { origin, ...headers } : headers }), e);
};

const fails = [];
const check = (ok, what) => (ok ? console.log(`ok: ${what}`) : fails.push(what));

check((await ask("/ghcr.io/v2/a/manifests/1", { origin: "" })).status === 403 && (await ask("/ghcr.io/v2/a/manifests/1", { origin: "https://evil.test" })).status === 403,
  "no Origin, or one not in ORIGINS, is refused");
check((await ask("/ghcr.io/v2/a/manifests/1", { origin: "http://localhost:8000" })).status === 403 &&
  (await ask("/ghcr.io/v2/a/manifests/1", { origin: "http://localhost:8000", e: { ...env, LOCALHOST: "1" } })).status === 200,
  "pages on localhost only with LOCALHOST");
const refused = ["/example.com/v2/a/manifests/1", "/ghcr.io/v2/a/config/1", "/ghcr.io/v2/a..b/manifests/1", "/ghcr.io/v2/A/manifests/1", "/ghcr.io/v3/a/manifests/1"];
const statuses = [];
for (const p of refused) statuses.push((await ask(p)).status);
check(statuses.every((s) => s === 404) && (await ask("/ghcr.io/v2/a/manifests/1", { method: "POST" })).status === 405,
  "other registries, paths and methods are refused");
const ok = await ask("/docker.io/v2/library/alpine/manifests/latest?x=1", { headers: { accept: "a/b", range: "bytes=1-", cookie: "c", authorization: "x" } });
check(ok.status === 200 && sent.length === 1 && sent[0].url === "https://registry-1.docker.io/v2/library/alpine/manifests/latest" &&
  JSON.stringify(sent[0].headers) === JSON.stringify({ accept: "a/b", range: "bytes=1-" }),
  "only Accept and Range reach the registry, and a query only with a tag list");
await ask("/quay.io/v2/a/tags/list?n=10&last=x");
check(sent[0].url === "https://quay.io/v2/a/tags/list?n=10&last=x", "a tag list's query is forwarded");

answer = () => new Response("x", { headers: { "content-type": "t", "content-length": "1", "set-cookie": "s", etag: "e", "docker-content-digest": "d" } });
const h = (await ask("/ghcr.io/v2/a/blobs/sha256:1")).headers;
check([...h.keys()].filter((k) => !k.startsWith("access-control-") && k !== "vary").sort().join() === "content-length,content-type,docker-content-digest",
  "only PASSED of the registry's headers come back");
answer = () => new Response("x", { headers: { "content-encoding": "gzip", "content-length": "99", "content-type": "t" } });
check(!(await ask("/ghcr.io/v2/a/tags/list")).headers.has("content-length"), "no Content-Length for a body the fetch decoded");

// Rate limits: by client address, docker.io manifests by both bindings, 429 with the CORS headers and nothing sent.
counted = [];
await ask("/docker.io/v2/library/alpine/manifests/latest", { headers: { "cf-connecting-ip": "192.0.2.1" } });
await ask("/docker.io/v2/library/alpine/blobs/sha256:1", { headers: { "cf-connecting-ip": "192.0.2.1" } });
check(counted.join() === "REQUESTS 192.0.2.1,DOCKER_MANIFESTS 192.0.2.1,REQUESTS 192.0.2.1", "requests are counted by client address");
counted = [];
for (const ip of ["2001:db8:0:1::5", "2001:db8:0:1:a:b:c:d", "2001:0db8::1:0:0:0:9", "2001:db8:0:2::5", "2001:db8::1"])
  await ask("/ghcr.io/v2/a/manifests/1", { headers: { "cf-connecting-ip": ip } });
check(counted.join() === "1,1,1,2,0".split(",").map((n) => `REQUESTS 2001:db8:0:${n}::/64`).join(), "an IPv6 client is counted by its /64");
counted = [];
await ask("/ghcr.io/v2/a/manifests/1", { origin: "" });
await ask("/ghcr.io/v2/a/manifests/1", { method: "POST" });
await ask("/");
check(counted.length === 3, "refused requests are counted too");
limited = ["DOCKER_MANIFESTS"];
const over = await ask("/docker.io/v2/library/alpine/manifests/latest");
check(over.status === 429 && over.headers.get("access-control-allow-origin") === ORIGIN && sent.length === 0 &&
  (await ask("/ghcr.io/v2/a/manifests/1")).status === 200, "over DOCKER_MANIFESTS, only docker.io manifests get 429");
limited = ["REQUESTS"];
const statusesOver = [];
for (const [path, o] of [["/ghcr.io/v2/a/blobs/sha256:1"], ["/"], ["/", { method: "POST" }], ["/", { origin: "" }], ["/", { origin: "", method: "OPTIONS" }]])
  statusesOver.push((await ask(path, o)).status);
check(statusesOver.every((s) => s === 429) && sent.length === 0, "over REQUESTS, everything gets 429");
const last = await ask("/ghcr.io/v2/a/blobs/sha256:1");
check(last.headers.get("retry-after") === "60" && /\bretry-after\b/.test(last.headers.get("access-control-expose-headers")), "with how long to wait, which the page may read");
check((await ask("/ghcr.io/v2/a/manifests/1", { method: "OPTIONS" })).status === 204, "but a page's preflight");
limited = [];

// Tokens: a 401 with a Bearer challenge is answered with an anonymous token, which is kept for the repository.
const tokenFor = (u) => /scope=repository%3A([^%]+)/.exec(u)?.[1];
answer = (u, hd) => {
  if (u.startsWith("https://auth.test/")) return Response.json({ token: `t-${tokenFor(u)}`, expires_in: 300 });
  if (hd.authorization === `Bearer t-${new URL(u).pathname.split("/")[2]}`) return new Response("ok");
  return new Response("", { status: 401, headers: { "www-authenticate": 'Bearer realm="https://auth.test/token",service="s"' } });
};
const first = await ask("/ghcr.io/v2/one/manifests/1");
check(first.status === 200 && sent.length === 3 && sent[1].url.startsWith("https://auth.test/token?service=s&scope=repository%3Aone%3Apull") &&
  sent[2].headers.authorization === "Bearer t-one", "a 401 is retried with an anonymous token");
await ask("/ghcr.io/v2/one/blobs/sha256:1");
check(sent.length === 1 && sent[0].headers.authorization === "Bearer t-one", "and the token is kept for the repository");
await ask("/ghcr.io/v2/one/blobs/b/manifests/1");
check(!sent[0].headers.authorization, "a repository whose name has /blobs/ in it is another repository");
for (let i = 0; i < 500; i++) await ask(`/ghcr.io/v2/r${i}/manifests/1`);
await ask("/ghcr.io/v2/one/manifests/1");
check(sent.length === 3, "the oldest token goes past 500 repositories");

// Redirects: followed without the token, only to https, and not without a Location.
answer = (u, hd) => {
  if (u === "https://ghcr.io/v2/a/blobs/sha256:1") return new Response("", { status: 307, headers: { location: "https://blobs.test/x" } });
  if (u === "https://ghcr.io/v2/a/blobs/sha256:2") return new Response("", { status: 302, headers: { location: "http://blobs.test/x" } });
  if (u === "https://ghcr.io/v2/a/blobs/sha256:3") return new Response("", { status: 302 });
  return new Response(hd.authorization ? "token" : "blob");
};
const blob = await ask("/ghcr.io/v2/a/blobs/sha256:1", { headers: { range: "bytes=0-" } });
check((await blob.text()) === "blob" && sent[1].url === "https://blobs.test/x" && sent[1].headers.range === "bytes=0-", "a redirect is followed without the token");
check((await ask("/ghcr.io/v2/a/blobs/sha256:2")).status === 302 && sent.length === 1, "not to http");
check((await ask("/ghcr.io/v2/a/blobs/sha256:3")).status === 302 && sent.length === 1, "nor without a Location");

if (fails.length) {
  console.log(`\nFAILED: ${fails.join("; ")}`);
  process.exit(1);
}
