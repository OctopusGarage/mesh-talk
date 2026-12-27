-- Same participant DB as the original. Discussions survive reader eviction.
CREATE TABLE IF NOT EXISTS forum_discussion (
    account BLOB NOT NULL, grant_id BLOB NOT NULL, author BLOB NOT NULL, post BLOB NOT NULL,
    proof BLOB NOT NULL, conflict BLOB, withdrawal BLOB,
    likes INTEGER NOT NULL DEFAULT 0, gaps INTEGER NOT NULL DEFAULT 0,
    used INTEGER NOT NULL DEFAULT 0, reserved INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(account,grant_id), UNIQUE(account,author,post)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS forum_consent (
    account BLOB NOT NULL, device BLOB NOT NULL, grant_id BLOB NOT NULL,
    participate INTEGER NOT NULL, advertise INTEGER NOT NULL, carry INTEGER NOT NULL,
    PRIMARY KEY(account,device,grant_id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS forum_offers ON forum_consent(account,device,grant_id) WHERE advertise=1;
CREATE TABLE IF NOT EXISTS forum_usage (
    account BLOB PRIMARY KEY, used INTEGER NOT NULL, reserved INTEGER NOT NULL
) WITHOUT ROWID;

-- seq orders durable local publication work only. Identity and ancestry
-- always come from the signed header. Retain intent outcomes across restarts.
CREATE TABLE IF NOT EXISTS forum_action (
    seq INTEGER PRIMARY KEY, account BLOB NOT NULL, grant_id BLOB NOT NULL, actor BLOB NOT NULL,
    id BLOB NOT NULL, header BLOB NOT NULL, kind INTEGER NOT NULL, link BLOB, body TEXT,
    intent BLOB, input_hash BLOB, state INTEGER NOT NULL, head INTEGER NOT NULL DEFAULT 0,
    deleted INTEGER NOT NULL DEFAULT 0, UNIQUE(account,id), UNIQUE(account,intent)
);
CREATE INDEX IF NOT EXISTS forum_changes ON forum_action(account,grant_id,actor,seq) WHERE state=1;
CREATE INDEX IF NOT EXISTS forum_heads ON forum_action(account,grant_id,actor,id) WHERE head=1;
CREATE INDEX IF NOT EXISTS forum_pending ON forum_action(account,grant_id,actor) WHERE state=0;
CREATE INDEX IF NOT EXISTS forum_comments ON forum_action(account,grant_id,id) WHERE kind=2 AND state=1;
CREATE TABLE IF NOT EXISTS forum_edge (
    account BLOB NOT NULL, parent BLOB NOT NULL, child BLOB NOT NULL,
    PRIMARY KEY(account,parent,child)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS forum_predecessors ON forum_edge(account,child,parent);
CREATE TABLE IF NOT EXISTS forum_actor (
    account BLOB NOT NULL, grant_id BLOB NOT NULL, actor BLOB NOT NULL,
    liked INTEGER NOT NULL DEFAULT 0, gap INTEGER NOT NULL DEFAULT 0,
    used INTEGER NOT NULL DEFAULT 0, reserved INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(account,grant_id,actor)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS forum_journal (
    account BLOB NOT NULL, grant_id BLOB NOT NULL, ordinal INTEGER NOT NULL,
    prefix BLOB NOT NULL, id BLOB NOT NULL,
    PRIMARY KEY(account,grant_id,ordinal)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS forum_progress (
    account BLOB NOT NULL, grant_id BLOB NOT NULL, source BLOB NOT NULL,
    ordinal INTEGER NOT NULL, prefix BLOB NOT NULL,
    PRIMARY KEY(account,grant_id,source)
) WITHOUT ROWID;

-- Direct exchanges never reuse linked-device progress. Checkpoints are
-- disposable and the signed graph remains the authority on replay.
CREATE TABLE IF NOT EXISTS forum_peer_cursor (
    seq INTEGER PRIMARY KEY, account BLOB NOT NULL, grant_id BLOB NOT NULL,
    actor BLOB NOT NULL, device BLOB NOT NULL, ordinal INTEGER NOT NULL, prefix BLOB NOT NULL,
    UNIQUE(account,grant_id,actor,device)
);
CREATE INDEX IF NOT EXISTS forum_cursor_age ON forum_peer_cursor(account,seq);
CREATE TRIGGER IF NOT EXISTS forum_peer_coverage AFTER DELETE ON forum_action
BEGIN
    DELETE FROM forum_peer_cursor WHERE account=OLD.account AND grant_id=OLD.grant_id;
END;
CREATE INDEX IF NOT EXISTS forum_delete_proof ON forum_action(account,grant_id,actor,link,id)
    WHERE state=1 AND kind=3;
CREATE INDEX IF NOT EXISTS forum_latest_control ON forum_action(account,grant_id,actor,kind,seq)
    WHERE state=1 AND kind IN (0,3);
CREATE INDEX IF NOT EXISTS forum_participation ON forum_consent(account,device,grant_id)
    WHERE participate=1 OR carry=1;
CREATE INDEX IF NOT EXISTS forum_export_id ON forum_journal(account,grant_id,id);
CREATE INDEX IF NOT EXISTS forum_actor_usage ON forum_actor(account,actor,used,reserved);

-- Charge new retained bytes once, to the authenticated supplying account.
-- Different actor streams and different devices share that sender's budget.
CREATE TABLE IF NOT EXISTS forum_sender_usage (
    account BLOB NOT NULL, sender BLOB NOT NULL, used INTEGER NOT NULL,
    PRIMARY KEY(account,sender)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS forum_visible_votes ON forum_actor(account,grant_id,actor)
    WHERE liked=1 OR gap=1;
