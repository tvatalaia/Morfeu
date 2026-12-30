-- 0012: direção de cada porta SDI. Placas Mini Recorder só recebem (entrada) e Mini
-- Monitor só geram (saída); a detecção real das DeckLink em produção grava isso.
-- Nunca editar depois de publicada.

ALTER TABLE sdi_port ADD COLUMN can_input INTEGER NOT NULL DEFAULT 1 CHECK (can_input IN (0, 1));
ALTER TABLE sdi_port ADD COLUMN can_output INTEGER NOT NULL DEFAULT 1 CHECK (can_output IN (0, 1));
