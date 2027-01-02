-- Optional, private to the third experiment. One profile owns one topic.
-- Slots hold one public index and at most one completed reader comparison.
CREATE TABLE IF NOT EXISTS relay_cache (
    slot INTEGER PRIMARY KEY CHECK (slot IN (0, 1)),
    payload BLOB NOT NULL,
    seal BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS relay_dirty (
    prefix BLOB PRIMARY KEY CHECK(length(prefix)=1)
) WITHOUT ROWID;

-- Mirror the public comment predicate in Store::range. Multiple mutations of
-- the same prefix before the next pull need just one durable invalidation.
CREATE TRIGGER IF NOT EXISTS relay_insert AFTER INSERT ON objects
WHEN NOT new.post AND (new.authored OR new.relay) BEGIN
    INSERT OR IGNORE INTO relay_dirty VALUES(substr(new.id,1,1));
END;
CREATE TRIGGER IF NOT EXISTS relay_visibility AFTER UPDATE OF relay,authored ON objects
WHEN NOT new.post AND (old.authored OR old.relay) != (new.authored OR new.relay) BEGIN
    INSERT OR IGNORE INTO relay_dirty VALUES(substr(new.id,1,1));
END;
CREATE TRIGGER IF NOT EXISTS relay_remove AFTER DELETE ON objects
WHEN NOT old.post AND (old.authored OR old.relay) BEGIN
    INSERT OR IGNORE INTO relay_dirty VALUES(substr(old.id,1,1));
END;
CREATE TRIGGER IF NOT EXISTS relay_terminal AFTER INSERT ON proofs
WHEN NOT new.post AND new.provide BEGIN
    INSERT OR IGNORE INTO relay_dirty VALUES(substr(new.id,1,1));
END;
CREATE TRIGGER IF NOT EXISTS relay_withdraw AFTER INSERT ON proofs
WHEN new.post BEGIN
    DELETE FROM relay_cache;
END;

-- Losing local evidence invalidates the reader's receipt even if the object
-- was never shared. A cache fill or a private pin cannot change the offers.
CREATE TRIGGER IF NOT EXISTS relay_lost_body AFTER DELETE ON objects
WHEN NOT old.post BEGIN
    DELETE FROM relay_cache WHERE slot=1;
END;
CREATE TRIGGER IF NOT EXISTS relay_lost_proof AFTER DELETE ON proofs BEGIN
    DELETE FROM relay_cache;
END;
