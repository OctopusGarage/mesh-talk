-- One fixture profile has one grant. Private saves and cache changes do
-- not change this count. A withdrawal bypasses it and closes the catalog.
CREATE TABLE IF NOT EXISTS relay_size (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    visible INTEGER NOT NULL CHECK(visible>=0)
);
INSERT INTO relay_size
    SELECT 1,(SELECT count(*) FROM objects WHERE NOT post AND (authored OR relay))
            +(SELECT count(*) FROM proofs WHERE NOT post AND provide)
    WHERE NOT EXISTS(SELECT 1 FROM relay_size);
CREATE TRIGGER IF NOT EXISTS size_insert AFTER INSERT ON objects
WHEN NOT new.post AND (new.authored OR new.relay) BEGIN
    UPDATE relay_size SET visible=visible+1;
END;
CREATE TRIGGER IF NOT EXISTS size_visibility AFTER UPDATE OF relay,authored ON objects
WHEN NOT new.post AND (old.authored OR old.relay) != (new.authored OR new.relay) BEGIN
    UPDATE relay_size SET visible=visible+(new.authored OR new.relay)-(old.authored OR old.relay);
END;
CREATE TRIGGER IF NOT EXISTS size_remove AFTER DELETE ON objects
WHEN NOT old.post AND (old.authored OR old.relay) BEGIN
    UPDATE relay_size SET visible=visible-1;
END;
CREATE TRIGGER IF NOT EXISTS size_terminal AFTER INSERT ON proofs
WHEN NOT new.post AND new.provide BEGIN
    UPDATE relay_size SET visible=visible+1;
END;

-- Positive local evidence only. No supplier ID, authorization or last-seen time.
CREATE TABLE IF NOT EXISTS relay_sets (
    seq INTEGER PRIMARY KEY,
    root BLOB UNIQUE NOT NULL CHECK(length(root)=32),
    parts BLOB CHECK(length(parts)<=16400),
    check_sum BLOB NOT NULL CHECK(length(check_sum)=32)
);
CREATE TRIGGER IF NOT EXISTS sets_lost_body AFTER DELETE ON objects
WHEN NOT old.post BEGIN
    DELETE FROM relay_sets;
END;
CREATE TRIGGER IF NOT EXISTS sets_lost_proof AFTER DELETE ON proofs BEGIN
    UPDATE relay_size SET visible=visible-(NOT old.post AND old.provide);
    DELETE FROM relay_sets;
END;
CREATE TRIGGER IF NOT EXISTS sets_withdraw AFTER INSERT ON proofs WHEN new.post BEGIN
    DELETE FROM relay_sets;
END;
