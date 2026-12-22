-- Lote G: tabela de PIDs e tabelas editáveis do MPTS (como o ISMUX).
-- routes = JSON [{in_pid, out_pid, component_tag?}]; NULL = deslocamento (pid_offset).
ALTER TABLE mpts_member ADD COLUMN routes TEXT;
ALTER TABLE mpts_member ADD COLUMN service_name TEXT;
ALTER TABLE mpts_member ADD COLUMN service_type INTEGER NOT NULL DEFAULT 1
    CHECK (service_type BETWEEN 0 AND 255);
ALTER TABLE mpts_member ADD COLUMN pmt_version INTEGER CHECK (pmt_version BETWEEN 0 AND 31);
ALTER TABLE mpts_mux ADD COLUMN pat_version INTEGER NOT NULL DEFAULT 0
    CHECK (pat_version BETWEEN 0 AND 31);
ALTER TABLE mpts_mux ADD COLUMN sdt_version INTEGER NOT NULL DEFAULT 0
    CHECK (sdt_version BETWEEN 0 AND 31);
