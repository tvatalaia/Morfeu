# PRD — Morfeu: Plataforma de Encoder/Decoder de Vídeo por Software

> **Status:** Rascunho v0.1 — aguardando aprovação (Gate da Fase 1)
> **Dono do produto:** Departamento de Tecnologia e Inovação — Televisão Atalaia LTDA
> **Nome:** *Morfeu* — de *morphé*, "forma" em grego. O sistema dá nova forma ao mesmo sinal: SDI, H.264, TS, SRT, HLS e de volta a SDI. Escolhido pelo usuário em 2026-12-06.
> **Referências de mercado:** Ericsson AVP 4000 (datasheet 11-2016-v14) e Ateme Kyrion CM5000e (datasheet 2024).

---

## 1. Visão do produto

Uma plataforma de **codificação e decodificação de vídeo por software** que roda em servidor Linux x86 com placas Blackmagic DeckLink e GPU NVIDIA. Ela entrega as funções principais dos encoders de appliance (AVP 4000, Kyrion), como contribuição, geração de Transport Stream, OTT/ABR e IRD, com **custo de hardware comum**, **licença própria** e **operação 100% web**.

Ela substitui o modelo de "uma caixa para cada aplicação" por **um servidor com canais configuráveis por software**, a mesma filosofia de plataforma única do AVP. Para mudar o codec, a resolução ou o protocolo, basta mudar a configuração, sem trocar módulo.

### 1.1 Problema

| Dor atual | Consequência |
|---|---|
| Encoders e IRDs de appliance custam caro por canal, e cada função (contribuição, OTT, IRD) costuma exigir outra caixa ou outra licença | O CAPEX trava novos projetos: multiprogramação (Sebrae SE, TV Educa Sergipe), externas do Campeonato Sergipano, novas lives |
| Os recursos são liberados por licença do fabricante (os "Value Packs" do AVP) | Cada necessidade nova vira uma compra e um prazo |
| Cada fabricante tem uma interface própria, e a operação depende de poucos especialistas | Tempo maior para resolver incidentes no ar |
| Não há integração nativa com os sistemas internos (Íris, Chronos, Hermes) | A operação é manual e a mesma configuração é feita em vários lugares |

### 1.2 Proposta de valor

- **Um servidor, quatro canais HD, várias funções:** cada canal pode ser encoder, decoder (IRD) ou transcoder.
- **SRT nos dois sentidos** (caller/listener/rendezvous) como protocolo de primeira classe para externas e links pela internet.
- **Saída simultânea**: o mesmo canal gera SRT, UDP/RTP multicast (TS) e HLS ABR ao mesmo tempo, como o "ASI e IP simultâneos" do Kyrion.
- **Recursos de broadcast**: SCTE-35, closed caption, criptografia BISS/AES, monitoramento com preview e alarmes.
- **Interface web e API REST**, que permite integração com Íris (multistreaming), Chronos (gravação) e sistemas futuros.

### 1.3 Escopo funcional do produto (visão completa)

| Função | Referência nos datasheets | Entra no MVP? |
|---|---|---|
| Encoder SDI → H.264/HEVC (TS) | AVP EI9001, Kyrion | ✅ |
| Decoder/IRD: TS (SRT/UDP) → SDI | — (complementar) | ✅ |
| Transcoder IP → IP | AVP EI9001T | ✅ |
| Saída SRT caller/listener + entrada SRT | Kyrion (SRT/RIST/Zixi) | ✅ SRT · ⏳ RIST · ❌ Zixi |
| TS sobre UDP/RTP unicast/multicast + FEC SMPTE 2022-1/-2 | AVP, Kyrion | ✅ UDP/RTP · ⏳ FEC 2022 |
| MPTS/SPTS com tabelas PSI/SI | AVP (multiplexação, SI) | ✅ SPTS · ✅ MPTS simples (até 4 serviços) |
| OTT/ABR HLS (até 4 perfis) | AVP ABR Value Pack | ✅ HLS · ⏳ DASH |
| Áudio: AAC-LC/HE-AAC, MPEG-1 L2, pass-through | AVP/Kyrion | ✅ |
| Áudio Dolby AC-3/E-AC-3 encode, Dolby E decode | AVP/Kyrion | ❌ (licença Dolby) — só pass-through |
| SCTE-104 (VANC) → SCTE-35 e inserção manual/API | AVP GPI, Kyrion | ✅ |
| Closed caption EIA-608/708 (SMPTE 334) → SEI/WebVTT | AVP VANC | ✅ |
| Legenda oculta ISDB-Tb (ABNT NBR 15606-1) no TS de distribuição | — (requisito local) | ⏳ Release 2, validar com Engenharia |
| BISS-1 / BISS-E (DVB-CSA) e AES-128/256 via SRT | AVP, Kyrion | ✅ |
| BISS-CA | Kyrion | ❌ |
| Preview de confiança, medidores de áudio, alarmes, SNMP traps | AVP, Kyrion | ✅ |
| UHD 4K / 12G-SDI / HDR | Kyrion | ❌ MVP (arquitetura preparada) |
| Modulador DVB-S/S2/S2X, saída ASI/RF | Kyrion | ❌ |
| SMPTE ST 2110 | Kyrion (SFP) | ❌ |

