-- The author keeps using the old enabled bit. A reader's choice is never
-- written there, even temporarily. Tickets name a single state of a permission.
CREATE TABLE IF NOT EXISTS nearby_forum_relay(
 account BLOB NOT NULL, device BLOB NOT NULL, author BLOB NOT NULL, id BLOB NOT NULL,
 ticket BLOB NOT NULL DEFAULT (randomblob(16)), consumed BLOB, selected BLOB,
 images INTEGER NOT NULL DEFAULT 0 CHECK(images BETWEEN 0 AND 2),
 PRIMARY KEY(account,device,author,id)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS nearby_forum_relay_active
 ON nearby_forum_relay(account,device) WHERE selected IS NOT NULL;
CREATE TRIGGER IF NOT EXISTS nearby_forum_new_permission AFTER INSERT ON nearby_forum_carry
WHEN NEW.author<>NEW.account
BEGIN
 INSERT OR REPLACE INTO nearby_forum_relay(account,device,author,id)
 VALUES(NEW.account,NEW.device,NEW.author,NEW.id);
END;
CREATE TRIGGER IF NOT EXISTS nearby_forum_drop_permission AFTER DELETE ON nearby_forum_carry
WHEN OLD.author<>OLD.account
BEGIN
 DELETE FROM nearby_forum_relay WHERE account=OLD.account AND device=OLD.device
 AND author=OLD.author AND id=OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS nearby_forum_legacy_choice AFTER UPDATE OF enabled ON nearby_forum_carry
WHEN NEW.author<>NEW.account AND OLD.enabled<>NEW.enabled
BEGIN
 UPDATE nearby_forum_relay SET selected=NULL,ticket=randomblob(16),consumed=NULL
 WHERE account=NEW.account AND device=NEW.device AND author=NEW.author AND id=NEW.id;
END;
CREATE TRIGGER IF NOT EXISTS nearby_forum_change_permission AFTER UPDATE OF summary ON nearby_forum_carry
WHEN OLD.summary IS NOT NEW.summary AND NEW.author<>NEW.account
BEGIN
 UPDATE nearby_forum_relay SET ticket=randomblob(16),consumed=NULL,
 selected=CASE WHEN selected=NEW.summary THEN selected END
 WHERE account=NEW.account AND device=NEW.device AND author=NEW.author AND id=NEW.id;
END;
-- A withdrawal may replace a selected copy with terminal proof only.
-- No subsequent live summary can inherit an earlier choice.
CREATE TRIGGER IF NOT EXISTS nearby_forum_change_selection AFTER UPDATE OF latest ON nearby_forum_favorite
WHEN NEW.latest IS NOT OLD.latest AND NEW.author<>NEW.account
BEGIN
 UPDATE nearby_forum_relay SET ticket=randomblob(16),consumed=NULL,
 selected=CASE WHEN NEW.withdrawn AND selected=OLD.latest THEN NEW.latest END
 WHERE account=NEW.account AND author=NEW.author AND id=NEW.id;
 DELETE FROM nearby_forum_carry WHERE account=NEW.account AND author=NEW.author
 AND id=NEW.id AND NEW.withdrawn=0 AND summary<>NEW.latest;
END;

CREATE VIEW IF NOT EXISTS nearby_forum_selected AS
 SELECT r.account,r.device,r.author,r.id,r.selected AS summary,c.proof,f.body,f.withdrawn
 FROM nearby_forum_relay r JOIN nearby_forum_carry c USING(account,device,author,id)
 JOIN nearby_forum_favorite f USING(account,author,id)
 WHERE r.selected IS NOT NULL AND r.selected=c.summary AND c.proof IS NOT NULL
 AND r.selected=f.latest AND (f.withdrawn=1 OR (f.saved=r.selected AND f.body IS NOT NULL
 AND (r.images=0 OR r.images=(SELECT count(*) FROM nearby_forum_image_use u
 JOIN nearby_forum_image i ON i.digest=u.digest
 WHERE u.body=f.body AND length(i.data)=i.size))));
