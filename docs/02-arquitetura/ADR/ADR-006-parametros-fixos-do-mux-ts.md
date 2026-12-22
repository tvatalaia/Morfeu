# ADR-006 — Parâmetros fixos do multiplexador TS

- **Status:** Proposto (achado A1 da PoC, `docs/04-qa/POC_REPORT.md`) · **Revisto em 2026-12-06** após correção da unidade do `pcr-interval`
- **Data:** 2026-12-06

## Contexto
Na PoC, o `mpegtsmux` do GStreamer 1.24.2 travou o processo (falha de segmentação) em modo CBR. Depois se viu que a propriedade `pcr-interval` é em **ticks de 90 kHz**: a PoC pedia PCR a cada 0,2 a 0,4 ms, não 20 a 40 ms. Com a unidade certa, nenhuma combinação travou. O defeito existe, mas só aparece com intervalos absurdos — o que reforça não deixar esse parâmetro nas mãos do usuário. Sem formato fixado, o x264 também escolheu 4:4:4, incompatível com receptores de TV (achado A2).

## Decisão
1. Intervalo de PCR **fixo em 35 ms = 3150 ticks de 90 kHz** (dentro do limite de 40 ms do TR 101 290), **não configurável** pelo usuário. A constante no código é `PCR_INTERVAL_MS` e a conversão para ticks fica num lugar só.
2. Validação (T2.5): taxa do mux ≥ soma de vídeo, áudios e tabelas **+ 10%** de folga mínima.
3. Formato de vídeo **4:2:0** forçado antes do codificador (T4.2).
4. **Teste de matriz na CI** (T4.4): todas as combinações permitidas de taxa de mux, bitrate de vídeo e áudio rodam por alguns segundos e passam pelo `scripts/tr101290.py`.
5. Reavaliar a versão do GStreamer (1.26 ou mais nova) se outro defeito de memória aparecer no mux.

> **Atualização (ADR-007, 2026-12-22):** no perfil ISDB-Tb o PCR pode ir num PID próprio. O
> intervalo continua o do vídeo (35 ms): cada pacote de vídeo com PCR cede o lugar a um
> pacote só de PCR com o mesmo valor (`morfeu_core::tsfix`).

## Consequências
- ✅ Elimina as combinações que travaram na PoC; o worker isolado (ADR-004) limita o estrago de um defeito não previsto.
- ⚠️ Perde-se o ajuste fino do intervalo de PCR (não é necessário nos usos do MVP).
- ⚠️ O teste de matriz alonga a CI em alguns minutos.

## Alternativas consideradas
- **Expor o intervalo de PCR com validação:** o limite seguro depende da taxa e do conteúdo, difícil de garantir.
- **Multiplexador TS próprio:** controle total, mas muito trabalho e risco de conformidade.
- **Compilar GStreamer mais novo já no MVP:** possível, mas sem prova de que o defeito foi corrigido; fica como plano B.
