# ADR-009 — Re-mux de BTS para retransmissora no Morfeu

- **Status:** Aceito (pedido do usuário em 2026-12-26: "Pode fazer", H0 e H1)
- **Data:** 2026-12-26

## Contexto
A emissora quer levar o sinal do mux principal (Hitachi) para outra retransmissora,
configurando só o novo canal, e talvez a modulação e as camadas. A ideia inicial é IP, com
interface pronta para outros meios (SRT, ASI). O excitador recebe BTS por IP, e poderia ser
por ASI. O Chronos já lê o BTS do mux por multicast, mas é gravação e monitoramento, só
leitura, e roda tarefas pesadas no mesmo servidor.

## Decisão
1. O re-mux fica no **Morfeu**, como um processo próprio (`morfeu-worker remux`) supervisionado
   pela API, igual ao MPTS. O Chronos não muda: no máximo passa a monitorar a saída (H3).
2. **H1 (re-mux leve):** troca, no próprio BTS, só a NIT do novo canal (frequência pelo canal
   físico, código de área, canal virtual, nome do TS e da rede). Não muda a quantidade, a ordem,
   a camada nem o contador dos pacotes; IIP e demais tabelas passam iguais. A paridade RS é
   recalculada onde houve mudança, quando a entrada a traz.
3. **H2 (re-mux completo)** remonta o BTS quando muda a modulação, a guarda ou as camadas
   (IIP, PCR e relógio próprio), com conferência de capacidade antes de ir ao ar.
4. TSID e Network ID não mudam até a engenharia confirmar a regra da outorga (Service IDs).
5. A Hitachi continua sem nenhuma alteração (ADR-007).

## Consequências
- O Morfeu entra na cadeia de uma retransmissora: o processo de re-mux é leve, separado dos
  encoders, reiniciado em 1 s se cair e com alarme (H3).
- Conferência com duas leituras independentes: TSDuck (`isdbinfo`, `tstables --brazil`) e o
  analisador de BTS do Chronos.
- O transmissor das retransmissoras (Teletronix TE7040H-1K-250D) só recebe BTS por **ASI**:
  o H4 (saída ASI, ou conversor IP→ASI no site) é necessário para colocar o re-mux no ar
  nelas.
- Detalhes técnicos em `docs/02-arquitetura/REMUX_BTS.md`.
