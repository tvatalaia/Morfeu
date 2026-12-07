-- Marco M6: log de eventos operacionais por canal (DATABASE_SCHEMA.md, channel_event).
-- Conexões SRT, recusas, alarmes abertos e fechados pelo worker. Os alarmes com
-- reconhecimento e histórico próprio (alarm_event) chegam no M12.
CREATE TABLE channel_event (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    channel_id TEXT NOT NULL REFERENCES channel (id) ON DELETE CASCADE,
    at         TEXT NOT NULL,
    type       TEXT NOT NULL,                    -- ex.: srt_peer_connected · alarm_raised
    data       TEXT NOT NULL DEFAULT '{}'        -- JSON (nunca contém segredos)
);
CREATE INDEX channel_event_channel ON channel_event (channel_id, id DESC);
CREATE INDEX channel_event_type ON channel_event (channel_id, type, id DESC);
