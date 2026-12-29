//! Live view: while the owner types, the app sends the note's text here and it goes to every open page of the link.
//! Nothing is stored; the saved note is what a page loads.
import { bucket } from "./b2.ts";
import { articleHtml, expired, exposed, findShare } from "./share.ts";

/** Longest note shown live; longer ones still show as saved. */
const MAX_LIVE = 500_000;
/** Note lists of shared vaults (links between notes need them), so typing doesn't list the bucket each time. */
const lists = new Map<string, { at: number; notes: Promise<string[]> }>();

/** The open pages of one note of one link. No `extends DurableObject`: Node's tests import this file. */
export class LiveNote {
	ctx: DurableObjectState;
	constructor(ctx: DurableObjectState) {
		this.ctx = ctx;
	}

	/** A WebSocket = a page; POST = HTML for all of them. Tells how many there are. */
	async fetch(request: Request): Promise<Response> {
		if (request.headers.get("upgrade") === "websocket") {
			const pair = new WebSocketPair();
			this.ctx.acceptWebSocket(pair[1]); // may sleep while pages stay connected
			return new Response(null, { status: 101, webSocket: pair[0] });
		}
		const html = request.method === "POST" ? await request.text() : "";
		const pages = this.ctx.getWebSockets();
		if (html)
			for (const ws of pages) {
				try {
					ws.send(html);
				} catch {} // just closed
			}
		return Response.json({ watching: pages.length });
	}

	webSocketMessage() {} // pages only listen
}

export const liveNote = (env: Env, id: string, file: string) => env.LIVE.get(env.LIVE.idFromName(`${id}/${file}`));

/** POST /shares/<id>/live/<path>?vault= with the note's text, from its owner. Null if it isn't this route. */
export async function live(request: Request, env: Env, user: string, url: URL): Promise<Response | null> {
	const [, , id, what, ...rest] = url.pathname.split("/");
	if (what !== "live") return null;
	if (request.method !== "POST") return new Response("method not allowed", { status: 405 });
	let rel: string;
	try {
		rel = decodeURIComponent(rest.join("/"));
	} catch {
		return new Response("bad path", { status: 400 });
	}
	const share = await findShare(env, id);
	const ours = share && share.user === user && share.vault === url.searchParams.get("vault") && !expired(share);
	if (!ours || !exposed(share, rel) || !rel.toLowerCase().endsWith(".md")) return new Response("not found", { status: 404 });
	const len = Number(request.headers.get("content-length"));
	if (!(len >= 0 && len <= MAX_LIVE)) return new Response("too large", { status: 413 });

	const note = liveNote(env, id, rel);
	const seen = await note.fetch("https://live/");
	if ((await seen.clone().json<{ watching: number }>()).watching === 0) return seen;
	const root = `${share.user}/${share.vault}/`;
	let list = share.path ? { at: 0, notes: Promise.resolve<string[]>([]) } : lists.get(root);
	if (!list || (!share.path && Date.now() - list.at > 60_000)) {
		list = { at: Date.now(), notes: bucket(env).notes(root) };
		list.notes.catch(() => lists.delete(root));
		lists.set(root, list);
	}
	const body = articleHtml(await request.text(), rel, await list.notes, id);
	return note.fetch("https://live/", { method: "POST", body });
}
