// The shared page, live: the server sends the note's new HTML while its owner types (backend/src/live.ts),
// and what was added is typed out here.
const article = document.querySelector("article");
const still = matchMedia("(prefers-reduced-motion: reduce)");
const caret = document.createElement("span");
caret.className = "caret";
/** Ends the running animation, leaving exactly what the server sent. */
let finish = () => {};
let idle;

/** The texts to type: not inside formulas, which are drawn as a whole. */
function texts(nodes) {
	const out = [];
	const walk = (n) => {
		if (n.nodeType === Node.TEXT_NODE) out.push(n);
		else if (!n.classList?.contains("katex")) n.childNodes.forEach(walk);
	};
	nodes.forEach(walk);
	return out;
}

/** How many items `a` and `b` have in common from the start (or the end), at most `max`. */
function common(a, b, max, same, fromEnd) {
	let n = 0;
	while (n < max && same(a[fromEnd ? a.length - 1 - n : n], b[fromEnd ? b.length - 1 - n : n])) n++;
	return n;
}

function show(html) {
	finish();
	const next = document.createElement("template");
	next.innerHTML = html;
	const old = [...article.childNodes];
	const now = [...next.content.childNodes];
	const least = Math.min(old.length, now.length);
	const equal = (x, y) => x.isEqualNode(y);
	const head = common(old, now, least, equal, false);
	const tail = common(old, now, least - head, equal, true);
	const gone = old.slice(head, old.length - tail);
	const fresh = now.slice(head, now.length - tail);
	if (!gone.length && !fresh.length) return;

	const is = (x, y) => x === y;
	const before = texts(gone).map((t) => t.data).join("");
	const nodes = texts(fresh);
	const after = nodes.map((t) => t.data).join("");
	const short = Math.min(before.length, after.length);
	const from = common(before, after, short, is, false);
	const to = after.length - common(before, after, short - from, is, true);
	const place = old[old.length - tail] ?? null;
	gone.forEach((n) => n.remove());
	fresh.forEach((n) => article.insertBefore(n, place));
	if (still.matches) return;

	// cut out what is new, to give it back letter by letter
	const parts = [];
	let at = 0;
	for (const node of nodes) {
		const start = Math.max(from - at, 0);
		const end = Math.min(to - at, node.length);
		at += node.length;
		if (start >= end) continue;
		const part = start ? node.splitText(start) : node;
		if (end - start < part.length) part.splitText(end - start);
		parts.push({ node: part, text: part.data });
		part.data = "";
	}
	const parents = parts.map((p) => p.node.parentNode);
	let frame;
	finish = () => {
		finish = () => {};
		cancelAnimationFrame(frame);
		clearTimeout(idle);
		caret.remove();
		for (const p of parts) p.node.data = p.text;
		for (const p of parents) p.normalize();
	};
	const count = to - from;
	const time = Math.min(count * 40, 350); // done when the next update comes
	const began = performance.now();
	const step = (t) => {
		let left = time ? Math.ceil(count * Math.min(Math.max(t - began, 0) / time, 1)) : count;
		const done = left >= count;
		for (const p of parts) {
			p.node.data = p.text.slice(0, left);
			if (left > 0 || p === parts[0]) p.node.after(caret);
			left = Math.max(left - p.text.length, 0);
		}
		if (!done) frame = requestAnimationFrame(step);
	};
	frame = requestAnimationFrame(step);
	idle = setTimeout(() => finish(), 3000);
}

let wait = 1000;
let again = false;
function connect() {
	const ws = new WebSocket(location.href.replace(/^http/, "ws").replace(/#.*/, ""));
	ws.onopen = async () => {
		wait = 1000;
		if (again) {
			// what was missed meanwhile
			const r = await fetch(location.href).catch(() => null);
			const page = r?.ok && new DOMParser().parseFromString(await r.text(), "text/html").querySelector("article");
			if (page) show(page.innerHTML);
		}
		again = true;
	};
	ws.onmessage = (e) => show(e.data);
	ws.onclose = () => {
		setTimeout(connect, wait);
		wait = Math.min(wait * 2, 60_000);
	};
}
connect();
