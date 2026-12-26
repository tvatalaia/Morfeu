-- ADR-009: re-mux de BTS para retransmissora (H1: troca da NIT do novo canal).
CREATE TABLE remux (
    id            TEXT PRIMARY KEY,
    name          TEXT NOT NULL,
    input         TEXT NOT NULL,              -- JSON UdpSettings (BTS que chega)
    output        TEXT NOT NULL,              -- JSON UdpSettings (BTS que sai)
    output_rtp    INTEGER NOT NULL DEFAULT 0 CHECK (output_rtp IN (0, 1)),
    patch         TEXT NOT NULL DEFAULT '{}', -- JSON NitPatch (o que muda na NIT)
    desired_state TEXT NOT NULL DEFAULT 'stopped' CHECK (desired_state IN ('running', 'stopped')),
    version       INTEGER NOT NULL DEFAULT 1,
    created_by    TEXT,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL,
    deleted_at    TEXT
);
CREATE UNIQUE INDEX remux_name ON remux (name) WHERE deleted_at IS NULL;
