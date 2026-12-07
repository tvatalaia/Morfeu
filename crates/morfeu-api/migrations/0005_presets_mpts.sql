-- M14: presets (US-10.1) e MPTS (US-2.5). DATABASE_SCHEMA.md §3.3.

CREATE TABLE preset (
    id                    TEXT PRIMARY KEY,
    name                  TEXT NOT NULL,
    channel_type          TEXT NOT NULL CHECK (channel_type IN ('encoder', 'decoder', 'transcoder')),
    is_template           INTEGER NOT NULL DEFAULT 0 CHECK (is_template IN (0, 1)),
    body                  TEXT NOT NULL,         -- JSON: config, outputs, protected, autostart (sem segredos)
    config_schema_version INTEGER NOT NULL,
    version               INTEGER NOT NULL DEFAULT 1,
    created_by            TEXT REFERENCES user (id),
    created_at            TEXT NOT NULL,
    updated_at            TEXT NOT NULL,
    deleted_at            TEXT
);
CREATE UNIQUE INDEX preset_name_active ON preset (name) WHERE deleted_at IS NULL;

CREATE TABLE mpts_mux (
    id            TEXT PRIMARY KEY,
    name          TEXT NOT NULL,
    tsid          INTEGER NOT NULL CHECK (tsid BETWEEN 0 AND 65535),
    onid          INTEGER NOT NULL DEFAULT 1 CHECK (onid BETWEEN 0 AND 65535),
    mux_rate_kbps INTEGER NOT NULL CHECK (mux_rate_kbps BETWEEN 1000 AND 200000),
    output        TEXT NOT NULL,                 -- JSON: destino UDP
    desired_state TEXT NOT NULL DEFAULT 'stopped' CHECK (desired_state IN ('stopped', 'running')),
    version       INTEGER NOT NULL DEFAULT 1,
    created_by    TEXT REFERENCES user (id),
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL,
    deleted_at    TEXT
);
CREATE UNIQUE INDEX mpts_mux_name_active ON mpts_mux (name) WHERE deleted_at IS NULL;

-- Membros só existem enquanto o MPTS existe: excluir o MPTS apaga as linhas (e libera
-- os canais e as portas).
CREATE TABLE mpts_member (
    mpts_mux_id TEXT NOT NULL REFERENCES mpts_mux (id) ON DELETE CASCADE,
    channel_id  TEXT NOT NULL REFERENCES channel (id),
    position    INTEGER NOT NULL,
    pid_offset  INTEGER NOT NULL CHECK (pid_offset BETWEEN 0 AND 8191),
    service_id  INTEGER NOT NULL CHECK (service_id BETWEEN 1 AND 65535),
    port        INTEGER NOT NULL,                -- 127.0.0.1:<porta> onde o canal entrega o TS
    output_id   TEXT NOT NULL,                   -- saída criada no canal para isso
    PRIMARY KEY (mpts_mux_id, channel_id),
    UNIQUE (channel_id),
    UNIQUE (port)
);
