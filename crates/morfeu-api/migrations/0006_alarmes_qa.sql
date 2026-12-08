-- Fase 5 (QA). AUDIO_SILENCIO (US-2.2), que faltava: o worker sinaliza uma faixa abaixo
-- de −60 dBFS com a entrada presente; a regra espera 10 s para abrir.
-- SAIDA_FALHOU (US-2.3): uma saída parou com erro e o canal seguiu no ar; o worker tenta
-- de novo a cada 30 s.
INSERT INTO alarm_definition (code, severity, threshold, persistence_ms, clear_persistence_ms, scope, description)
VALUES ('AUDIO_SILENCIO', 'major', NULL, 10000, 2000, 'channel',
        'Faixa de áudio em silêncio (abaixo de −60 dBFS) com a entrada presente'),
       ('SAIDA_FALHOU', 'major', NULL, 0, 0, 'channel',
        'Uma saída parou com erro; o canal e as outras saídas seguem no ar');