Legenda: ✅ MVP · ⏳ Release seguinte · ❌ Fora do escopo atual

---

## 2. Personas

| Persona | Quem é | O que precisa | Frequência de uso |
|---|---|---|---|
| **P1 — Engenheiro de Transmissão** | Engenharia da emissora; configura links, perfis de codificação e a rede | Controle fino de bitrate, GOP, PIDs, criptografia e destinos; saber se o link está saudável | Semanal (configuração) e sob demanda (incidentes) |
| **P2 — Operador do Controle Mestre** | Opera o ar 24h; não é especialista em codificação | Ver numa tela só o estado de todos os canais, com preview; iniciar e parar com segurança; receber alarmes claros | Contínua, 24/7 |
| **P3 — Técnico de Externa** | Leva a unidade móvel ou o kit portátil para jogos e reportagens | Subir um link SRT rápido e confiável pela internet (4G/5G/fibra) e confirmar com a base que está chegando | Por evento |
| **P4 — Administrador de TI** | Tecnologia e Inovação; cuida de servidores, usuários e segurança | Gestão de usuários e perfis, logs de auditoria, backup de configuração, atualizações | Mensal |
| **P5 — Produtor Digital / Sistemas integrados** | Time digital e sistemas internos (Íris, Chronos) | Pegar o sinal via HLS/SRT e controlar canais pela API | Contínua (máquina) e diária (pessoa) |

---

## 3. Casos de uso principais (cenários âncora)

1. **Externa do Campeonato Sergipano:** o kit de externa envia SRT (caller, AES-256) pela internet → o Morfeu da emissora recebe como **listener** → decodifica para **SDI** → vai para o switcher. Ao mesmo tempo, gera **HLS** para a Íris retransmitir nas redes.
2. **Contribuição para fora:** sinal de programa em SDI → encoder H.264 1080i → **SRT caller** para um parceiro, com SCTE-35 marcando os breaks.
3. **Multiprogramação ISDB-T:** SDI de um canal de multiprogramação (ex.: futuro canal Sebrae SE) → H.264 + AAC → **TS UDP multicast** com PIDs e Service ID definidos → multiplexador/modulador existente da emissora.
4. **OTT:** SDI de programa → **HLS com 3 a 4 perfis** (1080p, 720p, 480p, 360p) servido para o player do portal A8SE e consumido pela Íris.
5. **IRD de retorno:** recepção de um TS UDP/SRT de terceiros → decodificação → SDI, com alarme se o sinal cair.

---

## 4. Métricas de sucesso

### 4.1 Métricas de produto (MVP)

| Métrica | Meta |
|---|---|
| Canais HD simultâneos por servidor (1080i/p, H.264, com todas as saídas ligadas) | **4**, com uso de GPU abaixo de 80% e de CPU abaixo de 70% |
| Latência do encoder (SDI de entrada → pacote na rede), modo baixa latência | **≤ 150 ms** (H.264, sem B-frames) |
| Latência glass-to-glass em SRT numa LAN (encoder → decoder → SDI) | **≤ 400 ms** com latência SRT configurada em 120 ms |
| Disponibilidade de um canal em produção | **≥ 99,9%** por mês (≤ 43 min de indisponibilidade) |
| Tempo de reação à perda de entrada (troca para slate/imagem de segurança) | **≤ 1 s** |
| Tempo para reconectar automaticamente após queda do SRT | **≤ 5 s** depois que a rede volta |
| Tempo de boot do serviço até o canal no ar | **≤ 60 s** (Kyrion anuncia < 40 s, que é a meta de longo prazo) |
| Conformidade do TS gerado | **0 erros de prioridade 1** e **0 de prioridade 2** no TR 101 290, com analisador TS |
| Qualidade de imagem em 1080i a 12 Mbit/s (H.264) | **VMAF ≥ 90** no material de teste padrão da emissora |

### 4.2 Métricas de negócio

