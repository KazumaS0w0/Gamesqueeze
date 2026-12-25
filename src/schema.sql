CREATE TABLE games(id TEXT PRIMARY KEY, root BLOB NOT NULL UNIQUE, title TEXT NOT NULL,
 aliases TEXT NOT NULL, build TEXT, baseline_build TEXT, generation INTEGER NOT NULL DEFAULT 0,
 scanned INTEGER, status TEXT NOT NULL);
CREATE TABLE files(game TEXT NOT NULL REFERENCES games(id), fid TEXT NOT NULL, rel BLOB NOT NULL,
 logical INTEGER NOT NULL, allocated INTEGER, mtime INTEGER NOT NULL, provider TEXT NOT NULL,
 method TEXT, owned INTEGER NOT NULL DEFAULT 0, baseline TEXT, generation INTEGER NOT NULL,
 PRIMARY KEY(game,fid));
CREATE TABLE jobs(id INTEGER PRIMARY KEY, game TEXT NOT NULL REFERENCES games(id), batch TEXT NOT NULL,
 action TEXT NOT NULL, drive_label TEXT, method TEXT, state TEXT NOT NULL, started INTEGER NOT NULL, ended INTEGER,
 before_bytes INTEGER, after_bytes INTEGER, reason TEXT);
CREATE TABLE events(id INTEGER PRIMARY KEY, job INTEGER NOT NULL REFERENCES jobs(id),
 at INTEGER NOT NULL, fid TEXT, state TEXT NOT NULL, detail TEXT NOT NULL);
CREATE INDEX events_job ON events(job,id);
CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE samples(game TEXT NOT NULL REFERENCES games(id), fingerprint TEXT NOT NULL,
 method TEXT NOT NULL, covered INTEGER NOT NULL, estimate INTEGER NOT NULL,
 PRIMARY KEY(game,fingerprint,method));
PRAGMA user_version=1;
CREATE TABLE manual(root BLOB PRIMARY KEY NOT NULL);
