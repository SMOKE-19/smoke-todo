CREATE TABLE excel_assets (
    resource_id TEXT PRIMARY KEY REFERENCES resources(id),
    revision INTEGER NOT NULL,
    current_version TEXT NOT NULL
);
CREATE TABLE excel_versions (
    id TEXT PRIMARY KEY,
    resource_id TEXT NOT NULL REFERENCES excel_assets(resource_id),
    number INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    files TEXT NOT NULL CHECK(json_valid(files)),
    UNIQUE(resource_id,number)
);
CREATE INDEX excel_versions_asset ON excel_versions(resource_id,number DESC);
CREATE TRIGGER excel_version_no_update BEFORE UPDATE ON excel_versions
BEGIN SELECT RAISE(ABORT,'Excel versions are immutable'); END;
-- Evidence is independently content-addressed; provenance survives asset deletion.
CREATE TABLE excel_evidence (
    evidence_id TEXT PRIMARY KEY REFERENCES evidence(id),
    resource_id TEXT NOT NULL, version_id TEXT NOT NULL, version_number INTEGER NOT NULL,
    file_name TEXT NOT NULL, digest TEXT NOT NULL
);
CREATE TRIGGER excel_evidence_no_update BEFORE UPDATE ON excel_evidence
BEGIN SELECT RAISE(ABORT,'Excel evidence provenance is immutable'); END;
CREATE TRIGGER excel_evidence_no_delete BEFORE DELETE ON excel_evidence
BEGIN SELECT RAISE(ABORT,'Excel evidence provenance is immutable'); END;
PRAGMA user_version=3;
