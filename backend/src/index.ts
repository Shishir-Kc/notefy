//! Notefy cloud backend: a Worker that stores vault files in Backblaze B2, keyed by user and path inside the vault,
//! and serves share links (see share.ts).
//!
//! Public: POST /invite {code}      swaps an invitation code for a personal token (see auth.ts)
//! App routes need `Authorization: Bearer <token>` and only reach that user's files and links:
//!   PUT    /files/<vault>/<path>   upload (Content-Length required; `x-mtime` = local file time;
//!                                  409 if the file has web edits the app hasn't seen, unless `x-force: 1`)
//!   GET    /files/<vault>/<path>   download (`x-amz-meta-src: web` = edited in the browser)
//!   DELETE /files/<vault>/<path>   delete
//!   GET    /files/<vault>/<dir>/   JSON array of every key under that folder (recursive)
//!   POST /shares, GET /shares?vault=, DELETE /shares/<id>   manage share links
//!   GET /shares/<id>/files/, GET /shares/<id>/files/<path>, POST /shares/<id>/review/<path>   someone else's
//!   share link: download it, send an edit for review (`x-code` = its access code; see download.ts)
//!   GET /shares/reviews?vault=, DELETE /shares/reviews/<id>   edits waiting for this user
//!   POST /shares/<id>/live/<path>?vault=   the note as it is being typed, for the open pages (see live.ts)
//! Public: GET/POST /s/<id>/...     the share viewer; as a WebSocket: that page's live updates
import { authorize, invite } from "./auth.ts";
import { bucket, toKey } from "./b2.ts";
import { downloads } from "./download.ts";
import { live } from "./live.ts";
import { shares, viewer } from "./share.ts";

/** Logs a B2 error and passes its status (and XML error body) back to the client. */
function fail(r: Response, op: string, key: string): Response {
	console.error(JSON.stringify({ op, key, status: r.status }));
	return new Response(r.body, { status: r.status });
}

async function files(request: Request, env: Env, user: string, pathname: string): Promise<Response> {
	const target = toKey(pathname);
	if (!target) return new Response("bad path", { status: 400 });
	const b2 = bucket(env);
	if (target.list) {
		if (request.method !== "GET") return new Response("method not allowed", { status: 405 });
		const keys = await b2.list(`${user}/${target.key}`);
		return Response.json(keys.map((k) => k.slice(user.length + 1)));
	}
	const key = `${user}/${target.key}`;
	switch (request.method) {
		case "GET": {
			const r = await b2.get(key);
			return r.ok ? new Response(r.body, r) : fail(r, "get", key);
		}
		case "DELETE": {
			const r = await b2.delete(key);
			return r.ok ? new Response(null, { status: 204 }) : fail(r, "delete", key);
		}
		case "PUT": {
			const len = Number(request.headers.get("content-length"));
			if (!Number.isSafeInteger(len) || len < 0) return new Response("Content-Length required", { status: 411 });
			if (len > 0 && !request.body) return new Response("missing body", { status: 400 });
			if (request.headers.get("x-force") !== "1") {
				// don't let an app upload silently replace edits made through an editable share link
				const head = await b2.get(key, "HEAD");
				if (head.headers.get("x-amz-meta-src") === "web") return new Response("file has web edits", { status: 409 });
			}
			// B2 needs a known length, so stream through a FixedLengthStream instead of buffering the file.
			const body = len === 0 ? "" : request.body!.pipeThrough(new FixedLengthStream(len));
			const type = request.headers.get("content-type") ?? "application/octet-stream";
			const r = await b2.put(key, body, type, { src: "app", mtime: request.headers.get("x-mtime") ?? "" });
			return r.ok ? new Response(null, { status: 204 }) : fail(r, "put", key);
		}
	}
	return new Response("method not allowed", { status: 405 });
}

export { LiveNote } from "./live.ts";

export default {
	async fetch(request, env): Promise<Response> {
		const url = new URL(request.url);
		try {
			if (url.pathname.startsWith("/s/")) return await viewer(request, env, url);
			if (url.pathname === "/invite") return await invite(request, env, url);
			const user = await authorize(request, env.DB);
			if (!user) return new Response("unauthorized", { status: 401 });
			const r = url.pathname.startsWith("/shares/") ? ((await live(request, env, user, url)) ?? (await downloads(request, env, user, url))) : null;
			if (r) return r;
			if (url.pathname === "/shares" || url.pathname.startsWith("/shares/")) return await shares(request, env, user, url);
			return await files(request, env, user, url.pathname);
		} catch (e) {
			console.error(JSON.stringify({ path: url.pathname, error: String(e) }));
			return new Response("storage error", { status: 502 });
		}
	},
} satisfies ExportedHandler<Env>;
