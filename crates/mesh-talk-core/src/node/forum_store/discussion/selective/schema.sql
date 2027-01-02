-- Never expose selective rows to V1-V3 inventories or linked history.
CREATE TABLE IF NOT EXISTS forum_selective_grant (
    account BLOB NOT NULL, grant_id BLOB NOT NULL, author BLOB NOT NULL, post BLOB NOT NULL,
    proof BLOB NOT NULL, conflict BLOB, withdrawal BLOB,
    used INTEGER NOT NULL DEFAULT 0, reserved INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(account,grant_id), UNIQUE(account,author,post)
) WITHOUT ROWID;

-- These also run when an older executable reopens the same profile.
CREATE TRIGGER IF NOT EXISTS forum_reserved_selective BEFORE INSERT ON forum_discussion
WHEN EXISTS(SELECT 1 FROM forum_selective_grant
 WHERE account=NEW.account AND author=NEW.author AND post=NEW.post)
BEGIN SELECT RAISE(ABORT,'Post already has a selective grant'); END;
CREATE TRIGGER IF NOT EXISTS forum_reserved_legacy BEFORE INSERT ON forum_selective_grant
WHEN EXISTS(SELECT 1 FROM forum_discussion
 WHERE account=NEW.account AND author=NEW.author AND post=NEW.post)
BEGIN SELECT RAISE(ABORT,'Post already has a legacy grant'); END;

CREATE TABLE IF NOT EXISTS forum_selective_consent (
    account BLOB NOT NULL, device BLOB NOT NULL, grant_id BLOB NOT NULL,
    participate INTEGER NOT NULL, advertise INTEGER NOT NULL,
    PRIMARY KEY(account,device,grant_id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS forum_selective_advertised
    ON forum_selective_consent(account,device,grant_id) WHERE advertise=1;
CREATE INDEX IF NOT EXISTS forum_selective_participating
    ON forum_selective_consent(account,device,grant_id) WHERE participate=1;
CREATE TABLE IF NOT EXISTS forum_selective_item (
    account BLOB NOT NULL, grant_id BLOB NOT NULL, id BLOB NOT NULL, actor BLOB NOT NULL,
    header BLOB NOT NULL, parent BLOB, body TEXT, deletion BLOB,
    sender BLOB, cost INTEGER NOT NULL, reserve INTEGER NOT NULL, held INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(account,id), CHECK((body IS NULL)<>(deletion IS NULL))
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS forum_selective_page ON forum_selective_item(account,grant_id,id);
CREATE INDEX IF NOT EXISTS forum_selective_holds ON forum_selective_item(account,grant_id)
    WHERE held=1;
CREATE INDEX IF NOT EXISTS forum_selective_own ON forum_selective_item(account,grant_id,id)
    WHERE actor=account;
CREATE INDEX IF NOT EXISTS forum_selective_children ON forum_selective_item(account,parent,grant_id);
CREATE TABLE IF NOT EXISTS forum_selective_pin (
    account BLOB NOT NULL, device BLOB NOT NULL, grant_id BLOB NOT NULL, id BLOB NOT NULL,
    relay INTEGER NOT NULL,
    PRIMARY KEY(account,device,grant_id,id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS forum_selective_exports ON forum_selective_pin(account,device,grant_id,id)
    WHERE relay=1;
CREATE INDEX IF NOT EXISTS forum_selective_retained ON forum_selective_pin(account,id);
-- One replay receipt per device, independent of the number of choices.
CREATE TABLE IF NOT EXISTS forum_selective_receipt (
    account BLOB NOT NULL, device BLOB NOT NULL, intent BLOB NOT NULL, input_hash BLOB NOT NULL,
    PRIMARY KEY(account,device)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS forum_selective_intent (
    account BLOB NOT NULL, intent BLOB NOT NULL, input_hash BLOB NOT NULL, event BLOB NOT NULL,
    PRIMARY KEY(account,intent)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS forum_selective_journal (
    account BLOB NOT NULL, grant_id BLOB NOT NULL, ordinal INTEGER NOT NULL,
    prefix BLOB NOT NULL, event BLOB NOT NULL, target BLOB NOT NULL,
    PRIMARY KEY(account,grant_id,ordinal)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS forum_selective_progress (
    seq INTEGER PRIMARY KEY, account BLOB NOT NULL, grant_id BLOB NOT NULL, source BLOB NOT NULL,
    ordinal INTEGER NOT NULL, prefix BLOB NOT NULL, UNIQUE(account,grant_id,source)
);
CREATE INDEX IF NOT EXISTS forum_selective_progress_age ON forum_selective_progress(account,seq);
