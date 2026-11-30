// Run with `npm test` (Node strips the TypeScript types).
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { test } from "node:test";
import { authorize, redeem } from "./auth.ts";
import { toKey } from "./b2.ts";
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

/** The little of D1 that auth.ts uses, on real SQLite with the real migration. */
function fakeD1() {
	const sql = new DatabaseSync(":memory:");
	sql.exec(readFileSync(new URL("../migrations/0001_invites.sql", import.meta.url), "utf8"));
	const prepare = (q: string) => ({
		bind: (...args: string[]) => ({
			run: () => ({ meta: { changes: Number(sql.prepare(q).run(...args).changes) } }),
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
