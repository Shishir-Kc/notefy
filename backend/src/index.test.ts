// Run with `npm test` (Node strips the TypeScript types).
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { test } from "node:test";
import { authorize, redeem } from "./auth.ts";
import { toKey } from "./b2.ts";
import worker from "./index.ts";
import { wikilinks } from "./share.ts";

test("toKey keeps the vault hierarchy and rejects unsafe paths", () => {
	assert.deepEqual(toKey("/files/work/projects/My%20Note.md"), { key: "work/projects/My Note.md", list: false });
	assert.deepEqual(toKey("/files/work/projects/"), { key: "work/projects/", list: true });
	assert.deepEqual(toKey("/files/work/"), { key: "work/", list: true });
	for (const bad of ["/files/", "/files/a//b", "/files/a/../b", "/files/a/%2E%2E/b", "/files/a\\b", "/files/%E0%A4%A", "/other/a"])
		assert.equal(toKey(bad), null, bad);
});

test("wikilinks resolve by vault path, then by file name, like the app", () => {
	const notes = ["Ideas.md", "Projects/Ideas.md", "Projects/Big plan.md"];
	assert.equal(wikilinks("see [[Projects/Ideas]]", notes, "x"), "see [Projects/Ideas](</s/x/Projects/Ideas.md>)");
	assert.equal(wikilinks("[[big plan|the plan]]", notes, "x"), "[the plan](</s/x/Projects/Big%20plan.md>)");
	assert.equal(wikilinks("[[Missing]]", notes, "x"), "Missing");
});

/** The little of D1 that the Worker uses, on real SQLite with the real migrations. */
function fakeD1() {
	const sql = new DatabaseSync(":memory:");
	for (const m of ["0001_invites", "0002_reviews"]) sql.exec(readFileSync(new URL(`../migrations/${m}.sql`, import.meta.url), "utf8"));
	const prepare = (q: string) => ({
		bind: (...args: (string | number)[]) => ({
			run: () => ({ meta: { changes: Number(sql.prepare(q).run(...args).changes) } }),
			all: async () => ({ results: sql.prepare(q).all(...args) }),
			first: async (col: string) => sql.prepare(q).get(...args)?.[col] ?? null,
		}),
	});
	const db = { prepare, batch: async (all: { run(): unknown }[]) => all.map((s) => s.run()) };
	const addCode = (code: string, expires: number) =>
		sql.prepare("INSERT INTO invites (code_hash, expires) VALUES (?, ?)").run(createHash("sha256").update(code).digest("hex"), expires);
	return { db: db as unknown as D1Database, addCode };
}

test("an invitation code works once, gives a token for its own user, and expires", async () => {
	const { db, addCode } = fakeD1();
	const now = Math.floor(Date.now() / 1000);
	addCode("ABCD2345ABCD2345", now + 60);
	addCode("WXYZ2345ABCD2345", now + 60);
	addCode("PAST2345ABCD2345", now - 1);
	const who = (auth: string) => authorize(new Request("https://x", { headers: { authorization: auth } }), db);

	const a = await redeem(db, " abcd-2345-abcd-2345 "); // typed by hand
	assert.match(a ?? "", /^[\w-]{43}$/);
	assert.equal(await redeem(db, "ABCD2345ABCD2345"), null); // used
	assert.equal(await redeem(db, "PAST2345ABCD2345"), null); // expired
	assert.equal(await redeem(db, "NOPE"), null);
	assert.equal(await redeem(db, ""), null);

	const b = await redeem(db, "WXYZ2345ABCD2345");
	const [ua, ub] = [await who(`Bearer ${a}`), await who(`Bearer ${b}`)];
	assert.ok(ua && ub && ua !== ub);
	for (const bad of ["", "Bearer ", `Bearer ${"x".repeat(43)}`, `${a}`]) assert.equal(await who(bad), null, bad);
});

