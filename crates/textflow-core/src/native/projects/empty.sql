-- The v2 schema shared with blank/project.db.gz. The native project
-- lifecycle test compares all tables and indexes to that bundled database.
CREATE TABLE schema_meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
CREATE TABLE corpus_documents (
  doc_id TEXT PRIMARY KEY,
  id TEXT NOT NULL,
  source_profile TEXT NOT NULL,
  language TEXT,
  title TEXT NOT NULL,
  raw_text TEXT NOT NULL,
  year INTEGER,
  source TEXT,
  author TEXT,
  institution TEXT,
  country_or_region TEXT,
  category_or_tag TEXT,
  keyword_field TEXT,
  extra_metadata_json TEXT NOT NULL,
  status TEXT NOT NULL,
  raw_hash TEXT,
  row_order INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_corpus_year ON corpus_documents(year);
CREATE INDEX idx_corpus_source_profile ON corpus_documents(source_profile);
CREATE INDEX idx_corpus_institution ON corpus_documents(institution);
CREATE TABLE artifacts (
  artifact_id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL,
  node_id TEXT NOT NULL,
  kind TEXT NOT NULL,
  row_count INTEGER NOT NULL,
  preview_json TEXT NOT NULL,
  payload_json_gz BLOB NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX idx_artifacts_run ON artifacts(run_id);
CREATE INDEX idx_artifacts_node ON artifacts(node_id);
CREATE TABLE dictionary_sets (
  set_id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  version TEXT NOT NULL,
  bound_to_project INTEGER NOT NULL
);
CREATE TABLE dictionary_collections (
  kind TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  description TEXT NOT NULL,
  collection_order INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE dictionary_tables (
  table_id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  name TEXT NOT NULL,
  version TEXT NOT NULL,
  description TEXT NOT NULL,
  source_url TEXT,
  built_in INTEGER NOT NULL,
  editable INTEGER NOT NULL,
  enabled INTEGER NOT NULL,
  tags_json TEXT NOT NULL,
  table_order INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_dictionary_tables_kind ON dictionary_tables(kind, table_order);
CREATE TABLE dictionary_entries (
  entry_pk TEXT PRIMARY KEY,
  table_id TEXT NOT NULL,
  kind TEXT NOT NULL,
  entry_id TEXT,
  source TEXT NOT NULL,
  target_json TEXT NOT NULL,
  tags_json TEXT NOT NULL,
  enabled INTEGER NOT NULL,
  hits INTEGER NOT NULL,
  notes TEXT NOT NULL,
  entry_order INTEGER NOT NULL DEFAULT 0,
  FOREIGN KEY(table_id) REFERENCES dictionary_tables(table_id) ON DELETE CASCADE
);
CREATE INDEX idx_dictionary_entries_table ON dictionary_entries(table_id, entry_order);
CREATE TABLE result_tables (
  result_key TEXT PRIMARY KEY,
  row_count INTEGER NOT NULL,
  preview_json TEXT NOT NULL,
  payload_json_gz BLOB NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX idx_corpus_row_order ON corpus_documents(row_order);
INSERT INTO schema_meta(key,value) VALUES('schema_version','2026-05-v1');
