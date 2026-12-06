-- 0001: usuários, sessões, tokens de API, ajustes e auditoria (marco M3).
-- Convenções em DATABASE_SCHEMA.md §1. Nunca editar depois de publicada.

CREATE TABLE user (
    id                   TEXT PRIMARY KEY,
    username             TEXT NOT NULL,
    display_name         TEXT NOT NULL,
    email                TEXT,
    role                 TEXT NOT NULL CHECK (role IN ('admin', 'engineering', 'operator', 'viewer')),
    password_hash        TEXT NOT NULL,
    must_change_password INTEGER NOT NULL DEFAULT 1 CHECK (must_change_password IN (0, 1)),
    failed_logins        INTEGER NOT NULL DEFAULT 0,
    first_failed_at      TEXT,
    locked_until         TEXT,
    last_login_at        TEXT,
    version              INTEGER NOT NULL DEFAULT 1,
    created_at           TEXT NOT NULL,
    updated_at           TEXT NOT NULL,
    deleted_at           TEXT
);
CREATE UNIQUE INDEX user_username_active ON user (username) WHERE deleted_at IS NULL;

CREATE TABLE session (
    id           TEXT PRIMARY KEY,               -- SHA-256 do token do cookie
    user_id      TEXT NOT NULL REFERENCES user (id) ON DELETE CASCADE,
    csrf_token   TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    last_seen_at TEXT NOT NULL,
    expires_at   TEXT NOT NULL,                  -- limite absoluto (7 dias)
    ip           TEXT,
    user_agent   TEXT
);
CREATE INDEX session_user ON session (user_id);
CREATE INDEX session_expires ON session (expires_at);

CREATE TABLE api_token (
    id           TEXT PRIMARY KEY,
    name         TEXT NOT NULL,
    prefix       TEXT NOT NULL UNIQUE,
    secret_hash  TEXT NOT NULL,
    role         TEXT NOT NULL CHECK (role IN ('admin', 'engineering', 'operator', 'viewer', 'integration')),
    permissions  TEXT NOT NULL DEFAULT '[]',     -- JSON; usado pelo perfil integration
    created_by   TEXT NOT NULL REFERENCES user (id),
    created_at   TEXT NOT NULL,
    expires_at   TEXT,
    last_used_at TEXT,
    revoked_at   TEXT
);

CREATE TABLE setting (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,                    -- JSON
    updated_at TEXT NOT NULL,
    updated_by TEXT
);

CREATE TABLE audit_log (
    seq         INTEGER PRIMARY KEY AUTOINCREMENT,
    at          TEXT NOT NULL,
    actor_type  TEXT NOT NULL CHECK (actor_type IN ('user', 'token', 'system', 'anonymous')),
    actor_id    TEXT,
    actor_name  TEXT,
    ip          TEXT,
    action      TEXT NOT NULL,
    object_type TEXT,
    object_id   TEXT,
    before      TEXT,
    after       TEXT,
    prev_hash   TEXT NOT NULL,
    hash        TEXT NOT NULL
);
CREATE INDEX audit_at ON audit_log (at);
CREATE INDEX audit_actor ON audit_log (actor_id, at);
CREATE INDEX audit_object ON audit_log (object_type, object_id, at);

-- Trava da auditoria: nunca alterar; remover só pela tarefa de retenção (US-11.2).
CREATE TABLE audit_retention_guard (
    id      INTEGER PRIMARY KEY CHECK (id = 1),
    allowed INTEGER NOT NULL DEFAULT 0 CHECK (allowed IN (0, 1))
);
INSERT INTO audit_retention_guard (id, allowed) VALUES (1, 0);

CREATE TRIGGER audit_log_no_update BEFORE UPDATE ON audit_log
BEGIN
    SELECT RAISE(ABORT, 'audit_log é somente de inclusão');
END;

CREATE TRIGGER audit_log_no_delete BEFORE DELETE ON audit_log
WHEN (SELECT allowed FROM audit_retention_guard WHERE id = 1) = 0
BEGIN
    SELECT RAISE(ABORT, 'audit_log só pode ser removido pela retenção');
END;
