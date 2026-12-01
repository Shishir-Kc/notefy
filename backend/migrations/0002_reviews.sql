-- Edits proposed to the owner of a shared note. One per note and reviewer: sending again replaces it (with a new id).
CREATE TABLE reviews (
	id TEXT PRIMARY KEY, owner TEXT NOT NULL, vault TEXT NOT NULL, path TEXT NOT NULL, reviewer TEXT NOT NULL,
	message TEXT NOT NULL, text TEXT NOT NULL, base TEXT NOT NULL, created INTEGER NOT NULL,
	UNIQUE (owner, vault, path, reviewer)
);