| Métrica | Meta |
|---|---|
| Custo de hardware por canal HD em relação a um appliance equivalente | **≤ 40%** |
| Tempo para colocar um novo link no ar (do pedido ao sinal chegando) | **≤ 10 min**, feito pelo operador sem a engenharia |
| Primeiro uso real em produção | Uma externa do Campeonato Sergipano em SRT |

---

## 5. Restrições e premissas

- **Hardware de referência (a validar na Fase 2):** servidor x86 com 16 núcleos ou mais, 32 GB de RAM, placa **Blackmagic DeckLink** com 4 ou mais SDI configuráveis (ex.: DeckLink Quad 2 ou 8K Pro) e GPU **NVIDIA da linha profissional** (ex.: RTX A2000/A4000, L4). As GeForce limitam o número de sessões NVENC simultâneas, o que inviabiliza 4 canais com várias saídas.
- **Sistema operacional:** Linux (Ubuntu Server LTS), com Desktop Video SDK e driver NVIDIA instalados.
- **Motor de mídia:** baseado em bibliotecas abertas consolidadas (FFmpeg/GStreamer, libsrt). A escolha final vem com justificativa no `ARCHITECTURE.md`.
- **Licenciamento:** codecs com patente (H.264/HEVC via NVENC/x264/x265) e Dolby precisam de análise jurídica antes de qualquer comercialização fora do grupo. Para uso interno do Sistema Atalaia, a premissa é usar NVENC (licenciado no hardware NVIDIA).
- **Rede:** interfaces de 1 GbE no mínimo, com 10 GbE recomendado; separação entre rede de gestão e rede de mídia, como no AVP (2 portas de controle e 4 de dados).
- **Conformidade:** LGPD para usuários e logs; DPO do grupo: DPO@sisatalaia.com.br.
- **Padrão brasileiro:** o TS de distribuição deve seguir o perfil de vídeo e áudio do ISDB-Tb (H.264 High Profile e AAC/HE-AAC) para entrar na multiprogramação.

---

## 6. Anti-escopo (fora do MVP)

Itens que **não** serão construídos no MVP, para proteger prazo e qualidade:

1. **Hardware próprio, FPGA ou ASIC.** Só servidor x86 comum.
2. **UHD 4K, 12G-SDI, HDR/WCG e codificação 4:2:2 10-bit.** A arquitetura não pode impedir, mas não serão implementados nem testados.
3. **Modulação RF** (DVB-S/S2/S2X, ISDB-T) e **saída/entrada ASI**.
4. **SMPTE ST 2110 e NDI.**
5. **Codificação Dolby** (AC-3, E-AC-3, Atmos) e **decodificação Dolby E**. Só pass-through do que vier no SDI ou no TS.
6. **BISS-CA, DRM e acesso condicional** (Widevine, FairPlay etc.).
7. **Zixi** (proprietário) e **RIST** (fica para a Release 2).
8. **DASH e CMAF de baixa latência** (Release 2). O MVP entrega HLS.
9. **Cluster com orquestração automática e failover entre servidores.** O MVP é um nó; a redundância N+1 fica para a Release 2.
10. **Legenda oculta no formato ISDB-Tb (ABNT NBR 15606-1)** dentro do TS. Fica para a Release 2, depois de validar com a Engenharia como a legenda chega hoje ao ar.
11. **Painel físico, LCD frontal ou teclado.** Só interface web.
12. **Gravação/arquivo de conteúdo**, que é função do Chronos; **multistreaming para redes sociais**, que é função da Íris.
13. **Venda ou licenciamento para terceiros.**

---

## 7. Requisitos não funcionais (resumo)

| Categoria | Requisito |
|---|---|
| Confiabilidade | Cada canal roda em processo isolado; a falha de um canal não derruba os outros. Watchdog reinicia o canal automaticamente. |
| Segurança | Autenticação obrigatória; perfis Admin, Engenharia, Operador e Somente-leitura; chaves BISS e senhas SRT cifradas em repouso; HTTPS na interface. |
| Observabilidade | Métricas por canal (bitrate, fps, quadros perdidos, latência e perdas SRT, uso de GPU/CPU), logs estruturados, SNMP traps e webhooks. |
| Usabilidade | O operador consegue colocar um canal no ar em até 3 cliques a partir de um preset salvo. |
| Portabilidade de configuração | Exportar e importar canais e presets em JSON (equivalente ao "presets via USB" do Kyrion). |
| Auditoria | Toda ação de iniciar, parar ou alterar registra usuário, data, hora e valores antes e depois. |

---

## 8. Integrações com o ecossistema do Sistema Atalaia

