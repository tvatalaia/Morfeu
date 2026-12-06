# ADR-006 — Parâmetros fixos do multiplexador TS

- **Status:** Proposto (achado A1 da PoC, `docs/04-qa/POC_REPORT.md`)
- **Data:** 2026-12-06

## Contexto
Na PoC, o `mpegtsmux` do GStreamer 1.24.2 travou o processo (falha de segmentação) em modo CBR quando o intervalo de PCR era curto (20 a 30 ms) e a folga entre a taxa do mux e a do conteúdo era pequena. Com intervalo de 35 ou 40 ms, nenhuma combinação testada travou. Sem formato fixado, o x264 também escolheu 4:4:4, incompatível com receptores de TV (achado A2).

## Decisão
1. Intervalo de PCR **fixo em 35 ms** (dentro do limite de 40 ms do TR 101 290), **não configurável** pelo usuário.
2. Validação (T2.5): taxa do mux ≥ soma de vídeo, áudios e tabelas **+ 10%** de folga mínima.
3. Formato de vídeo **4:2:0** forçado antes do codificador (T4.2).
4. **Teste de matriz na CI** (T4.4): todas as combinações permitidas de taxa de mux, bitrate de vídeo e áudio rodam por alguns segundos e passam pelo `scripts/tr101290.py`.
5. Reavaliar a versão do GStreamer (1.26 ou mais nova) se outro defeito de memória aparecer no mux.

## Consequências
- ✅ Elimina as combinações que travaram na PoC; o worker isolado (ADR-004) limita o estrago de um defeito não previsto.
- ⚠️ Perde-se o ajuste fino do intervalo de PCR (não é necessário nos usos do MVP).
- ⚠️ O teste de matriz alonga a CI em alguns minutos.

## Alternativas consideradas
- **Expor o intervalo de PCR com validação:** o limite seguro depende da taxa e do conteúdo, difícil de garantir.
- **Multiplexador TS próprio:** controle total, mas muito trabalho e risco de conformidade.
- **Compilar GStreamer mais novo já no MVP:** possível, mas sem prova de que o defeito foi corrigido; fica como plano B.
