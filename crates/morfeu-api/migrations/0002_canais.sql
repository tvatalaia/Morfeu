-- 0002: canais, saídas, recursos exclusivos, segredos, portas SDI e slates (marco M5).
-- Ver DATABASE_SCHEMA.md §3.2 e §3.3. Nunca editar depois de publicada.

CREATE TABLE sdi_port (
    id           TEXT PRIMARY KEY,               -- decklink:<placa>:<porta>
    device_index INTEGER NOT NULL,
    port_index   INTEGER NOT NULL,
    model        TEXT NOT NULL,
    present      INTEGER NOT NULL DEFAULT 1 CHECK (present IN (0, 1)),
    last_seen_at TEXT NOT NULL
);

CREATE TABLE slate (
    id         TEXT PRIMARY KEY,
    name       TEXT NOT NULL,
    file       TEXT NOT NULL,                    -- nome do arquivo em <data_dir>/slates/
    sha256     TEXT NOT NULL,
    width      INTEGER NOT NULL,
    height     INTEGER NOT NULL,
    created_by TEXT REFERENCES user (id),
    created_at TEXT NOT NULL,
    deleted_at TEXT
);

CREATE TABLE channel (
    id                    TEXT PRIMARY KEY,
    name                  TEXT NOT NULL,
    type                  TEXT NOT NULL CHECK (type IN ('encoder', 'decoder', 'transcoder')),
    desired_state         TEXT NOT NULL DEFAULT 'stopped' CHECK (desired_state IN ('stopped', 'running')),
    protected             INTEGER NOT NULL DEFAULT 0 CHECK (protected IN (0, 1)),
    autostart             INTEGER NOT NULL DEFAULT 1 CHECK (autostart IN (0, 1)),
    slate_id              TEXT REFERENCES slate (id),
    input                 TEXT NOT NULL,         -- JSON (segredos mascarados)
    config                TEXT NOT NULL,         -- JSON da configuração desejada
    applied               TEXT,                  -- JSON do canal que está/esteve no ar com sucesso
    config_schema_version INTEGER NOT NULL,
    version               INTEGER NOT NULL DEFAULT 1,
    created_by            TEXT REFERENCES user (id),
    updated_by            TEXT REFERENCES user (id),
    created_at            TEXT NOT NULL,
    updated_at            TEXT NOT NULL,
    deleted_at            TEXT
);
CREATE UNIQUE INDEX channel_name_active ON channel (name) WHERE deleted_at IS NULL;
CREATE INDEX channel_boot ON channel (desired_state, autostart) WHERE deleted_at IS NULL;

CREATE TABLE channel_output (
    id         TEXT PRIMARY KEY,
    channel_id TEXT NOT NULL REFERENCES channel (id) ON DELETE CASCADE,
    position   INTEGER NOT NULL,
    body       TEXT NOT NULL                     -- JSON da saída (segredos mascarados)
);
CREATE INDEX channel_output_channel ON channel_output (channel_id, position);

-- Recursos exclusivos (porta de escuta, destino multicast, porta SDI).
-- As regras de sobreposição ficam em morfeu-core::conflicts; o índice abaixo é a
-- rede de segurança para a mesma chave exata. Substitui a `network_binding` do desenho.
CREATE TABLE resource_claim (
    channel_id TEXT NOT NULL REFERENCES channel (id) ON DELETE CASCADE,
    field      TEXT NOT NULL,
    key        TEXT NOT NULL,                    -- ex.: sdi:decklink:0:1 · listen:9001 · mcast:239.1.1.1:5000
    active     INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    PRIMARY KEY (channel_id, field)
);
CREATE UNIQUE INDEX resource_claim_key_active ON resource_claim (key) WHERE active = 1;

CREATE TABLE secret (
    id          TEXT PRIMARY KEY,
    channel_id  TEXT NOT NULL REFERENCES channel (id) ON DELETE CASCADE,
    field       TEXT NOT NULL,                   -- ex.: input.srt.passphrase · output:<id>.srt.passphrase
    ciphertext  BLOB NOT NULL,                   -- AES-256-GCM
    nonce       BLOB NOT NULL,                   -- 12 bytes, único por cifragem
    key_version INTEGER NOT NULL,
    last4       TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    UNIQUE (channel_id, field)
);
