#!/usr/bin/env node
// Makes invitation codes. Only their hashes are stored, so a code can't be shown again later.
// Needs `npx wrangler login` once. Install the command: ln -s "$PWD/invite.mjs" ~/.local/bin/notefy-invite
import { execFileSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { parseArgs } from "node:util";

const HELP = `Usage: notefy-invite [options]

Makes single-use invitation codes and prints one per line.

  -n, --count <1-100>   how many codes (default 1)
  -d, --days <1-365>    how long they stay valid (default 30)
      --forever         never expires (still works only once)
      --local           for the local test server instead of the deployed one
  -h, --help            show this`;

function fail(msg) {
	console.error(`notefy-invite: ${msg}`);
	process.exit(1);
}

let args;
try {
	args = parseArgs({
		options: {
			count: { type: "string", short: "n", default: "1" },
			days: { type: "string", short: "d", default: "30" },
			forever: { type: "boolean", default: false },
			local: { type: "boolean", default: false },
			help: { type: "boolean", short: "h", default: false },
		},
	}).values;
} catch (e) {
	fail(`${e.message}\n\n${HELP}`);
}
if (args.help) {
	console.log(HELP);
	process.exit();
}
/** A whole number from an option; also keeps anything else out of the SQL. */
function number(name, max) {
	const n = /^\d+$/.test(args[name]) ? Number(args[name]) : 0;
	return n >= 1 && n <= max ? n : fail(`--${name} must be a number from 1 to ${max}`);
}
const count = number("count", 100);
const days = number("days", 365);

const chars = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"; // 32, no look-alikes; 16 of them = 80 bits
const codes = Array.from({ length: count }, () => Array.from(randomBytes(16), (b) => chars[b % 32]).join(""));
const expires = args.forever ? 253402300799 : Math.floor(Date.now() / 1000) + days * 86400; // the end of the year 9999
const rows = codes.map((c) => `('${createHash("sha256").update(c).digest("hex")}', ${expires})`);
const sql = `INSERT INTO invites (code_hash, expires) VALUES ${rows.join(", ")}`;
try {
	execFileSync("npx", ["wrangler", "d1", "execute", "DB", args.local ? "--local" : "--remote", "--yes", "--command", sql], {
		cwd: import.meta.dirname,
		stdio: ["ignore", "ignore", "inherit"],
		env: { ...process.env, npm_config_loglevel: "error" },
	});
} catch {
	fail("no codes were saved (is `npx wrangler login` done?)");
}
for (const c of codes) console.log(c.match(/.{4}/g).join("-"));
console.error(`Valid once each, ${args.forever ? "with no end date" : `until ${new Date(expires * 1000).toDateString()}`}.`);