test("downloads need an invited user and the link's rules; reviews only reach the owner", async () => {
	Object.assign(crypto.subtle, { timingSafeEqual: (a: ArrayBuffer, b: ArrayBuffer) => Buffer.from(a).equals(Buffer.from(b)) }); // Workers only
	const { db, addCode } = fakeD1();
	const tokens: string[] = [];
	for (const c of ["OWNER", "FRIEND", "OTHER"]) {
		addCode(c, Math.floor(Date.now() / 1000) + 60);
		tokens.push((await redeem(db, c))!);
	}
	const [owner, friend, other] = tokens;
	const user = await authorize(new Request("https://x", { headers: { authorization: `Bearer ${owner}` } }), db);
	const share = { user, vault: "V", path: "", edit: true, code: "", expires: 0 };
	const links: Record<string, object> = {
		"share:all": share,
		"share:one": { ...share, path: "a.md", code: "SECRET22" },
		"share:read": { ...share, edit: false },
		"share:bare": { ...share, edit: undefined },
		"share:old": { ...share, expires: 1 },
	};
	const objects: Record<string, string> = { "V/a.md": "a", "V/sub/b.md": "b", "V/.notefy/x.md": "hidden", "V/p.png": "img", "V/s.pdf": "pdf" };
	const realFetch = globalThis.fetch;
	globalThis.fetch = (async (input: RequestInfo, init?: RequestInit) => {
		const r = new Request(input, init);
		const u = new URL(r.url);
		assert.ok(["GET", "HEAD"].includes(r.method), "nothing may be written to the owner's files");
		if (u.searchParams.has("prefix")) return new Response(Object.keys(objects).map((k) => `<Key>${user}/${k}</Key>`).join(""));
		const text = objects[u.pathname.replace(`/bucket/${user}/`, "")];
		return text === undefined ? new Response("", { status: 404 }) : new Response(r.method === "HEAD" ? null : text, { headers: { "x-amz-meta-mtime": "7" } });
	}) as typeof fetch;
	const env = {
		DB: db,
		SHARES: { getWithMetadata: async (k: string) => ({ metadata: links[k] ?? null }) },
		B2_ENDPOINT: "https://s3.eu.backblazeb2.com",
		B2_BUCKET: "bucket",
		B2_KEY_ID: "k",
		B2_APP_KEY: "s",
	} as unknown as Env;
	const call = (token: string, path: string, method = "GET", body?: object, code = "") => {
		const json = body && JSON.stringify(body);
		const headers = { authorization: `Bearer ${token}`, "x-code": code, ...(json ? { "content-length": String(Buffer.byteLength(json)) } : {}) };
		return worker.fetch!(new Request(`https://x/shares/${path}`, { method, headers, body: json }) as never, env, {} as never);
	};
	const status = async (...a: Parameters<typeof call>) => (await call(...a)).status;
	const waiting = async (token: string) => (await call(token, "reviews?vault=V")).json() as Promise<{ id: string; by: string; path: string; text: string; base: string }[]>;
	try {
		for (const t of ["", "x".repeat(43)]) assert.equal(await status(t, "all/files/a.md"), 401);
		assert.deepEqual(((await (await call(friend, "all/files/")).json()) as { files: string[] }).files, ["a.md", "sub/b.md", "p.png", "s.pdf"]);
		const file = await call(friend, "all/files/sub/b.md");
		assert.deepEqual([await file.text(), file.headers.get("x-mtime")], ["b", "7"]);
		assert.equal(await status(friend, "all/files/.notefy/x.md"), 404);
		assert.equal(await status(friend, "all/files/%2E%2E%2Fa.md"), 404);
		assert.equal(await status(friend, "old/files/a.md"), 410);
		assert.equal(await status(friend, "gone/files/a.md"), 404);
		assert.equal(await status(friend, "one/files/a.md"), 403);
		assert.equal(await status(friend, "one/files/a.md", "GET", undefined, "secret22"), 200);
		assert.equal(await status(friend, "one/files/sub/b.md", "GET", undefined, "SECRET22"), 404);

		// on the web: read only, and no files to open or save
		const web = async (path: string, init?: RequestInit) => worker.fetch!(new Request(`https://x/s/all/${path}`, init) as never, env, {} as never);
		assert.match(await (await web("a.md?edit")).text(), /user-select:none/);
		assert.doesNotMatch(await (await web("a.md?edit")).text(), /textarea/);
		assert.equal((await web("a.md", { method: "POST", body: new URLSearchParams({ text: "x" }) })).status, 403);
		assert.equal((await web("s.pdf")).status, 404);
		assert.equal((await web("p.png")).status, 404);
		assert.equal((await web("p.png", { headers: { "sec-fetch-dest": "image" } })).status, 200);

		const body = { text: "mine", message: "hi", base: "7" };
		assert.equal(await status("", "all/review/a.md", "POST", body), 401);
		assert.equal(await status(friend, "one/review/a.md", "POST", body), 403);
		// without "Allow editing": download yes, review no
		for (const l of ["read", "bare"]) {
			assert.equal(await status(friend, `${l}/files/a.md`), 200);
			assert.equal(await status(friend, `${l}/review/a.md`, "POST", body), 405);
		}
		assert.deepEqual(await waiting(owner), []);
		assert.equal(await status(friend, "all/review/new.md", "POST", body), 404);
		assert.equal(await status(friend, "all/review/a.md", "POST", { ...body, text: "x".repeat(500_000) }), 413);
		assert.equal(await status(friend, "all/review/a.md", "POST", { text: 1 }), 400);
		assert.equal(await status(friend, "all/review/a.md", "POST", { ...body, text: "first" }), 204);
		const [first] = await waiting(owner);
		assert.equal(await status(friend, "all/review/a.md", "POST", body), 204); // replaces it
		assert.deepEqual(await waiting(friend), []);
		assert.equal(await status(owner, `reviews/${first.id}`, "DELETE"), 204); // the replaced one: the new one stays
		const [r, ...more] = await waiting(owner);
		assert.match(r.by, /^[0-9a-f]{6}$/);
		assert.deepEqual([r.path, r.text, r.base, more.length], ["a.md", "mine", "7", 0]);
		await call(other, `reviews/${r.id}`, "DELETE");
		assert.equal((await waiting(owner)).length, 1);
		await call(owner, `reviews/${r.id}`, "DELETE");
		assert.equal((await waiting(owner)).length, 0);
	} finally {
		globalThis.fetch = realFetch;
	}
});