| Sistema | Integração |
|---|---|
| **Íris** (multistreaming) | Consome a saída HLS ou SRT do Morfeu como fonte; pode pedir pela API para iniciar ou parar um canal. |
| **Chronos** (gravação de censura) | Pode gravar uma saída TS do Morfeu (alternativa ao tuner ISDB-T) para ter um registro do que foi enviado. |
| **Hermes** (intercom) | Nenhuma no MVP. Futuro: alarme de queda de link tocado no canal da técnica. |

---

## 9. Riscos principais

| Risco | Impacto | Mitigação |
|---|---|---|
| Latência e jitter do pipeline em software maiores que nos appliances | Alto para contribuição ao vivo | Prova de conceito de latência na Fase 3, antes do desenvolvimento completo |
| Limite de sessões NVENC e de banda PCIe com 4 canais e várias saídas | Alto | Especificar GPU profissional; teste de carga com 4 canais logo no início |
| BISS (DVB-CSA) com poucas implementações abertas maduras | Médio | Usar a biblioteca aberta libdvbcsa e testar interoperabilidade com um IRD comercial |
| SCTE-104 → SCTE-35 e CC 608/708 exigem extrair o VANC da DeckLink corretamente | Médio | Sinais de teste com VANC conhecido; testes automatizados com arquivos de referência |
| Dependência de uma pessoa só para manter o sistema | Médio | Documentação, Runbook e testes automatizados (Fases 5 e 6) |
| Conformidade do TS para a multiprogramação ISDB-Tb | Alto | Validar com analisador TR 101 290 e com o mux da emissora antes de ir ao ar |

---

## 10. Decisões da aprovação da Fase 1 (2026-12-06)

**Fase 1 aprovada** com as recomendações abaixo.

### 10.1 Ordem de adoção em produção

| Etapa | Uso | Pré-requisito |
|---|---|---|
| 1 | OTT/HLS para a Íris e o portal A8SE | MVP concluído |
| 2 | Externas via SRT (a começar pelo Campeonato Sergipano), com encoder reserva no kit | Etapa 1 estável |
| 3 | Contribuição para parceiros | Teste de interoperabilidade BISS/SRT com IRD comercial |
| 4 | Multiprogramação ISDB-T | Legenda oculta ISDB-Tb (Release 2) |
| 5 | Sinal principal para a Embratel | Redundância N+1 (Release 2) e meses de operação estável |

O anti-escopo da §6 fica **mantido sem mudanças**. A ordem de adoção garante que nenhum item excluído seja necessário antes de existir.

### 10.2 Hardware de referência

| Item | Escolha |
|---|---|
| Placa SDI | Blackmagic DeckLink 8K Pro (4 SDI 12G bidirecionais, entrada de referência) — confirmar especificação na compra |
| GPU | NVIDIA profissional de geração Ada (RTX 4000 Ada em torre/workstation ou L4 em rack ventilado) |
| CPU / RAM | 16 núcleos ou mais, 64 GB (revisado no `ARCHITECTURE.md`) |
| Rede | 2 × 10 GbE (mídia) + 1 × 1 GbE (gestão) |
| Disco | SSD NVMe para segmentos HLS |
| Observação | Não usar o Servidor Bahia; um servidor parado da emissora pode servir para o desenvolvimento |

### 10.3 Premissas adotadas até resposta da Engenharia

| Pergunta | Premissa |
|---|---|
| Como o sinal chega à Embratel | Fora do escopo do MVP: o Morfeu não substitui esse caminho |
| O playout envia SCTE-104? | O MVP aceita os dois: SCTE-104 no SDI e marcação manual/API |
| Como a legenda chega ao ar | CEA-608/708 embutida no SDI (SMPTE 334) |
| IRD para testes | Receptor reserva da própria emissora |

### 10.4 Repositório

Repositório privado sugerido: `tvatalaia/Morfeu`, a ser criado pelo usuário na conta GitHub tvatalaia.

## 11. Perguntas originais (respondidas como premissas na §10.3)

1. Qual servidor e qual GPU estão disponíveis hoje, ou haverá compra específica?
2. Qual modelo de DeckLink será usado (quantidade de entradas e saídas SDI)?
3. Como o sinal de programa chega hoje à Embratel (SDI, ASI, IP)? O Morfeu deve substituir esse encoder no futuro?
4. Os breaks hoje vêm com SCTE-104 no SDI (gerado pelo playout), ou a marcação será manual/API?
5. Como a legenda oculta chega hoje ao ar (608/708 no SDI ou gerador de legenda no mux)?
6. Existe um IRD comercial disponível para teste de interoperabilidade BISS/SRT?
