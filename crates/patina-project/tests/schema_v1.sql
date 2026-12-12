
CREATE TABLE project (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    uuid TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    schema_version INTEGER NOT NULL,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE dataset (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE slide (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    reader TEXT,
    series INTEGER,
    pixel_size_x REAL, pixel_size_y REAL,
    file_pixel_size_x REAL, file_pixel_size_y REAL,
    pixel_size_overridden INTEGER NOT NULL DEFAULT 0,
    thumbnail BLOB,
    annotation_counts TEXT NOT NULL DEFAULT '{}',
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE slide_file (
    id INTEGER PRIMARY KEY,
    slide_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    is_relative INTEGER NOT NULL DEFAULT 0,
    role TEXT NOT NULL DEFAULT 'main',
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE dataset_slide (
    dataset_id INTEGER NOT NULL REFERENCES dataset(id) ON DELETE CASCADE,
    slide_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
    PRIMARY KEY (dataset_id, slide_id)
);
CREATE TABLE tag (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    description TEXT NOT NULL DEFAULT '',
    colour TEXT,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE slide_tag (
    slide_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
    tag_id INTEGER NOT NULL REFERENCES tag(id) ON DELETE CASCADE,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
    PRIMARY KEY (slide_id, tag_id)
);
CREATE TABLE slide_kv (
    id INTEGER PRIMARY KEY,
    slide_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
    source TEXT NOT NULL,
    position INTEGER NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
    UNIQUE (slide_id, source, key)
);
CREATE TABLE channel_name (
    slide_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
    idx INTEGER NOT NULL,
    name TEXT NOT NULL,
    PRIMARY KEY (slide_id, idx)
);
CREATE TABLE display_settings (
    slide_id INTEGER PRIMARY KEY REFERENCES slide(id) ON DELETE CASCADE,
    json TEXT NOT NULL,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE annotation_set (
    slide_id INTEGER PRIMARY KEY REFERENCES slide(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    geojson TEXT NOT NULL,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE path_class (
    name TEXT PRIMARY KEY,
    colour TEXT NOT NULL,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE trash (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    payload TEXT NOT NULL,
    deleted_by TEXT NOT NULL,
    deleted_at TEXT NOT NULL
);
CREATE INDEX slide_kv_key ON slide_kv(key);
CREATE INDEX dataset_slide_slide ON dataset_slide(slide_id);
CREATE INDEX slide_tag_tag ON slide_tag(tag_id);

