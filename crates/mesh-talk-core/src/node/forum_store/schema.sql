CREATE TABLE IF NOT EXISTS nearby_forum_sharing (
    account BLOB NOT NULL CHECK(length(account)=32),
    device BLOB NOT NULL CHECK(length(device)=32),
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    PRIMARY KEY(account,device)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS nearby_forum_original (
    ordinal INTEGER PRIMARY KEY,
    account BLOB NOT NULL CHECK(length(account)=32),
    device BLOB NOT NULL CHECK(length(device)=32),
    id BLOB NOT NULL CHECK(length(id)=16),
    revision INTEGER NOT NULL CHECK(revision>0),
    summary BLOB NOT NULL,
    body TEXT,
    charge INTEGER NOT NULL CHECK(charge>0),
    UNIQUE(account,device,id)
);
CREATE INDEX IF NOT EXISTS nearby_forum_recent
    ON nearby_forum_original(account,device,ordinal DESC) WHERE body IS NOT NULL;
CREATE INDEX IF NOT EXISTS nearby_forum_author_charge
    ON nearby_forum_original(account,device,id,charge);

CREATE TABLE IF NOT EXISTS nearby_forum_reader (
    ordinal INTEGER PRIMARY KEY,
    account BLOB NOT NULL CHECK(length(account)=32),
    device BLOB NOT NULL CHECK(length(device)=32),
    device_id TEXT NOT NULL,
    id BLOB NOT NULL CHECK(length(id)=16),
    summary BLOB NOT NULL,
    revision INTEGER NOT NULL CHECK(revision>0),
    withdrawn INTEGER NOT NULL CHECK(withdrawn IN (0,1)),
    body TEXT,
    body_revision INTEGER,
    charge INTEGER NOT NULL CHECK(charge>0),
    accessed INTEGER NOT NULL,
    UNIQUE(account,device,id),
    CHECK((body IS NULL)=(body_revision IS NULL)),
    CHECK(body_revision IS NULL OR (withdrawn=0 AND body_revision BETWEEN 1 AND revision))
);
CREATE INDEX IF NOT EXISTS nearby_forum_reader_id
    ON nearby_forum_reader(account,device_id,id);
CREATE INDEX IF NOT EXISTS nearby_forum_lru
    ON nearby_forum_reader(account,accessed);
CREATE INDEX IF NOT EXISTS nearby_forum_reader_recent
    ON nearby_forum_reader(account,ordinal DESC) WHERE withdrawn=0;
CREATE INDEX IF NOT EXISTS nearby_forum_reader_charge
    ON nearby_forum_reader(account,charge);
