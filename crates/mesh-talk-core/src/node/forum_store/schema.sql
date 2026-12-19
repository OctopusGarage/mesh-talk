CREATE TABLE IF NOT EXISTS nearby_forum_sharing (
    account BLOB NOT NULL CHECK(length(account)=32),
    device BLOB NOT NULL CHECK(length(device)=32),
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    PRIMARY KEY(account,device)
) WITHOUT ROWID;

-- A legacy sharing write restores its original LAN-only meaning, including
-- when an older executable pauses and later re-enables the same profile.
CREATE TABLE IF NOT EXISTS nearby_forum_routed_sharing (
    account BLOB NOT NULL,
    device BLOB NOT NULL,
    PRIMARY KEY(account, device)
) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS nearby_forum_forget_routed
AFTER DELETE ON nearby_forum_sharing BEGIN
    DELETE FROM nearby_forum_routed_sharing WHERE account=OLD.account AND device=OLD.device;
END;
CREATE TRIGGER IF NOT EXISTS nearby_forum_reset_routed
AFTER UPDATE OF enabled ON nearby_forum_sharing BEGIN
    DELETE FROM nearby_forum_routed_sharing WHERE account=NEW.account AND device=NEW.device;
END;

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

-- Saved copies outlive the ordinary reader cache and author withdrawals.
CREATE TABLE IF NOT EXISTS nearby_forum_favorite (
    account BLOB NOT NULL,
    author BLOB NOT NULL,
    id BLOB NOT NULL,
    source BLOB NOT NULL,
    device_id TEXT NOT NULL,
    latest BLOB NOT NULL,
    revision INTEGER NOT NULL,
    withdrawn INTEGER NOT NULL,
    saved BLOB,
    note TEXT NOT NULL DEFAULT '',
    body TEXT,
    PRIMARY KEY(account,author,id),
    CHECK ((saved IS NULL)=(body IS NULL))
);
CREATE INDEX IF NOT EXISTS nearby_forum_favorite_source
    ON nearby_forum_favorite(account,source,withdrawn);

-- A profile retains signed causal metadata. Only unresolved heads retain bodies.
CREATE TABLE IF NOT EXISTS nearby_forum_op (
    ordinal INTEGER PRIMARY KEY,
    account BLOB NOT NULL,
    device BLOB NOT NULL,
    id BLOB NOT NULL,
    hash BLOB NOT NULL,
    proof BLOB NOT NULL,
    digest BLOB NOT NULL CHECK(length(digest)=32),
    body_charge INTEGER NOT NULL,
    body TEXT,
    head INTEGER NOT NULL,
    withdrawn INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    UNIQUE(account,device,hash)
);
CREATE INDEX IF NOT EXISTS nearby_forum_op_post ON nearby_forum_op(account,device,id,head,withdrawn DESC,revision DESC,digest DESC,hash DESC);
CREATE INDEX IF NOT EXISTS nearby_forum_op_cursor ON nearby_forum_op(account,device,ordinal);

