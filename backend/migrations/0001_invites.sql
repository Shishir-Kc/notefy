-- Single-use invitation codes and the users they created. Only hashes: a leaked database opens nothing.
CREATE TABLE invites (code_hash TEXT PRIMARY KEY, expires INTEGER NOT NULL, user TEXT);
CREATE TABLE users (id TEXT PRIMARY KEY, token_hash TEXT NOT NULL UNIQUE, created INTEGER NOT NULL);
