-- A torrent that does not count against the download ratio at its site.
ALTER TABLE release ADD COLUMN freeleech INTEGER NOT NULL DEFAULT 0;
