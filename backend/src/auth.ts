//! Who may use the app API: single-use invitation codes are exchanged for a personal token (D1, hashes only).
//! The B2 keys stay in the Worker; a token only reaches its own user's files and links.
import { ID_CHARS, random, sha256 } from "./share.ts";

/** POST /invite {code}: checks the code and returns the user's token and the API addresses. */
export async function invite(request: Request, env: Env, url: URL): Promise<Response> {
	if (request.method !== "POST") return new Response("method not allowed", { status: 405 });
	const ip = request.headers.get("cf-connecting-ip") ?? "";
	if (!(await env.INVITE_LIMIT.limit({ key: ip })).success) return new Response("too many tries", { status: 429 });
	const len = Number(request.headers.get("content-length"));
	if (!(len > 0 && len <= 1000)) return new Response("bad request", { status: 400 });
	const body = await request.json<{ code?: unknown } | null>().catch(() => null);
	const token = typeof body?.code === "string" ? await redeem(env.DB, body.code) : null;
	// same answer for wrong, used and expired codes
	if (!token) return new Response("invalid code", { status: 403 });
	const at = (path: string) => url.origin + path;
	return Response.json(
		{ token, api: { upload: at("/files"), download: at("/files"), shares: at("/shares"), links: at("/s") } },
		{ headers: { "cache-control": "no-store" } },
	);
}

/** Uses up `code` and creates its user. Returns the new token, or null if the code isn't valid (any more). */
export async function redeem(db: D1Database, code: string): Promise<string | null> {
	const hash = await sha256(code.toUpperCase().replace(/[^A-Z0-9]/g, ""));
	const user = crypto.randomUUID();
	const token = random(43, ID_CHARS); // 258 bits
	const now = Math.floor(Date.now() / 1000);
	// one transaction, so a code can't be used twice or be lost without creating its user
	const [, created] = await db.batch([
		db.prepare("UPDATE invites SET user = ?1 WHERE code_hash = ?2 AND user IS NULL AND expires > ?3").bind(user, hash, now),
		db
			.prepare("INSERT INTO users SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM invites WHERE code_hash = ?4 AND user = ?1)")
			.bind(user, await sha256(token), now, hash),
	]);
	return created.meta.changes === 1 ? token : null;
}

/** The user a request's bearer token belongs to. */
export async function authorize(request: Request, db: D1Database): Promise<string | null> {
	const token = request.headers.get("authorization")?.match(/^Bearer ([\w-]{43})$/)?.[1];
	if (!token) return null;
	return db.prepare("SELECT id FROM users WHERE token_hash = ?1").bind(await sha256(token)).first<string>("id");
}
