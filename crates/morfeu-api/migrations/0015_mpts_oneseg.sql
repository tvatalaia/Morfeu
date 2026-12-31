-- Programa 1seg (PIP) no MPTS: o mesmo canal pode entrar duas vezes, uma com o programa
-- principal e outra com o 1seg. A chave passa a ser (MPTS, canal, programa).
CREATE TABLE mpts_member_new (
    mpts_mux_id  TEXT NOT NULL REFERENCES mpts_mux (id) ON DELETE CASCADE,
    channel_id   TEXT NOT NULL REFERENCES channel (id),
    program      TEXT NOT NULL DEFAULT 'main' CHECK (program IN ('main', 'oneseg')),
    position     INTEGER NOT NULL,
    pid_offset   INTEGER NOT NULL CHECK (pid_offset BETWEEN 0 AND 8191),
    service_id   INTEGER NOT NULL CHECK (service_id BETWEEN 1 AND 65535),
    port         INTEGER NOT NULL,
    output_id    TEXT NOT NULL,
    routes       TEXT,
    service_name TEXT,
    service_type INTEGER NOT NULL DEFAULT 1 CHECK (service_type BETWEEN 0 AND 255),
    pmt_version  INTEGER CHECK (pmt_version BETWEEN 0 AND 31),
    PRIMARY KEY (mpts_mux_id, channel_id, program),
    UNIQUE (channel_id, program),
    UNIQUE (port)
);
INSERT INTO mpts_member_new (mpts_mux_id, channel_id, program, position, pid_offset, service_id, port,
                             output_id, routes, service_name, service_type, pmt_version)
SELECT mpts_mux_id, channel_id, 'main', position, pid_offset, service_id, port,
       output_id, routes, service_name, service_type, pmt_version
FROM mpts_member;
DROP TABLE mpts_member;
ALTER TABLE mpts_member_new RENAME TO mpts_member;
