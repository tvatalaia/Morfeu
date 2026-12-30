-- 0013: identificador permanente de cada placa DeckLink (persistent-id do GStreamer).
-- O número da placa (device-number) pode mudar de ordem; o identificador não. O worker
-- abre a placa por ele quando existe. Nunca editar depois de publicada.

ALTER TABLE sdi_port ADD COLUMN persistent_id INTEGER;