CREATE TABLE IF NOT EXISTS nearby_forum_legacy (
    account BLOB NOT NULL,
    device BLOB NOT NULL,
    id BLOB NOT NULL,
    PRIMARY KEY(account,device,id)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS nearby_forum_sync_cursor (
    account BLOB NOT NULL,
    device BLOB NOT NULL,
    source BLOB NOT NULL,
    ordinal INTEGER NOT NULL,
    hash BLOB NOT NULL CHECK(length(hash)=32),
    PRIMARY KEY(account,device,source)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS nearby_forum_op_budget (
    account BLOB NOT NULL,
    device BLOB NOT NULL,
    records INTEGER NOT NULL,
    metadata INTEGER NOT NULL,
    bodies INTEGER NOT NULL,
    PRIMARY KEY(account,device)
) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS nearby_forum_op_added AFTER INSERT ON nearby_forum_op BEGIN
    INSERT INTO nearby_forum_op_budget VALUES(NEW.account,NEW.device,1,length(NEW.proof)+192,NEW.body_charge)
    ON CONFLICT(account,device) DO UPDATE SET records=records+1,
        metadata=metadata+excluded.metadata, bodies=bodies+excluded.bodies;
END;
CREATE TRIGGER IF NOT EXISTS nearby_forum_op_charged AFTER UPDATE OF body_charge ON nearby_forum_op BEGIN
    UPDATE nearby_forum_op_budget SET bodies=bodies+NEW.body_charge-OLD.body_charge
    WHERE account=NEW.account AND device=NEW.device;
END;

-- Hydrating an already-known head appends another export change for that exact proof.
CREATE TABLE IF NOT EXISTS nearby_forum_export (
    ordinal INTEGER PRIMARY KEY,
    account BLOB NOT NULL,
    device BLOB NOT NULL,
    hash BLOB NOT NULL,
    prefix BLOB NOT NULL CHECK(length(prefix)=32)
);
CREATE INDEX IF NOT EXISTS nearby_forum_export_cursor ON nearby_forum_export(account,device,ordinal);
CREATE TRIGGER IF NOT EXISTS nearby_forum_export_added AFTER INSERT ON nearby_forum_export BEGIN
    UPDATE nearby_forum_op_budget SET metadata=metadata+192
    WHERE account=NEW.account AND device=NEW.device;
END;

-- Private Moments never enter the public author catalog or replica stream.
CREATE TABLE IF NOT EXISTS personal_moment(
 owner TEXT NOT NULL, local TEXT NOT NULL, author TEXT NOT NULL, device TEXT NOT NULL,
 id TEXT NOT NULL, stamp INTEGER NOT NULL, content BLOB NOT NULL,
 PRIMARY KEY(owner,local,author,device,id));
CREATE TABLE IF NOT EXISTS moment_reader(
 owner TEXT NOT NULL, local TEXT NOT NULL, id TEXT NOT NULL, grant_id TEXT NOT NULL,
 PRIMARY KEY(owner,local,grant_id,id)) WITHOUT ROWID;

-- Local-only UI state. Never included in account replicas or public pages.
CREATE TABLE IF NOT EXISTS nearby_forum_draft (
    account BLOB NOT NULL, device BLOB NOT NULL, draft TEXT NOT NULL,
    PRIMARY KEY(account,device)
);
CREATE TABLE IF NOT EXISTS nearby_forum_seen (
    seq INTEGER PRIMARY KEY, account BLOB NOT NULL, device BLOB NOT NULL,
    author TEXT NOT NULL, id BLOB NOT NULL, revision INTEGER NOT NULL,
    UNIQUE(account, device, author, id)
);
CREATE INDEX IF NOT EXISTS nearby_forum_seen_recent ON nearby_forum_seen(account,device,seq DESC);

-- Device-local opt-in. Reader permissions are bound to the exact signed revision.
CREATE TABLE IF NOT EXISTS nearby_forum_carry (
 account BLOB NOT NULL, device BLOB NOT NULL, author BLOB NOT NULL, id BLOB NOT NULL,
 enabled INTEGER NOT NULL DEFAULT 0, summary BLOB, proof BLOB, provider TEXT,
 PRIMARY KEY(account,device,author,id)
);
CREATE INDEX IF NOT EXISTS nearby_forum_carry_enabled ON nearby_forum_carry(account,device,enabled);
CREATE TRIGGER IF NOT EXISTS nearby_forum_forget_carry AFTER DELETE ON nearby_forum_favorite
BEGIN DELETE FROM nearby_forum_carry WHERE account=OLD.account AND author=OLD.author
 AND id=OLD.id AND author<>account; END;

-- Local retry receipts live exactly as long as their published original.
CREATE TABLE IF NOT EXISTS moment_submission(
 owner TEXT NOT NULL, local TEXT NOT NULL, request TEXT NOT NULL, id TEXT NOT NULL,
 PRIMARY KEY(owner,local,request)) WITHOUT ROWID;
-- Only ordering keys, never a substitute for having the body.
CREATE TABLE IF NOT EXISTS moment_eviction(
 owner TEXT NOT NULL, local TEXT NOT NULL, author TEXT NOT NULL, device TEXT NOT NULL,
 id TEXT NOT NULL, stamp INTEGER NOT NULL,
 UNIQUE(owner,local,author,device,id));
