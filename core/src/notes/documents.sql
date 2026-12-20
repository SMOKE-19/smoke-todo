-- Additive v4 extension. Keep note_attachments and the original NOTE rows for rollback.
CREATE TABLE legacy_note_resources AS
    SELECT id,source_key,body FROM resources WHERE source_type='NOTE';
CREATE TABLE documents (
    document_id TEXT PRIMARY KEY, path TEXT NOT NULL, file_key TEXT UNIQUE,
    history_key TEXT NOT NULL UNIQUE, live INTEGER NOT NULL CHECK(live IN (0,1)),
    revision_id TEXT REFERENCES document_revisions(revision_id),
    CHECK(live=0 OR (file_key IS NOT NULL AND revision_id IS NOT NULL))
);
CREATE UNIQUE INDEX document_path ON documents(path) WHERE live=1;
CREATE TABLE document_revisions (
    revision_id TEXT PRIMARY KEY, document_id TEXT NOT NULL REFERENCES documents(document_id),
    content_hash TEXT NOT NULL, byte_size INTEGER NOT NULL, recorded_at TEXT NOT NULL
);
CREATE INDEX document_versions ON document_revisions(document_id);
CREATE TRIGGER document_revision_no_update BEFORE UPDATE ON document_revisions
BEGIN SELECT RAISE(ABORT,'Document revisions are immutable'); END;
CREATE TRIGGER document_revision_no_delete BEFORE DELETE ON document_revisions
BEGIN SELECT RAISE(ABORT,'Document revisions are immutable'); END;
CREATE TABLE document_attachments (
    document_id TEXT NOT NULL REFERENCES documents(document_id),
    resource_id TEXT NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
    PRIMARY KEY(document_id,resource_id)
);
CREATE INDEX document_attachment_resource ON document_attachments(resource_id);
CREATE TABLE document_evidence (
    evidence_id TEXT PRIMARY KEY REFERENCES evidence(id),
    revision_id TEXT NOT NULL REFERENCES document_revisions(revision_id),
    path TEXT NOT NULL
);
CREATE INDEX document_pins ON document_evidence(revision_id);
CREATE TRIGGER document_evidence_no_update BEFORE UPDATE ON document_evidence
BEGIN SELECT RAISE(ABORT,'Document evidence is immutable'); END;
CREATE TRIGGER document_evidence_no_delete BEFORE DELETE ON document_evidence
BEGIN SELECT RAISE(ABORT,'Document evidence is immutable'); END;
