-- Schema version 52: the shapes that portal panes make in a build (libretrv-world's links), written with its
-- blocks, so that nobody has to read a build to know them. NULL where nobody has looked: every row from
-- before, and those an import writes.

ALTER TABLE cornerstones ADD COLUMN shapes TEXT CHECK (shapes IS NULL OR json_valid(shapes));
