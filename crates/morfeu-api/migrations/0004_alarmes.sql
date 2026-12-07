-- M12: alarmes, notificações e métricas (DATABASE_SCHEMA.md §3.4 e §3.5).

CREATE TABLE alarm_definition (
    code                 TEXT PRIMARY KEY,
    severity             TEXT NOT NULL CHECK (severity IN ('critical','major','minor','warning','info')),
    threshold            REAL,
    persistence_ms       INTEGER NOT NULL DEFAULT 0 CHECK (persistence_ms >= 0),
    clear_persistence_ms INTEGER NOT NULL DEFAULT 0 CHECK (clear_persistence_ms >= 0),
    enabled              INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    scope                TEXT NOT NULL DEFAULT 'channel' CHECK (scope IN ('channel','system')),
    description          TEXT NOT NULL DEFAULT '',
    updated_at           TEXT,
    updated_by           TEXT
);

-- Tipos do produto. ALARME_INTERMITENTE: threshold = aberturas na janela,
-- persistence_ms = janela, clear_persistence_ms = calma para fechar.
INSERT INTO alarm_definition (code, severity, threshold, persistence_ms, clear_persistence_ms, scope, description) VALUES
 ('ENTRADA_PERDIDA',         'critical', NULL,   1000,      2000, 'channel', 'Canal sem sinal de entrada'),
 ('CANAL_FALHOU',            'critical', NULL,      0,         0, 'channel', 'Canal em falha depois de esgotar as tentativas de reinício'),
 ('CANAL_REINICIADO',        'major',    NULL,      0,     60000, 'channel', 'O processo de mídia do canal caiu e foi reiniciado'),
 ('ENTRADA_INSTAVEL',        'major',    NULL,      0,         0, 'channel', 'Entrada caindo e voltando seguidamente'),
 ('CODEC_NAO_SUPORTADO',     'major',    NULL,      0,         0, 'channel', 'Codec recebido não é suportado pelo decoder'),
 ('BISS_CHAVE_INVALIDA',     'critical', NULL,      0,         0, 'channel', 'Chave BISS não decifra o sinal recebido'),
 ('SRT_DESCONECTADO',        'major',    NULL,      0,         0, 'channel', 'Saída ou entrada SRT sem conexão'),
 ('SRT_PERDA_ALTA',          'minor',    NULL,      0,         0, 'channel', 'Perda de pacotes SRT acima do limite'),
 ('SRT_FALHA_AUTENTICACAO',  'major',    NULL,      0,         0, 'channel', 'Conexões SRT recusadas por senha ou Stream ID'),
 ('TS_ERROS_CC',             'minor',    NULL,      0,         0, 'channel', 'Erros de continuidade no TS recebido'),
 ('CC_AUSENTE',              'major',    NULL,      0,         0, 'channel', 'Sinal no ar sem closed caption'),
 ('DISCO_HLS_CHEIO',         'major',    NULL,      0,         0, 'channel', 'Disco dos segmentos HLS quase cheio'),
 ('SCTE104_INVALIDO',        'minor',    NULL,      0,         0, 'channel', 'Mensagem SCTE-104 malformada recebida do playout'),
 ('PASSTHROUGH_SEM_DOLBY',   'minor',    NULL,      0,         0, 'channel', 'Par configurado para Dolby sem Dolby no sinal'),
 ('FORMATO_INCOMPATIVEL',    'major',    NULL,      0,         0, 'channel', 'Formato de entrada diferente do configurado'),
 ('REF_AUSENTE',             'major',    NULL,   1000,      5000, 'channel', 'Saída SDI sem referência de sincronismo (genlock)'),
 ('DISCO_CHEIO',             'major',      90,  10000,     30000, 'system',  'Disco de dados acima do limite (%)'),
 ('CPU_ALTA',                'warning',    90,  60000,     30000, 'system',  'Uso de CPU acima do limite (%)'),
 ('MEMORIA_ALTA',            'warning',    90,  60000,     30000, 'system',  'Uso de memória acima do limite (%)'),
 ('TEMPERATURA_ALTA',        'major',      85,  30000,     60000, 'system',  'Temperatura de CPU ou GPU acima do limite (°C)'),
 ('GPU_CODIFICADOR_ALTO',    'warning',    90,  60000,     30000, 'system',  'Codificador NVENC acima do limite (%)'),
 ('HARDWARE_AUSENTE',        'critical', NULL,      0,         0, 'system',  'Placa DeckLink ou GPU não encontrada'),
 ('REDE_SEM_LINK',           'major',    NULL,   2000,      5000, 'system',  'Interface de rede de mídia sem link'),
 ('NOTIFICACAO_FALHOU',      'warning',  NULL,      0,         0, 'system',  'Destino de notificação não recebeu depois das novas tentativas'),
 ('ALARME_INTERMITENTE',     'warning',     5, 600000,    600000, 'channel', 'Alarme abrindo e fechando seguidamente (limite = aberturas, persistência = janela)');

