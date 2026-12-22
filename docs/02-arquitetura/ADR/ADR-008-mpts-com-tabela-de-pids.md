# ADR-008 — MPTS com tabela de PIDs e tabelas editáveis (como o ISMUX)

- **Status:** Aceito (pedido do usuário em 2026-12-22: "Todos", sobre os itens 1, 2 e 3)
- **Data:** 2026-12-22

## Contexto
O mux do Morfeu (MPTS, US-2.5) juntava os canais com um **deslocamento automático** de PID
e gerava só a PAT e as PMTs. O usuário pediu uma forma de configurar a tabela de PIDs no
estilo do mux da emissora (catálogo do ISMUX-004 da Kokusai Denki Electric Linear, antiga
Hitachi Linear): filtro e remapeamento de até 40 PIDs por entrada, tabelas PSI/SI editáveis
e a importação do backup do mux, para o Morfeu sair igual à tabela da Hitachi (ADR-007).

## Decisão
1. **Tabela de PIDs por canal** (opcional): uma lista "PID no canal → PID no MPTS", com
   component tag opcional, até 40 linhas. **Só os PIDs listados saem** (filtro); a PMT
   reescrita tem só esses componentes, nos PIDs novos, com a tag da linha (troca o
   `stream_identifier_descriptor`). A PMT do canal fora da lista continua no próprio PID.
   Sem tabela, vale o deslocamento automático de antes.
2. **Tabelas editáveis:** TSID, Network ID (ONID), versões da PAT e da SDT; por canal,
   Service ID, nome e tipo de serviço (TV 0x01, dados/1SEG 0xC0) e versão da PMT. Com
   algum nome de serviço, o MPTS gera a **SDT** (PID 0x11) com o `service_descriptor`.
3. **Conferência antes de gravar** (núcleo, `mpts::check`): PID que o canal não tem, PID
   repetido no canal, PID de saída fora de 32–8190, dois PIDs saindo no mesmo PID, PID de
   saída repetido entre serviços, **PCR fora da tabela**, tag repetida, Service ID repetido,
   versão fora de 0–31, mais de 40 PIDs. A prévia (`POST /muxes/preview`) mostra o problema
   enquanto a pessoa digita.
4. **Importação do backup** (`POST /muxes/import-backup`, `morfeu_core::hitachi`): lê o XML
   do `TableGenerator` e devolve serviços, PIDs, tipos, tags, Network ID e versões. O painel
   usa isso em dois lugares: no MPTS (preenche a tabela de PIDs de cada canal) e no editor do
   canal (perfil ISDB-Tb: Service ID, PMT, PCR, vídeo, áudios e legenda). O que não tem
   correspondente no canal (áudio a mais, PCR próprio, Ginga) aparece como aviso.
5. **PAT nunca sai incompleta com a versão da tabela:** ela espera todos os serviços (até
   3 s); se a lista mudar depois (canal que entrou atrasado), a versão sobe sozinha.
6. **Edição no ar:** `PATCH /muxes/{id}` com `members` troca as tabelas (não os canais nem a
   ordem); o processo do MPTS reinicia com a tabela nova (volta em menos de 5 s no teste).

## Fora do escopo (é do mux da emissora)
BTS de 204 bytes, TMCC e camadas, SFN, EWBS, NIT, EIT, TOT, BIT e a saída ASI. O ISMUX-004
só tem entradas DVB-ASI: para o Morfeu alimentá-lo é preciso um conversor IP→ASI ou uma
placa com saída ASI no servidor.

## Consequências
- O MPTS do Morfeu pode reproduzir a tabela da Hitachi PID a PID (com o perfil ISDB-Tb nos
  canais para LATM, PCR próprio e legenda).
- Banco: migração `0008_mpts_tabela.sql` (colunas novas, valores antigos continuam valendo).
- A versão gravada é a que sai: mudar o conteúdo sem mudar a versão é responsabilidade de
  quem edita (o painel mostra o campo ao lado da tabela).
