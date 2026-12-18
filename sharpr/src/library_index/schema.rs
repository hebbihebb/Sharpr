use rusqlite::{params, Connection};

pub(super) fn initialize_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS folders (
            path TEXT PRIMARY KEY,
            ignored INTEGER NOT NULL DEFAULT 0,
            discovered_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS images (
            path TEXT PRIMARY KEY,
            folder_path TEXT NOT NULL,
            filename TEXT NOT NULL,
            extension TEXT NOT NULL,
            file_size INTEGER NOT NULL,
            modified_secs INTEGER,
            width INTEGER,
            height INTEGER,
            quality_class TEXT,
            phash INTEGER,
            phash_status TEXT NOT NULL DEFAULT 'missing',
            metadata_status TEXT NOT NULL DEFAULT 'missing',
            indexed_at INTEGER NOT NULL,
            error TEXT
        );

        CREATE INDEX IF NOT EXISTS idx_images_folder ON images(folder_path);
        CREATE INDEX IF NOT EXISTS idx_images_quality ON images(quality_class);
        CREATE INDEX IF NOT EXISTS idx_images_phash ON images(phash);

        CREATE TABLE IF NOT EXISTS schema_meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS collections (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL UNIQUE,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS collection_items (
            collection_id INTEGER NOT NULL,
            image_path TEXT NOT NULL,
            added_at INTEGER NOT NULL,
            PRIMARY KEY (collection_id, image_path),
            FOREIGN KEY(collection_id) REFERENCES collections(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_collection_items_path
            ON collection_items(image_path);
        CREATE INDEX IF NOT EXISTS idx_collection_items_collection_added
            ON collection_items(collection_id, added_at);

        -- Content fingerprints (ROADMAP Phase 4), reused while size and
        -- modification time match. Rebuildable, like every cache here.
        CREATE TABLE IF NOT EXISTS file_fingerprints (
            path TEXT PRIMARY KEY,
            size INTEGER NOT NULL,
            mtime_ns INTEGER NOT NULL,
            hash TEXT NOT NULL,
            hashed_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_file_fingerprints_hash
            ON file_fingerprints(hash);

        -- Real detail (D48): each fingerprint's estimate for one version of
        -- the method. Rebuildable, like every cache here.
        CREATE TABLE IF NOT EXISTS image_detail (
            fingerprint TEXT NOT NULL,
            version INTEGER NOT NULL,
            status TEXT NOT NULL,
            width INTEGER NOT NULL,
            height INTEGER NOT NULL,
            detail_width INTEGER,
            detail_height INTEGER,
            measured_at INTEGER NOT NULL,
            PRIMARY KEY (fingerprint, version)
        );

        -- Bars/borders and OKLab perceptual brightness (D63): rebuildable cache
        -- keyed by fingerprint and method version, sibling of image_detail.
        CREATE TABLE IF NOT EXISTS image_look (
            fingerprint TEXT NOT NULL,
            version INTEGER NOT NULL,
            border_top REAL NOT NULL,
            border_bottom REAL NOT NULL,
            border_left REAL NOT NULL,
            border_right REAL NOT NULL,
            brightness_mean REAL NOT NULL,
            brightness_p10 REAL NOT NULL,
            brightness_p90 REAL NOT NULL,
            measured_at INTEGER NOT NULL,
            PRIMARY KEY (fingerprint, version)
        );

        -- Bucket membership (ROADMAP Phase 4): user data. A member is the
        -- file at last_path or any file with the same fingerprint. Rows go
        -- with their bucket when the user deletes it.
        CREATE TABLE IF NOT EXISTS bucket_members (
            collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
            last_path TEXT NOT NULL,
            fingerprint TEXT,
            added_at INTEGER NOT NULL,
            PRIMARY KEY (collection_id, last_path)
        );
        CREATE INDEX IF NOT EXISTS idx_bucket_members_fingerprint
            ON bucket_members(fingerprint);
        CREATE INDEX IF NOT EXISTS idx_bucket_members_path
            ON bucket_members(last_path);

        -- How a bench looks on the Table (D70): user data. The bench is a row
        -- of collections, or -1 for Undecided, so nothing is referenced.
        CREATE TABLE IF NOT EXISTS bench_boards (
            bench_id INTEGER PRIMARY KEY,
            camera_x REAL NOT NULL DEFAULT 0,
            camera_y REAL NOT NULL DEFAULT 0,
            zoom REAL NOT NULL DEFAULT 1 CHECK (zoom > 0)
        );
        CREATE TABLE IF NOT EXISTS bench_piles (
            bench_id INTEGER NOT NULL,
            id INTEGER NOT NULL,
            title TEXT,
            suggested_label TEXT,
            confidence REAL,
            folded INTEGER NOT NULL DEFAULT 0,
            x REAL NOT NULL,
            y REAL NOT NULL,
            width REAL NOT NULL,
            height REAL NOT NULL,
            PRIMARY KEY (bench_id, id)
        );
        CREATE TABLE IF NOT EXISTS bench_layouts (
            bench_id INTEGER NOT NULL,
            path TEXT NOT NULL,
            x REAL NOT NULL,
            y REAL NOT NULL,
            pile_id INTEGER,
            z INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (bench_id, path)
        );
        CREATE INDEX IF NOT EXISTS idx_bench_layouts_path ON bench_layouts(path);

        -- Searches the user keeps in the sidebar (D70): user data.
        CREATE TABLE IF NOT EXISTS saved_searches (
            id INTEGER PRIMARY KEY,
            library_id TEXT,
            name TEXT NOT NULL,
            query TEXT NOT NULL,
            position INTEGER NOT NULL,
            created_at INTEGER NOT NULL
        );

        -- Pictures the user chose to keep both of when asked about a
        -- near-duplicate in one folder (item 48): user data.
        CREATE TABLE IF NOT EXISTS workbench_kept_pairs (
            fp_a TEXT NOT NULL,
            fp_b TEXT NOT NULL,
            folder TEXT NOT NULL,
            dismissed_at INTEGER NOT NULL,
            PRIMARY KEY (fp_a, fp_b, folder)
        );

        -- Structural edit lineage (D65): maps each derived image on the Edit
        -- Bench to its immediate parent and root original. Structural links
        -- only — never prompts, seeds, or generation parameters.
        CREATE TABLE IF NOT EXISTS edit_lineage (
            output_path TEXT PRIMARY KEY,
            parent_path TEXT NOT NULL,
            root_original_path TEXT NOT NULL,
            workbench_id INTEGER NOT NULL,
            op_label TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_edit_lineage_workbench
            ON edit_lineage(workbench_id, root_original_path);
        CREATE INDEX IF NOT EXISTS idx_edit_lineage_root
            ON edit_lineage(root_original_path);
        CREATE INDEX IF NOT EXISTS idx_edit_lineage_parent
            ON edit_lineage(parent_path);
        ",
    )?;
    conn.execute(
        "INSERT INTO schema_meta (key, value) VALUES ('schema_version', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value WHERE schema_meta.value != excluded.value",
        params![super::LEGACY_SCHEMA_META_VERSION],
    )?;
    Ok(())
}