CREATE TABLE alarm_event (
    id          TEXT PRIMARY KEY,
    code        TEXT NOT NULL REFERENCES alarm_definition (code),
    channel_id  TEXT REFERENCES channel (id) ON DELETE CASCADE,
    output_id   TEXT,
    severity    TEXT NOT NULL CHECK (severity IN ('critical','major','minor','warning','info')),
    opened_at   TEXT NOT NULL,
    cleared_at  TEXT,
    value       REAL,
    detail      TEXT NOT NULL DEFAULT '{}',
    acked_by    TEXT,
    acked_at    TEXT
);
CREATE INDEX alarm_event_channel ON alarm_event (channel_id, opened_at DESC);
CREATE INDEX alarm_event_opened ON alarm_event (opened_at DESC);
CREATE INDEX alarm_event_active ON alarm_event (cleared_at) WHERE cleared_at IS NULL;
CREATE UNIQUE INDEX alarm_event_one_open
    ON alarm_event (code, IFNULL(channel_id, ''), IFNULL(output_id, '')) WHERE cleared_at IS NULL;

-- O segredo (community, credenciais v3, segredo do HMAC) fica cifrado aqui mesmo:
-- a tabela `secret` é ligada a canais.
CREATE TABLE notification_target (
    id                TEXT PRIMARY KEY,
    kind              TEXT NOT NULL CHECK (kind IN ('snmp_v2c','snmp_v3','webhook')),
    name              TEXT NOT NULL,
    config            TEXT NOT NULL,
    secret_ciphertext BLOB,
    secret_nonce      BLOB,
    secret_last4      TEXT,
    min_severity      TEXT NOT NULL DEFAULT 'warning' CHECK (min_severity IN ('critical','major','minor','warning','info')),
    enabled           INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at        TEXT NOT NULL,
    updated_at        TEXT NOT NULL,
    version           INTEGER NOT NULL DEFAULT 1
);
CREATE UNIQUE INDEX notification_target_name ON notification_target (name);

CREATE TABLE notification_outbox (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    delivery_id     TEXT NOT NULL UNIQUE,
    target_id       TEXT NOT NULL REFERENCES notification_target (id) ON DELETE CASCADE,
    alarm_event_id  TEXT REFERENCES alarm_event (id) ON DELETE SET NULL,
    transition      TEXT NOT NULL CHECK (transition IN ('open','clear','test')),
    payload         TEXT NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 4),
    next_attempt_at TEXT NOT NULL,
    created_at      TEXT NOT NULL,
    sent_at         TEXT,
    gave_up_at      TEXT,
    last_error      TEXT
);
CREATE INDEX notification_outbox_due ON notification_outbox (next_attempt_at)
    WHERE sent_at IS NULL AND gave_up_at IS NULL;

CREATE TABLE metric_minute (
    scope  TEXT NOT NULL,
    metric TEXT NOT NULL,
    minute TEXT NOT NULL,
    avg    REAL NOT NULL,
    min    REAL NOT NULL,
    max    REAL NOT NULL,
    PRIMARY KEY (scope, metric, minute)
) WITHOUT ROWID;
CREATE INDEX metric_minute_time ON metric_minute (minute);

-- Prazos de retenção (dias), ajustáveis pelo administrador (DATABASE_SCHEMA.md §4).
INSERT OR IGNORE INTO setting (key, value, updated_at, updated_by) VALUES
 ('retention.metric_days',          '7',   strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), 'migration'),
 ('retention.channel_event_days',   '90',  strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), 'migration'),
 ('retention.alarm_days',           '365', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), 'migration'),
 ('retention.outbox_days',          '30',  strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), 'migration'),
 ('retention.audit_days',           '365', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), 'migration'),
 ('retention.deleted_days',         '30',  strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), 'migration');
