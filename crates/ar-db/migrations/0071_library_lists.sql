-- When the newest file of a title came: NULL when none is here. The library's list sorts and filters by it
-- without counting the files of every title. Of a series only episodes count, not the specials. Triggers keep it,
-- so no code that adds or removes a file has to think of it.
ALTER TABLE title ADD COLUMN newest_file INTEGER;

UPDATE title SET newest_file = n.at FROM (
    SELECT i.title_id AS title, max(f.added_at) AS at FROM media_file f JOIN item i ON i.id = f.item_id
     WHERE f.deleted_at IS NULL AND (i.kind = 'movie' OR (i.kind = 'episode' AND i.season_number > 0))
     GROUP BY i.title_id) n
 WHERE n.title = title.id;

CREATE TRIGGER title_newest_file_added AFTER INSERT ON media_file BEGIN
    UPDATE title SET newest_file = (
        SELECT max(f.added_at) FROM item i JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL
         WHERE i.title_id = title.id AND (i.kind = 'movie' OR (i.kind = 'episode' AND i.season_number > 0)))
     WHERE id = (SELECT title_id FROM item WHERE id = NEW.item_id);
END;
CREATE TRIGGER title_newest_file_changed AFTER UPDATE OF item_id, deleted_at, added_at ON media_file
WHEN NEW.item_id IS NOT OLD.item_id OR NEW.deleted_at IS NOT OLD.deleted_at OR NEW.added_at IS NOT OLD.added_at BEGIN
    UPDATE title SET newest_file = (
        SELECT max(f.added_at) FROM item i JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL
         WHERE i.title_id = title.id AND (i.kind = 'movie' OR (i.kind = 'episode' AND i.season_number > 0)))
     WHERE id IN (SELECT title_id FROM item WHERE id IN (NEW.item_id, OLD.item_id));
END;
CREATE TRIGGER title_newest_file_removed AFTER DELETE ON media_file BEGIN
    UPDATE title SET newest_file = (
        SELECT max(f.added_at) FROM item i JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL
         WHERE i.title_id = title.id AND (i.kind = 'movie' OR (i.kind = 'episode' AND i.season_number > 0)))
     WHERE id = (SELECT title_id FROM item WHERE id = OLD.item_id);
END;
CREATE TRIGGER title_newest_file_item AFTER UPDATE OF title_id, season_number ON item
WHEN NEW.title_id IS NOT OLD.title_id OR NEW.season_number IS NOT OLD.season_number BEGIN
    UPDATE title SET newest_file = (
        SELECT max(f.added_at) FROM item i JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL
         WHERE i.title_id = title.id AND (i.kind = 'movie' OR (i.kind = 'episode' AND i.season_number > 0)))
     WHERE id IN (NEW.title_id, OLD.title_id);
END;
CREATE TRIGGER title_newest_file_item_gone AFTER DELETE ON item BEGIN
    UPDATE title SET newest_file = (
        SELECT max(f.added_at) FROM item i JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL
         WHERE i.title_id = title.id AND (i.kind = 'movie' OR (i.kind = 'episode' AND i.season_number > 0)))
     WHERE id = OLD.title_id;
END;
