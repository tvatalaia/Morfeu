# ADR-007 — A saída do Morfeu segue a tabela do mux Hitachi

- **Status:** Aceito (decisão do usuário em 2026-12-21)
- **Data:** 2026-12-21

## Contexto
O mux principal da emissora é o remux ISDB-Tb da Hitachi. Ele gera as tabelas que vão ao ar
(NIT, SDT, EIT, TOT, BIT) e entrega ao transmissor o sinal com as camadas de transmissão. A
análise do backup de 16/12/2026 (`docs/04-qa/mux-hitachi/ANALISE.md`) comparou a tabela da
Hitachi com a saída do MPTS do Morfeu e achou três diferenças que afetam a recepção:
- áudio em ADTS (a Hitachi declara LATM, `stream_type` 0x11);
- PCR no PID do vídeo (a Hitachi declara PIDs só de PCR, 768 e 512);
- legenda CEA-708 dentro do vídeo (a Hitachi declara PES de legenda ABNT nos PIDs 278 e 530).

A Hitachi já está no ar e os televisores da região estão sintonizados nela. Qualquer mudança
na tabela dela é risco para a recepção.

## Decisão
1. **A tabela da Hitachi é a referência e não se altera.** O Morfeu é que se adapta a ela.
   Vale também para os defeitos H1–H4 do Ginga: ficam registrados, mas a configuração da
   Hitachi não muda por causa do Morfeu.
2. Todo canal que alimenta a Hitachi sai **exatamente** como a tabela declara:
   - Service ID, PID da PMT, PIDs de vídeo, áudio, legenda e **PCR**;
   - `stream_type` de cada componente: vídeo H.264 0x1B, **áudio AAC em LATM 0x11**,
     **legenda em PES privado 0x06**;
   - formato de cada componente, coerente com o `stream_type`;
   - component tag (`stream_identifier_descriptor`) de cada componente;
   - nada que a tabela não tenha (sem o descritor "HDMV" do multiplexador).
3. A conferência é **automática**: um teste compara a saída do Morfeu com a tabela da
   Hitachi (TSDuck, `tstables --brazil`) e falha em qualquer diferença.

## Consequências
- ✅ O Morfeu entra no lugar do encoder atual sem mexer no mux nem nos receptores.
- ⚠️ Três funções novas no encoder: áudio LATM, PCR em PID próprio e legenda ABNT. A legenda
  é a maior e só se valida com televisores reais.
- ⚠️ Parte do ADR-006 muda: o PCR deixa de ir sempre no PID do vídeo. O intervalo continua
  fixo em 35 ms.
- ⚠️ Se a Hitachi um dia mudar a tabela, o Morfeu muda junto; o teste de conformidade aponta
  a diferença.

## Alternativas consideradas
- **Ajustar a tabela da Hitachi ao Morfeu** (PCR no PID do vídeo): rejeitada pelo usuário,
  pelo risco para a recepção.
- **Corrigir H1–H4 junto:** fora desta decisão; mexe na Hitachi.
