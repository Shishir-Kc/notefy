//! Downloading shared notes into the app, and sending edits back as reviews the owner accepts or rejects.
//! Only reached with a valid token (index.ts), so only by people who used an invitation code.
import { bucket, sameSecret } from "./b2.ts";
import { exposed, expired, findShare, ID_CHARS, random, sha256, type Share } from "./share.ts";

/** Largest review (the whole request). A D1 row holds at most 2 MB. */
const MAX_REVIEW = 500_000;

/** Null if the address isn't one of these routes. */
export async function downloads(request: Request, env: Env, user: string, url: URL): Promise<Response | null> {
	const [, , id, what, ...rest] = url.pathname.split("/"); // /shares/<id>/<what>/<path>
	if (id === "reviews") return reviews(request, env, user, url, what);
	if (what !== "files" && what !== "review") return null;
	let rel: string;
	try {
		rel = decodeURIComponent(rest.join("/"));
	} catch {
		return new Response("bad path", { status: 400 });
	}
	const share = await findShare(env, id);
	if (!share) return new Response("not found", { status: 404 });
	if (expired(share)) return new Response("link expired", { status: 410 });
	if (share.code && !(await sameSecret((request.headers.get("x-code") ?? "").trim().toUpperCase(), share.code)))
		return new Response("wrong access code", { status: 403 });
	if (rel && !exposed(share, rel)) return new Response("not found", { status: 404 });

	const root = `${share.user}/${share.vault}/`;
	if (what === "review") {
		if (!rel) return new Response("bad path", { status: 400 });
		if (share.edit !== true) return new Response("the owner doesn't allow edits", { status: 405 });
		return review(request, env, user, share, rel);
	}
	if (request.method !== "GET") return new Response("method not allowed", { status: 405 });
	const b2 = bucket(env);
	if (!rel) {
		const files = share.path ? [share.path] : (await b2.list(root)).map((k) => k.slice(root.length)).filter((f) => exposed(share, f));
		return Response.json({ vault: share.vault, path: share.path, edit: share.edit === true, files });
	}
	const r = await b2.get(root + rel);
	if (r.status === 404) return new Response("not found", { status: 404 });
	if (!r.ok) throw new Error(`B2 get failed: ${r.status}`);
	return new Response(r.body, { headers: { "content-type": "application/octet-stream", "x-mtime": r.headers.get("x-amz-meta-mtime") ?? "" } });
}

/** POST {text, message, base}: keeps a proposed version of the shared note `rel` for its owner. */
async function review(request: Request, env: Env, user: string, share: Share, rel: string): Promise<Response> {
	if (request.method !== "POST") return new Response("method not allowed", { status: 405 });
	const len = Number(request.headers.get("content-length"));
	if (!(len > 0)) return new Response("Content-Length required", { status: 411 });
	if (len > MAX_REVIEW) return new Response("too large", { status: 413 });
	const b = await request.json<Record<string, unknown> | null>().catch(() => null);
	if (typeof b?.text !== "string" || typeof b.message !== "string" || typeof b.base !== "string" || b.message.length > 500 || b.base.length > 20)
		return new Response("bad review", { status: 400 });
	if (!rel.toLowerCase().endsWith(".md")) return new Response("only notes", { status: 400 });
	const head = await bucket(env).get(`${share.user}/${share.vault}/${rel}`, "HEAD");
	if (head.status === 404) return new Response("not found", { status: 404 }); // only existing notes can be reviewed
	if (!head.ok) throw new Error(`B2 head failed: ${head.status}`);
	await env.DB.prepare(
		"INSERT OR REPLACE INTO reviews (id, owner, vault, path, reviewer, message, text, base, created) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
	)
		.bind(random(22, ID_CHARS), share.user, share.vault, rel, user, b.message, b.text, b.base, Math.floor(Date.now() / 1000))
		.run();
	return new Response(null, { status: 204 });
}

/** The owner's side: GET /shares/reviews?vault= lists what is waiting, DELETE /shares/reviews/<id> removes one. */
async function reviews(request: Request, env: Env, user: string, url: URL, id: string | undefined): Promise<Response> {
	if (request.method === "GET" && !id) {
		// shortcut: the 20 oldest, texts included; the rest show up as these are dealt with
		const { results } = await env.DB.prepare(
			"SELECT id, reviewer, path, message, text, base, created FROM reviews WHERE owner = ? AND vault = ? ORDER BY created LIMIT 20",
		)
			.bind(user, url.searchParams.get("vault") ?? "")
			.all<{ reviewer: string }>();
		// `by` tells reviewers apart whatever name they give, without showing their id
		return Response.json(
			await Promise.all(results.map(async ({ reviewer, ...r }) => ({ ...r, by: (await sha256(`${user}:${reviewer}`)).slice(0, 6) }))),
		);
	}
	if (request.method === "DELETE" && id) {
		await env.DB.prepare("DELETE FROM reviews WHERE id = ? AND owner = ?").bind(id, user).run();
		return new Response(null, { status: 204 });
	}
	return new Response("method not allowed", { status: 405 });
}
