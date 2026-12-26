-- ADR-009 H3: saída SRT até a retransmissora e o Morfeu Edge.
ALTER TABLE remux ADD COLUMN output_srt TEXT;            -- JSON SrtSettings (sem a senha); NULL = saída UDP
ALTER TABLE remux ADD COLUMN srt_secret_ciphertext BLOB; -- senha AES do SRT, no cofre
ALTER TABLE remux ADD COLUMN srt_secret_nonce BLOB;
ALTER TABLE remux ADD COLUMN srt_secret_last4 TEXT;
ALTER TABLE remux ADD COLUMN edge_status_url TEXT;       -- GET /status do Morfeu Edge na retransmissora

INSERT INTO alarm_definition (code, severity, threshold, persistence_ms, clear_persistence_ms, scope, description) VALUES
 ('REMUX_SEM_ENTRADA',                 'critical', NULL, 3000,  5000, 'system', 'Re-mux no ar sem o BTS do mux da emissora'),
 ('REMUX_SRT_DESCONECTADO',            'major',    NULL, 3000,  5000, 'system', 'Re-mux sem conexão SRT com a retransmissora'),
 ('REMUX_PERDA_NAO_RECUPERADA',        'major',    NULL,    0, 60000, 'system', 'Pacotes perdidos no enlace que o SRT não recuperou a tempo (falha no ar da retransmissora)'),
 ('REMUX_RETRANSMISSORA_SEM_RESPOSTA', 'major',    NULL, 6000,  5000, 'system', 'O Morfeu Edge da retransmissora não responde ou não está recebendo o sinal');
