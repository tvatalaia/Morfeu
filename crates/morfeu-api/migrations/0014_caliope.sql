-- 0014: legenda automática (Calíope). Vocabulário da emissora (termos e correções) e o
-- alarme do motor parado. Nunca editar depois de publicada.

CREATE TABLE caliope_vocab (
  id         INTEGER PRIMARY KEY CHECK (id = 1),
  terms      TEXT NOT NULL DEFAULT '[]',   -- JSON: ["Aracaju", "Atalaia", …]
  fixes      TEXT NOT NULL DEFAULT '[]',   -- JSON: [["ara caju", "Aracaju"], …]
  updated_at TEXT NOT NULL
);

INSERT INTO alarm_definition (code, severity, threshold, persistence_ms, clear_persistence_ms, scope, description) VALUES
 ('LEGENDA_AUTO_PARADA', 'major', NULL, 0, 5000, 'channel', 'Legenda automática ligada no canal, mas o motor de reconhecimento parou ou não está instalado');
