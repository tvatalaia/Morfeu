-- US-1.2: papel de cada interface de rede (Fase 6).
-- Interface sem linha aqui = 'unused'. Regra na API: sempre pelo menos uma 'management'
-- depois que alguma papel for definido.
CREATE TABLE network_interface (
    name       TEXT PRIMARY KEY,
    role       TEXT NOT NULL CHECK (role IN ('management', 'media', 'unused')),
    updated_at TEXT NOT NULL
);
