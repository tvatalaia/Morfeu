# STATUS — Morfeu

> Fonte única da verdade do projeto. Em um novo contexto, leia este arquivo e a pasta `/docs` antes de qualquer ação.

**Última atualização:** 2026-12-29 (canais no systemd, backup antes de atualizar, versões na Home)
**Fase atual:** 6 — Operação **aprovada** (2026-12-10) · próximo: janela no servidor de referência (`JANELA_SERVIDOR.md`)
**Situação:** Lote A: 💻 T1.1–T1.5 concluídas · ⏸️ T1.6–T1.10 aguardando o servidor. Lotes B, C, D e E validados em emulação. Fase 5 (QA) entregue: `TEST_REPORT.md`, `SECURITY_AUDIT.md`, `JANELA_SERVIDOR.md`. Tarefas de servidor: T4.9, T4.10, T6.8, T7.4 (Dolby), T7.6, T7.7, T9.8, T10.5, T11.6, T12.6, T15.7 (T5.14 e T15.5 entregues; conferir no servidor).

---

## Decisões já tomadas (pelo usuário)

| Data | Decisão |
|---|---|
| 2026-12-31 | **Programa 1seg (PIP) dentro do canal** (pedido: comparar com o Ateme Kyrion AM2102 da emissora e "pode fazer" o que falta). O Kyrion manda o principal (12 Mb/s: H.264 1080i 8 Mb/s PID 273, 4 × HE-AAC v1 64 kb/s 274 a 277, STD-B24 278, PMT 257, PCR 768, programa 32) e o PIP (2 Mb/s: 320×180p 289 kb/s PID 641, HE-AAC v2 32 kb/s 643, STD-B24 530) num MPTS de 20 Mb/s em ASI. O principal o Morfeu já fazia; faltava o PIP, porque a entrada da placa só abre num canal. Entregue: `config.oneseg` (vídeo do `vtee` → desentrelaça `linear` → 320×180 → x264 *baseline* nível 1.3 CBR `zerolatency`; áudio cru da faixa escolhida em estéreo HE-AAC; `mpegtsmux` e TsFix próprios: LATM, tags 0x81/0x83/0x87, PCR em PID próprio, legenda ABNT), legenda levada através da redução (`videoconvertscale` perdia a `GstVideoCaptionMeta`), `program: "oneseg"` nas saídas SRT/UDP/RTP, MPTS com o mesmo canal duas vezes (`mpts_member.program`, migração 0015; tipo de serviço 0xC0 por padrão no 1seg), aba **1seg (PIP)** no editor (PIDs com hexadecimal) e escolha do 1seg no MPTS. Conferido com `confere_isdb.py` contra o serviço "TV Atalaia 1SEG" da tabela da Hitachi (PMT 8136, PCR 512, 641/643/530) e TR 101 290. Achado: sem `zerolatency` no x264 do 1seg o principal parava (a latência do pipeline passava a das filas). Falta: ASI (placa no servidor ou conversor IP→ASI) |
| 2026-12-30 | **Placas funcionando no painel** (Diagnóstico lista as duas; encoder com a Recorder testado pelo usuário, SDI → SRT). Corrigido no editor: canal novo entrava com `decklink:0:0` (Monitor) (+102); troca de tipo pegava porta de saída (+102). Pedido seguinte: SRT → SDI no PGM dava "Saídas (1 erro)" sem mensagem: o PGM é transcoder e só o decoder tem saída SDI (regra `outputs[i].kind`, mensagem não exibida); a saída SDI nova vinha com `decklink:0:1` fixo. Corrigido: SDI só oferecido no decoder, com explicação; erro de `.kind` exibido na saída; porta da 1ª placa de saída. Documentado em `docs/05-operacao/DECKLINK_SETUP.md` |
| 2026-12-30 | **Driver instalado (Desktop Video 16.5, dkms nos kernels 23 e 27; firmware da Recorder atualizado), mas Portas SDI vazias.** Causas achadas com o `gst-device-monitor-1.0` do servidor: (1) o GStreamer 1.28 manda `device-number` como `guint` e a detecção lia `gint` → todo dispositivo era descartado; (2) os nós `/dev/blackmagic/{dv0,io0}` são `misc` (major 10), fora do `DeviceAllow=char-blackmagic`. Corrigido: leitura `u32`/`i32`, `DeviceAllow=char-misc` nas duas unidades, migração `0013_sdi_persistent_id.sql` e o worker abre cada placa pelo `persistent-id` (`WorkerConfig.sdi_persistent`), que não muda com a ordem. No servidor: Monitor = device 0 (saída), Recorder = device 1 (entrada, persistent-id 2595873822) |
| 2026-12-30 | **Duas DeckLink instaladas no servidor (Mini Monitor e Mini Recorder); "não está sendo reconhecida".** Duas causas: (1) no servidor faltava o driver Desktop Video (`lspci` mostra as placas, `/dev/blackmagic` não existe; passos de instalação enviados); (2) no Morfeu, a detecção só existia em emulação. Entregue: `morfeu-worker decklink` (DeviceMonitor do GStreamer → JSON com entrada/saída por placa), detecção na partida e em `POST /system/hardware/detect`, migração `0012_sdi_direction.sql` (`can_input`/`can_output`), validação `WRONG_DIRECTION`, listas filtradas no editor, botão "Detectar placas" em Sistema, Diagnóstico "Placas DeckLink" e **áudio embutido do SDI** no encoder (antes recusado em produção): `decklinkaudiosrc` 8/16 canais → `tee` → `audioconvert mix-matrix` com os pares de cada faixa. Validar no servidor quando o driver estiver instalado (T4.10, T7.6) |
| 2026-12-29 | **Servidor de produção sem placa NVIDIA** (lspci vazio; o usuário confirmou que a placa ainda não chegou): todo canal codifica no processador. Entregue a pedido ("pode fazer"): `video.cpu_usage` (normal/economico/minimo → x264/x265 `veryfast`/`superfast`/`ultrafast`), no editor (aba Vídeo) e na estimativa de capacidade (fator 1,0/0,7/0,4). Medido aqui em 1080i 15 Mb/s: superfast −20% e ultrafast −60% de processador do x264. A conversão do entrelaçado (deinterlace `fields=all` + interlace) já usa o método `linear`, o mais barato, e custa perto de nada: nada a ganhar ali. Quando a placa chegar: driver, Diagnóstico e T1.7 (NVENC entrelaçado) |
| 2026-12-29 | **Menu Diagnóstico** (pedido: "interface para realizarmos esses comandos dentro do Morfeu"): `GET /system/diagnostics` e `POST /system/diagnostics/{id}/run` (`system.configure`), lista fixa no código (nvidia-smi, dmon 5 s, sessões NVENC, ps do usuário morfeu, carga, memória, disco, kernel/reinício, unidades `morfeu-worker@`, `ip -br addr`), sem shell, tempo máximo, saída até 64 KB, no máximo 2 ao mesmo tempo, auditoria `system.diagnostic`. "Codificador de cada canal" usa o novo `video_encoder` das métricas do worker e explica o motivo. Achado ao montar: canal **entrelaçado** no automático codifica em **x264 (processador)**, porque `nvenc_interlaced` fica desligado até o T1.7; é provavelmente o caso do PGM (1080i) |
| 2026-12-29 | **Itens 1 e 2 da lista seguinte autorizados ("Pode fazer") e entregues:** (1) "Este sinal não tem legenda" no editor (zera `captions.absence_alarm_s`); com o canal no ar, `SetCaptionsAlarm` vale a quente, fecha o `CC_AUSENTE` e não pede "aplicar". (2) SRT: a espera entre tentativas só zera depois de 30 s conectado (antes zerava a cada conexão e um enlace que caía logo era religado dezenas de vezes por minuto, visto no PGM); quedas da última hora (`drops_1h`) no detalhe do canal. Próximo: conferência da GPU (`nvidia-smi` do usuário) |
| 2026-12-29 | **Melhorias da fase do servidor autorizadas ("pode fazer"), começando pelo T5.14, "como no Chronos": versões na Home com as melhorias e backup antes de cada atualização.** Entregue: cada canal é a unidade `morfeu-worker@<id>.service` (polkit só para essas unidades); a API liga/desliga, se reconecta ao canal que ficou no ar quando ela reinicia (mesmo sem `autostart`), desliga unidades órfãs e cai para processo filho se o systemd recusar; quem religa canal que caiu é o systemd (5 em 10 min). `morfeu-update` faz backup (banco + `/etc/morfeu`) antes de instalar e guarda 3 pacotes; `morfeuctl versoes` e `morfeuctl reverter` (pula a versão revertida). `packaging/versoes.json` → `/system/versions` → menu **Melhorias** (como no Chronos; primeiro foi para o Mosaico e o usuário pediu para mudar). Testes: `tests/units.rs` (systemctl de mentira: API reinicia e o canal fica no mesmo processo; systemd religa; parar desliga; órfã desligada; sem systemd vira filho) e `scripts/test-update-revert.sh` na CI |
| 2026-12-29 | **Atualização automática pelo GitHub** (pedido: "assim que sair", token só de leitura): `morfeu-update` + `morfeu-update.timer` (5 min) conferem o GitHub Releases, baixam o `.deb`, conferem o SHA-256 e instalam; `morfeuctl atualizacao token|ligar|desligar|estado` e `morfeuctl atualizar`; `scripts/publish-release.sh` publica. Versão do pacote passa a `0.1.0+<commits>.g<hash>` (crescente). Cada atualização reinicia a API e derruba os canais por alguns segundos até o T5.14 |
| 2026-12-29 | **Defeito achado no servidor e corrigido:** canal transcoder **entrelaçado** (1080i) caía ao conectar a entrada (`live_in: Internal data stream error`, código 4). O vídeo recebido (progressivo, ou entrelaçado "misto" do `avdec_h264`) não negociava com as caps entrelaçadas do canal. Agora passa pelo mesmo caminho do decoder (progressivo na taxa de campos → `interlace` TFF). Teste novo com SRT caller e fontes entrelaçada e progressiva |
| 2026-12-26 | **Gate do re-mux H3 aprovado ("Sim") e correção da trava ao parar o canal autorizada:** EOS com prazo, sem segurar o encerramento |
| 2026-12-26 | **Re-mux H3 entregue:** saída SRT no re-mux (mensagens de 6 pacotes), Morfeu Edge (`morfeu-worker edge`: SRT → UDP de 7 pacotes, contador TSP, `GET /status`), senha no cofre, vigia do Edge e alarmes `REMUX_*`, tela com o enlace, pacote `morfeu-edge` e guia NanoPi/MikroTik. Teste com 2% de perda no enlace: BTS inteiro no transmissor |
| 2026-12-26 | **Gate do re-mux H2 aprovado ("Sim") e H3 autorizado:** saída SRT no re-mux e **Morfeu Edge** na retransmissora (recebe SRT, entrega UDP ao transmissor pela entrada BTS Ethernet; NanoPi R5S com Debian como aparelho de referência, também MikroTik com contêiner ou mini PC), estado da retransmissora no painel e alarmes |
| 2026-12-26 | **Re-mux BTS H2 autorizado ("Pode") e entregue:** troca de modulação e camadas com BTS remontado (quadro com a capacidade de cada camada pela ABNT NBR 15601, IIP novo, PCR reescrito, relógio próprio a 32,5079 Mb/s seguindo o do mux, saída contínua sem entrada), NIT com modo/guarda/modulação novos, recusa `DOES_NOT_FIT` no ar, editor de camadas na tela (computador e celular). Conferido com TSDuck (`isdbinfo`, `tables`, `pcrverify` 50 µs) e o analisador do Chronos. 391 Rust + 57 web |
| 2026-12-26 | **Re-mux BTS (ADR-009) autorizado ("Pode fazer") e H0/H1 entregues:** documento técnico `REMUX_BTS.md`; re-mux leve que troca a NIT do novo canal (canal físico/frequência, área, canal virtual, nomes) no próprio BTS, sem mexer em camadas, contador nem posição; processo `morfeu-worker remux`, rotas `/remuxes`, tela **Re-mux BTS**. Conferido com TSDuck (`isdbinfo`, `tables --brazil`) e o analisador de BTS do Chronos. O transmissor das retransmissoras (Teletronix TE7040H) só recebe ASI: H4 passa a ser necessário |
| 2026-12-22 | **Lote G autorizado ("Todos") e entregue (ADR-008):** MPTS com tabela de PIDs (filtro e remapeamento até 40 por canal, com component tag), tabelas editáveis (TSID, ONID, versões PAT/PMT/SDT, nome e tipo de serviço com SDT), prévia ao vivo, edição no ar e importação do backup do mux Hitachi (no MPTS e no editor do canal). Referência: catálogo do ISMUX-004 (Kokusai Denki Electric Linear) |
| 2026-12-22 | F5 entregue: legenda ABNT NBR 15606-1 gerada do CC1 (SEI A/53 do vídeo), PID e tag configuráveis no perfil ISDB-Tb, conferida com a libaribcaption e pelo `confere_isdb.py` |
| 2026-12-22 | Lote F autorizado ("Pode seguir"). F1–F4 entregues: perfil ISDB-Tb por canal, PCR em PID próprio no lugar do PCR do vídeo, áudio AAC em LATM, `confere_isdb.py` e teste de ponta a ponta contra o backup da Hitachi |
| 2026-12-21 | **ADR-007 aceito:** o Morfeu segue a tabela do mux Hitachi; a Hitachi não se altera ("não pode alterar nada", risco para a recepção). H1–H4 ficam só registrados |
| 2026-12-21 | Análise do backup do mux principal (Hitachi) com simulação das tabelas no TSDuck e comparação com o MPTS do Morfeu: 4 defeitos no Ginga do backup (H1–H4) e 3 lacunas para o Morfeu alimentar o mux (áudio LATM, PCR em PID próprio, legenda ABNT) |
| 2026-12-10 | **Fase 6 aprovada** ("Sim, aprovo"): fecha o desenvolvimento em emulação (Fases 1 a 6) |
| 2026-12-09 | Fase 6 autorizada ("Pode começar"), com as **quatro lacunas** da Fase 5: papéis de rede (US-1.2), alerta sonoro (US-9.1), validação enquanto digita (US-2.1) e hardware no assistente (US-1.1) |
| 2026-12-09 | **Fase 5 aprovada** ("Aprovado fase 5"): resultado dos testes, riscos aceitos do `SECURITY_AUDIT.md` (S7, S11–S14, S16) e as observações O1/O2 levadas para a janela no servidor |
| 2026-12-07 | Fase 5 autorizada ("Pode"): relatório de testes com rastreabilidade, carga e longa duração; auditoria de segurança; roteiro da janela no servidor |
| 2026-12-07 | **Lote C validado** em emulação ("Aprovado", após a demonstração `DEMO_LOTE_C.md`) |
| 2026-12-07 | **Lote D validado** pelo usuário ("Aprovado") após a demonstração `DEMO_LOTE_D.md` |
| 2026-12-07 | **Lote E validado** pelo usuário ("aprovado") após a demonstração `DEMO_LOTE_E.md`; Fase 4 concluída em emulação |
| 2026-12-07 | Padrões do Lote E aceitos ("Pode seguir"): SNMP v3 e Prometheus genéricos (sem modelo de fabricante); notificação só por webhook (SMTP e Telegram ficam para uma automação externa); TLS autoassinado na instalação com comando para trocar pelo da CA interna; cópia diária local com segunda cópia opcional numa pasta de rede; MPTS e transcoder no escopo |
| 2026-12-07 | Áudio: **AAC-LC e HE-AAC disponíveis por faixa**; AAC-LC é o padrão. HE-AAC v1/v2 entra com o plugin `fdkaac` compilado no pacote (T4.12, Lote D); até lá a validação recusa HE-AAC com mensagem clara. Pendente: jurídico confirmar licenciamento de patentes AAC para codificador próprio |
| 2026-12-06 | **Lote B validado** em emulação ("vamos seguir pro próximo", após a demonstração `DEMO_LOTE_B.md`) |
| 2026-12-06 | Usos do MVP: contribuição, distribuição IP/TS, OTT/ABR, decoder/IRD, e entrada e saída SRT |
| 2026-12-06 | Hardware: servidor Linux x86 + Blackmagic DeckLink + GPU NVIDIA (NVENC) |
| 2026-12-06 | Escala do MVP: até 4 canais HD por servidor |
| 2026-12-06 | Recursos no MVP: SCTE-35, closed caption, criptografia BISS/AES, monitoramento e alarmes |
| 2026-12-06 | Referências: Ericsson AVP 4000 e Ateme Kyrion CM5000e |
| 2026-12-06 | Nome do sistema: **Morfeu** (substitui o nome provisório anterior) |
| 2026-12-06 | **Fase 3 aprovada**: plano de 142 tarefas em 5 lotes, padrões de código e commits, setup do repositório |
| 2026-12-06 | **Fase 2 aprovada**: GStreamer + Rust + SQLite + systemd (ADR-001 a 004); risco do 1080i no NVENC aceito para verificação na PoC (ADR-005) |
| 2026-12-06 | **Fase 1 aprovada** com as recomendações: anti-escopo mantido, ordem de adoção em 5 etapas, hardware de referência, premissas no lugar das perguntas da Engenharia (PRD §10) |

## Pendências

- [ ] **Servidor de referência** com DeckLink e GPU para as tarefas T1.6 a T1.10 (fecham o Lote A)
- [x] Repositório `tvatalaia/Morfeu` criado e com o histórico enviado (2026-12-09)
- [ ] Aprovar o ADR-006 (parâmetros fixos do mux TS), nascido da PoC — **já aplicado provisoriamente** na validação da taxa do TS (T2.5)
- [ ] Engenharia: qual codec de áudio é o padrão de cada destino (Embratel, mux da emissora)? Não bloqueia: os dois ficam disponíveis por faixa
- [ ] Jurídico: licenciamento de patentes AAC (LC e HE) para codificador próprio (o pacote sai **sem** o plugin HE-AAC até lá; `MORFEU_DEB_FDKAAC=1` inclui)
- [ ] TI: registrar um PEN (Private Enterprise Number) na IANA para a MIB, ou manter a raiz de teste `1.3.6.1.4.1.8072.9999.9999.2026` (troca em `snmp.enterprise_oid`)
- [ ] TI: e-mail da engenharia para o campo mantenedor do pacote (hoje `engenharia@tvatalaia.local`) e o certificado da CA interna para `morfeuctl tls-instalar`
- [ ] Lote F (ADR-007): F1 a F5 feitos (perfil ISDB-Tb: PMT, PCR em PID próprio, áudio LATM, teste de conformidade, legenda ABNT nos PIDs 278/530); **aguardando aprovação do gate**. Confirmar o CRC e o DMF da legenda com uma captura do ar da Hitachi
- [x] Re-mux BTS (ADR-009): H0, H1 e H2 entregues e aprovados
- [x] **Defeito corrigido (anterior ao H3):** parar o canal às vezes travava. O EOS enviado ao pipeline ficava preso numa consulta serializada entre o `fallbackswitch` e as filas, e preso segurava a trava de estado do pipeline (pedir o estado nulo também travava). Agora o EOS vai numa linha à parte com prazo de 5 s; se ficar preso, o canal encerra sem esperar o pipeline e o processo termina. Nos testes de SCTE o caso preso aconteceu 4 vezes em 8 rodadas e todas terminaram
- [x] Re-mux BTS H3 entregue e aprovado (saída SRT, Morfeu Edge, estado da retransmissora, alarmes, pacote `morfeu-edge`)
- [ ] Re-mux BTS H5: teste de bancada com NanoPi R5S + Teletronix (entrada BTS Ethernet) por algumas horas, de preferência no enlace real
- [ ] Re-mux BTS H2: comparar o arranjo das camadas e o ponteiro do IIP com uma captura do BTS real da Hitachi (alguns segundos, `tsp -I ip … -O file`)
- [x] Re-mux BTS: recepção na retransmissora decidida (2026-12-26): mini PC com DekTec DTU-245B (USB, ASI) e TSDuck, enlace SRT, VPN só para gerência (`REMUX_BTS.md` §5a)
- [ ] Re-mux BTS: a página do TE7040H digital (UBX) lista **entrada BTS Ethernet (GbE)**. Confirmar com a Teletronix se as unidades instaladas têm essa entrada e o protocolo (UDP/RTP, multicast, 204 bytes, buffer) e o formato do descompressor de BTS. Se tiver, o H4 (ASI) não é necessário e não se compra placa
- [ ] Re-mux BTS H4 (só se não houver entrada IP): placa ASI para teste de bancada com o Teletronix; opções mais baratas que a DTU-245B: Tecsys TS9090-ASI/IP, DekTec PCIe usada, TBS690B-Lite
- [ ] Re-mux BTS: informar o enlace de cada retransmissora (fibra, rádio ou internet; Mb/s) e confirmar o significado de "SAT" no código do Teletronix
- [ ] Engenharia/Anatel: a retransmissora usa o mesmo Network ID da geradora ou um próprio? (Service IDs)
- [ ] Lote G (ADR-008): MPTS com tabela de PIDs, tabelas editáveis e importação do backup da Hitachi; **aguardando aprovação do gate**
- [ ] Engenharia: o ISMUX-004 só tem entradas DVB-ASI. Para o Morfeu alimentá-lo é preciso um conversor IP→ASI ou placa com saída ASI no servidor; confirmar como os encoders de hoje entram nele
- [ ] Legenda automática: instalar o Calíope no servidor (`sudo morfeuctl legenda instalar`), ligar num canal de teste e anotar atraso, carga (% do tempo real) e CPU; com a GPU, conferir que o modelo passa a `large-v3-turbo`
- [ ] Revisar as redes de administração e de mídia e as faixas de portas em `/etc/morfeu/nftables.nft` antes de aplicar o firewall no servidor

## Lote A — prova de conceito (M1)

| Tarefa | Situação | Resultado (detalhes em `docs/04-qa/POC_REPORT.md`) |
|---|---|---|
| T1.1 Verificador TR 101 290 | ✅ | `scripts/tr101290.py`, conferido contra o TSDuck |
| T1.2 TS CBR 10 min | ✅ | 0 erros P1/P2, 5,000 Mbit/s, PCR sem jitter > 1 ms |
| T1.3 Troca para slate | ✅ | 392 ms com espera de 300 ms, 0 erros |
| T1.4 Latência SRT | ✅ | 135 ms com SRT a 120 ms; AES-256 sem custo |
| T1.5 BISS-1 | ✅ | TSDuck decifra para o original byte a byte |
| T1.6 a T1.10 | ⏸️ | Aguardam o servidor |

Achados: A1 (crash do `mpegtsmux` com PCR curto → ADR-006), A2 (x264 em 4:4:4), A3 (TS para durante a espera do slate), A4 (marcação BISS de pacotes curtos), A5 (enchimento no PID de vídeo), A6 (`timeoverlay` ausente).

## Marco M2 — Domínio (Lote B)

| Tarefa | Situação | Onde |
|---|---|---|
| T2.1 Tipos de configuração do canal | ✅ | `morfeu-proto::config` |
| T2.2 Entradas, saídas e segredo mascarado | ✅ | `morfeu-proto::{io, secret}` |
| T2.3 Mensagens IPC e enquadramento por linha | ✅ | `morfeu-proto::ipc` |
| T2.4 Validação de faixas com erro por campo | ✅ | `morfeu-core::validation` |
| T2.5 PIDs e taxa do TS (folga de 10%, ADR-006) | ✅ | `morfeu-core::validation` |
| T2.6 Validação de áudio | ✅ | `morfeu-core::validation` |
| T2.7 Conflitos de rede e de porta SDI | ✅ | `morfeu-core::conflicts` |
| T2.8 Estimador de capacidade (custos provisórios) | ✅ | `morfeu-core::capacity` |
| T2.9 Máquina de estados e watchdog | ✅ | `morfeu-core::state` |

Testes: 25 no `morfeu-proto` e 85 no `morfeu-core` (51 de validação, 12 de conflitos, 9 de capacidade, 13 de estados).

Decisões tomadas na implementação:
- Recepção multicast é compartilhável; SRT e UDP unicast na mesma porta conflitam (doc do banco atualizado).
- Novo campo `scte.manual` para aceitar breaks manuais e pela API (OpenAPI atualizado).
- Pass-through de áudio entra no cálculo do mux como 640 kbit/s (pior caso AC-3 5.1).
- Custos de capacidade **provisórios**: com eles, 4 canais 1080i com HLS de 3 perfis cabem em 24 núcleos e não cabem em 16. Recalibrar no T1.10.

## Marco M3 — API base, acesso e auditoria (Lote B)

| Tarefa | Situação | Onde |
|---|---|---|
| T3.1 SQLite (WAL), PRAGMAs e migration 0001 | ✅ | `db.rs`, `migrations/0001_acesso_e_auditoria.sql` |
| T3.2 Erros RFC 9457, `request_id`, logs estruturados | ✅ | `error.rs`, `request_id.rs` |
| T3.3 Argon2id (64 MiB, t=3) e política de senha | ✅ | `password.rs` |
| T3.4 Login, logout, cookie seguro, CSRF | ✅ | `routes/auth.rs`, `principal.rs` |
| T3.5 Bloqueio (5 falhas/10 min → 15 min) e mensagem genérica | ✅ | `routes/auth.rs` |
| T3.6 Perfis e matriz de permissões | ✅ | `rbac.rs` (testada linha a linha contra o documento de segurança) |
| T3.7 Tokens de API | ✅ | `routes/tokens.rs` |
| T3.8 Auditoria com cadeia de hashes | ✅ | `audit.rs` (travas no banco + verificação) |
| T3.9 Assistente de configuração inicial | ✅ | `routes/setup.rs` |
| T3.10 Usuários, desbloqueio, reset de senha | ✅ | `routes/users.rs` |
| T3.11 Limite de requisições | ✅ | `ratelimit.rs` |
| T3.12 Auditoria paginada e CSV | ✅ | `routes/audit.rs` |

Testes: 12 unitários + 38 de integração na API (sobem a API inteira com banco em memória e relógio de teste). Teste manual com o servidor real, banco em arquivo e curl: setup, login, criação de usuário, token da Íris, auditoria íntegra.

Decisões tomadas na implementação:
- Novos códigos de erro: `SETUP_REQUIRED`, `CSRF_INVALID`, `LAST_ADMIN` (API e OpenAPI atualizados).
- Usuários criados pelo Admin recebem **senha temporária** gerada pelo sistema, exibida uma vez.
- Mudar o perfil de um usuário derruba as sessões dele; trocar a própria senha derruba as outras sessões.
- Consultas SQL com `bind` (sem as macros verificadas na compilação até o `sqlx-cli` entrar na CI) — registrado no guia de estilo.
- Exportação CSV protegida contra injeção de fórmulas de planilha.

## Marco M4 — Worker encoder (Lote B)

| Tarefa | Situação | Resultado |
|---|---|---|
| T4.1 Configuração em `/run` e fonte | ✅ emulação | `WorkerConfig` no proto; fonte de teste ou DeckLink |
| T4.2 Vídeo com 4:2:0 forçado | ✅ emulação | High 4:2:0 conferido no SPS; 480i com codificação por campos conferida |
| T4.3 Áudio AAC/MP2 com medidores | ✅ emulação | HE-AAC entrou no T4.12 (Lote D) |
| T4.4 Mux TS CBR, PCR 35 ms, PIDs | ✅ emulação | 0 erros P1/P2; taxa dentro de 2%; matriz ADR-006 na CI. TSID/SDT pendentes (A7 → T4.11) |
| T4.5 Saídas UDP e RTP | ✅ emulação | Filas com vazamento; saída não suportada fica em erro sem derrubar o canal |
| T4.6 Servidor IPC | ✅ | Ping, estado, métricas por segundo, encerramento limpo |
| T4.7 Congelado e slate | ✅ emulação | Queda detectada em < 1 s, volta em < 0,5 s, TS sem erros; sequência conferida em imagem |
| T4.8 Miniatura | ✅ | JPEG 320×180, 1 por segundo, gravação atômica |
| T4.9 Mudança de formato de entrada | ⏸️ servidor | — |
| T4.10 DeckLink, NVENC e áudio embutido reais | ⏸️ servidor | — |

Testes: 12 de ponta a ponta no worker (sobem o canal, capturam o UDP e conferem o TS byte a byte).

**Correção importante:** a unidade do `pcr-interval` do `mpegtsmux` é tick de 90 kHz, não milissegundo. A PoC errou a unidade; o relatório da PoC e o ADR-006 foram corrigidos. A decisão do ADR-006 (intervalo fixo, sem ajuste pelo usuário) se mantém, agora com 35 ms de verdade (3150 ticks).

## Marco M5 — Controle de canais (Lote B)

| Tarefa | Situação | Resultado |
|---|---|---|
| T5.1 Migration de canais | ✅ | `0002_canais.sql`: canal, saídas, `resource_claim`, segredo, porta SDI, slate |
| T5.2 Cofre AES-256-GCM | ✅ | AAD `canal|campo`; segredo nunca em JSON, log ou auditoria (testado) |
| T5.3 Validar e criar | ✅ | Erros por campo com limites; 409 com o canal dono; aviso de capacidade |
| T5.4 Ler, alterar, excluir com `If-Match` | ✅ | 412 com a versão atual; segredo mantido quando o cliente devolve `{"set": true}` |
| T5.5 Supervisor | ✅ emulação | Processos filhos (emulação, testes) ou unidades do systemd (T5.14) |
| T5.6 Iniciar, parar, reiniciar | ✅ | Idempotentes; parar no ar exige o nome do canal |
| T5.7 Estado ao vivo | ✅ | Estado, motivo, métricas, PID e reinícios por canal |
| T5.8 WebSocket | ✅ | Tópicos por canal, todos os canais e configuração |
| T5.9 Watchdog | ✅ | Reinicia o worker morto; desiste no limite; falha de montagem não é repetida |
| T5.10 Retomada no boot | ✅ emulação | Canais no ar voltam; porta SDI ausente → `failed` com `HARDWARE_AUSENTE`. Detecção real da DeckLink → T5.14 |
| T5.11 Aplicar com volta automática | ✅ | Configuração que não sobe é desfeita e a anterior volta ao ar (`CONFIG_REJECTED`) |
| T5.12 Canal protegido | ✅ | Operador recebe `CHANNEL_PROTECTED` |
| T5.13 Slate | ✅ | PNG/JPEG conferido pelo conteúdo, recodificado, até 10 MB; exclusão bloqueada se em uso |
| T5.14 systemd, polkit, portas reais | ✅ código · ⏸️ servidor | `morfeu-worker@.service` + `50-morfeu.rules`; `units.rs`, `tests/units.rs`. Conferir no servidor: polkit ativo, canal no ar durante `apt install`. MPTS e re-mux seguem filhos da API |

Testes: 16 de ponta a ponta com workers reais (incluindo WebSocket em servidor HTTP real) + 5 do cofre.

Decisões e limites registrados:
- `network_binding` virou `resource_claim` (inclui portas SDI); as regras de sobreposição ficam no `morfeu-core`.
- O rollback do `apply` restaura a configuração, mas **não** os segredos alterados no mesmo PATCH.
- A capacidade bloqueia só na hora de iniciar; no cadastro é aviso (US-9.3).
- Reinícios automáticos ainda não geram alarme nem registro de auditoria: entram com os alarmes no M12 (`CANAL_REINICIADO`).

## Marco M6 — SRT (Lote C)

| Tarefa | Situação | Resultado |
|---|---|---|
| T6.1 Saída SRT caller, listener e rendezvous | ✅ emulação | Pipeline próprio por saída (A10); cifra AES-256 conferida com receptor real |
| T6.2 Estatísticas por segundo | ✅ | RTT, banda, perda, retransmitidos, descartados e IP do caller, no IPC, no status e no WebSocket |
| T6.3 Reconexão com espera e `RECONECTANDO` | ✅ | 1, 2, 4… 30 s; destino derrubado e restaurado no teste; UDP seguiu sem buraco |
| T6.4 Entrada SRT listener com Stream ID e lista de IPs | ✅ | Recusados com alarme e registro; `authentication` explícito (A9) |
| T6.5 Codec e formato na entrada | ✅ | Formato publicado (`1080i59.94`, `640x360p29.97`); codec fora da lista → `CODEC_NAO_SUPORTADO` |
| T6.6 Alarmes SRT | ✅ | `SRT_DESCONECTADO`, `SRT_FALHA_AUTENTICACAO` (A11), `SRT_PERDA_ALTA` (1% em 10 s), `ENTRADA_INSTAVEL` (>5 quedas/min) |
| T6.7 Passphrase obrigatória em ponta exposta | ✅ | Listener aberto ou destino público sem passphrase → erro de validação |
| T6.8 Kit de externa real pela internet | ⏸️ servidor | — |

## Marco M7 — Decoder / IRD (Lote C)

| Tarefa | Situação | Resultado |
|---|---|---|
| T7.1 Demux e serviço em MPTS | ✅ emulação | Service ID escolhido num TS com 2 programas |
| T7.2 Decodificação | ✅ emulação | H.264, HEVC e MPEG-2 (software; NVDEC no servidor) |
| T7.3 Escala, desentrelaçamento e cadência | ✅ emulação | 720p50 e 1080i59.94 (entrelaçado TFF) a partir de fonte progressiva |
| T7.4 Áudio decodificado e pass-through SMPTE 337 | 🔶 | AAC, MP2 e AC-3 decodificados; pass-through do Dolby até a DeckLink fica para o servidor |
| T7.5 Perda de entrada: congelado e slate | ✅ | Saída nunca para (50 qps durante a queda); kit reconecta e o canal volta sozinho (A13) |
| T7.6 Saída SDI na DeckLink | ⏸️ servidor | Caminho escrito (`decklinkvideosink`/`decklinkaudiosink`), não validado |
| T7.7 Genlock e `REF_AUSENTE` | ⏸️ servidor | — |
| T7.8 Erros de continuidade | ✅ | Contador TR 101 290 1.4; perdas injetadas abrem `TS_ERROS_CC`; reconexão não conta erro |

## Marco M8 — Saídas a quente e HLS (Lote C)

| Tarefa | Situação | Resultado |
|---|---|---|
| T8.1 Saídas a quente | ✅ | Cada saída é um bloco próprio; a saída que já estava no ar não teve buraco > 150 ms nem erro TR 101 290 |
| T8.2 Saída travada não afeta as outras | ✅ | Destino SRT congelado (SIGSTOP) por 6 s; UDP seguiu conforme |
| T8.3 Endpoints `/outputs` e ligar/desligar | ✅ | O worker aplica antes de gravar; recusa → `OUTPUT_REJECTED` sem mudar o banco; operador liga/desliga |
| T8.4 Escada ABR com GOP alinhado | ✅ emulação | Cortes nos mesmos instantes em todos os perfis; todo segmento começa em IDR |
| T8.5 HLS, master e `ENDLIST` | ✅ emulação | `hlssink2` (A12); `ENDLIST` ao parar e ao remover a saída. Teste com player de referência fica para a integração com a Íris |
| T8.6 Retenção e disco | ✅ | Só a playlist + 3 segmentos em disco; `DISCO_HLS_CHEIO` a 90%; a 98%, limpeza do que nenhuma playlist cita |
| T8.7 nginx para HLS | ✅ arquivo | `packaging/nginx/morfeu.conf` com o cache da arquitetura; teste confere caminho e cabeçalhos. Rodar o nginx de verdade: servidor |
| T8.8 URLs para a Íris | ✅ | `url` nas saídas HLS e SRT listener, em `GET /channels/{id}` e `/outputs` |

Testes do Lote C: 4 de SRT, 8 de decoder e 6 de saídas no worker; 3 de ponta a ponta na API (SRT listener, decoder pela externa, saídas a quente); 23 novos no `morfeu-core` (SRT, decoder, HLS); nginx. Total do projeto: **241 testes Rust + 1 web**, `make check` verde.

Decisões e limites registrados:
- Alarmes do worker ficam no log de eventos (`channel_event`, migration 0003) e os abertos aparecem no status; reconhecimento e histórico próprios chegam no M12.
- Todas as saídas SDI de um decoder usam o mesmo formato (nova regra de validação).
- Saídas de TS (UDP/SRT) num decoder ficam para o canal transcoder (M14).
- Disco cheio: o worker limpa e avisa, mas ainda não desliga o HLS sozinho se a limpeza não bastar.

## Lote D — SCTE-35, closed caption, BISS e HE-AAC

### T4.12 HE-AAC

| Tarefa | Situação | Resultado |
|---|---|---|
| T4.12 HE-AAC v1/v2 por faixa | ✅ emulação | Plugin `fdkaac` compilado com a fdk-aac 2.0.3 estática (A14: a do Ubuntu não tem SBR). Perfis HE-AAC e HE-AACv2 conferidos pelo ffprobe no TS; AAC-LC segue como padrão (`avenc_aac`). CI compila o plugin |

### Marco M9 — SCTE-35

| Tarefa | Situação | Resultado |
|---|---|---|
| T9.1 `splice_insert`, `time_signal` e `splice_null` | ✅ | Bytes iguais aos exemplos da norma, CRC conferido |
| T9.2 Parser de SCTE-104 | ✅ | `splice_request_data` válido e malformado |
| T9.3 Inserção no TS com PTS alinhado | ✅ emulação | Seção no PID configurado, no lugar de pacotes nulos; batimento a cada 2 s; 0 erros TR 101 290 (A15) |
| T9.4 IDR no ponto de corte | ✅ emulação | O PTS do `splice_insert` é o de um quadro IDR, no principal e nos perfis ABR |
| T9.5 `CUE-OUT`/`CUE-IN` no HLS | ✅ emulação | Playlist reescrita pelo worker (A12 resolvido); o segmento do corte começa em IDR |
| T9.6 API `/splices` idempotente e `auto_return` | ✅ | `Idempotency-Key`, duplo clique devolve o break atual, 10 por minuto, token de integração. A volta automática fecha o break na API (defeito achado na demonstração) |
| T9.7 Log de eventos SCTE | ✅ | `scte35_out` e `scte35_in` em `/events`, filtráveis por tipo; auditoria `channel.splice_out`/`_in` |
| T9.8 SCTE-104 real do playout | ⏸️ servidor | — |

### Marco M10 — Closed caption

| Tarefa | Situação | Resultado |
|---|---|---|
| T10.1 CC 608/708 para SEI | ✅ emulação | `output-cc` na DeckLink; o `x264enc` grava SEI A/53 (A16); ffmpeg lê a legenda no TS. Sem repasse, a legenda é tirada; o congelado não repete a última |
| T10.2 WebVTT no HLS | ✅ emulação | `subs/index.m3u8` e um `.vtt` por segmento, cortado com o vídeo; `X-TIMESTAMP-MAP` do PTS real do primeiro quadro; grupo `SUBTITLES` na master; `ENDLIST` ao parar. Teste com player de referência fica para a integração com a Íris |
| T10.3 Presença e `CC_AUSENTE` | ✅ | Métrica `captions_present`; alarme após `absence_alarm_s`, só com sinal ao vivo |
| T10.4 CC no decoder | ✅ emulação | A legenda sobrevive à decodificação e à conversão para 720p59.94; `cc-line` 9 na `decklinkvideosink` (validação no servidor) |
| T10.5 Legenda real da emissora | ⏸️ servidor | — |
| T10.7 Programa 1seg (PIP) no canal | ✅ emulação · ⏸️ servidor | Ver o diário de 2026-12-31. Teste no servidor: canal da Mini Recorder com o 1seg, MPTS com os dois programas, conferir no analisador |
| T10.6 Legenda automática (Calíope) | ✅ emulação · ⏸️ medição no servidor | Opção por canal `captions.auto` (`off` / `when_missing` / `always`). O áudio da faixa 1 vai (16 kHz mono) para o motor `caliope-asr.py` (faster-whisper) num processo filho do canal; o texto vira CEA-608 roll-up de 3 linhas × 32 colunas, com acentos, injetado em cada quadro como `Cea708Raw` e segue o caminho de sempre: SEI A/53, ABNT no ISDB-Tb e WebVTT. Motor que cai volta sozinho (5 s a 60 s) e abre `LEGENDA_AUTO_PARADA`; o canal não para. Áudio atrasado mais de 6 s é descartado para a legenda não ficar para trás. Vocabulário da emissora (nomes e correções) no menu Sistema, vale na hora. `morfeuctl legenda instalar/modelo/estado`; modelo automático: `medium` no processador, `large-v3-turbo` com GPU. Diagnóstico → Calíope. Falta: medir atraso e carga no servidor (passo 1) e trocar para o modelo grande quando a GPU chegar (passo 3) |

### Marco M11 — BISS

| Tarefa | Situação | Resultado |
|---|---|---|
| T11.1 libdvbcsa por FFI | ✅ | `csa.rs` é o único módulo com `unsafe`; vetor conhecido conferido |
| T11.2 Cifra por PID, pacotes curtos (A4) | ✅ emulação | Saídas UDP, RTP e SRT; o TSDuck decifra BISS-1 e BISS-E |
| T11.3 BISS-E | ✅ | Palavra de sessão decifrada com DES e o ID injetado; vetores conferidos; ID exige 14 dígitos hex |
| T11.4 Decifra no decoder e `BISS_CHAVE_INVALIDA` | ✅ emulação | Chave certa: no ar; chave errada: alarme e slate |
| T11.5 Revelação auditada | ✅ | Só administrador e engenharia; `no-store`; auditoria sem o valor |
| T11.6 IRD comercial da emissora | ⏸️ servidor | — |
| T11.7 Passphrase SRT fora de logs e respostas | ✅ | Testes procuram o segredo no log de eventos, nas respostas e na exportação (Lote C) e nas chaves BISS |

Testes do Lote D: 22 novos no `morfeu-core` (SCTE-35, SCTE-104, BISS, CEA-608, HLS), 2 de unidade no worker, 11 de ponta a ponta no worker (SCTE, BISS, legenda, HE-AAC) e 4 na API (breaks, canal sem SCTE, segredos e revelação, SIGTERM). Total do projeto: **280 testes Rust + 1 web**, clippy sem avisos.

Defeitos achados pela demonstração e corrigidos: break preso na API depois da volta automática; workers órfãos quando a API em emulação recebia SIGTERM (afetava também o roteiro do Lote C).

## Lote E — painel, alarmes, presets/MPTS/transcoder e pacote

### Marco M12 — Alarmes, notificações e métricas

| Tarefa | Situação | Resultado |
|---|---|---|
| T12.1 Migration 0004 | ✅ | `alarm_definition` (≈25 tipos semeados), `alarm_event`, `notification_target` com segredo cifrado próprio, `notification_outbox`, `metric_minute`, prazos de retenção |
| T12.2 Motor de alarmes | ✅ | `morfeu_core::alarm::Tracker`: persistência, histerese, `ALARME_INTERMITENTE`; alarmes abertos sobrevivem ao reinício da API (20 s para o worker confirmar) |
| T12.3 Endpoints | ✅ | Abertos, histórico com cursor e filtros, reconhecimento auditado, regras alteráveis na hora |
| T12.4 Outbox e webhook | ✅ | HMAC-SHA256, `X-Morfeu-Delivery`, novas tentativas em 10/60/300 s, depois `NOTIFICACAO_FALHOU`; bloqueio de SSRF |
| T12.5 Traps SNMP v2c/v3 e MIB | ✅ | `snmptrap` com credencial em arquivo 0600; MIB ASCII conferida pelo `smilint`; trap recebido pelo `snmptrapd` |
| T12.6 Saúde do servidor | ✅ emulação · ⏸️ servidor | `/proc`, `/sys`, `nvidia-smi`; GPU e temperatura reais só no servidor |
| T12.7 Agregação por minuto | ✅ | `metric_minute` (média, mínimo e máximo) e gráfico de 24 h no painel |
| T12.8 `/metrics` Prometheus | ✅ | Token de leitura ou IP liberado (`MORFEU_METRICS_ALLOW`) |
| T12.9 Retenção | ✅ | De hora em hora; remoção da auditoria também auditada; usuários excluídos anonimizados |

### Marco M13 — Interface web

| Tarefa | Situação | Resultado |
|---|---|---|
| T13.1 Cliente da API e sessão | ✅ | Tipos gerados do `openapi.yaml` (`npm run gen:api`; a CI confere); erros por campo; volta ao login em qualquer 401 |
| T13.2 Login, troca de senha, bloqueio | ✅ | Testes de componente |
| T13.3 Assistente inicial | ✅ | Administrador e fuso; papéis das interfaces de rede ficam para o servidor |
| T13.4 Mosaico | ✅ | Células com miniatura, faixa de nome e tally (texto além da cor), medidores, alarmes |
| T13.5 Medidores e reconexão | ✅ | WebSocket com 1→15 s; faixa "sem conexão"; recarga por REST ao reconectar |
| T13.6 Detalhe do canal | ✅ | Preview, sinal, saídas, eventos (REST + ao vivo) |
| T13.7 Editor de canal | ✅ | Erros da API no campo certo e contagem por aba |
| T13.8 Editor de saídas | ✅ | UDP, RTP, SRT, HLS, SDI e BISS-1/E; segredos mostram só os 4 últimos |
| T13.9 Iniciar, parar e aplicar | ✅ | Parar canal no ar exige digitar o nome |
| T13.10 Breaks | ✅ | Com `Idempotency-Key` |
| T13.11 Alarmes | ✅ | Abertos, histórico, regras e destinos com envio de teste |
| T13.12 Usuários, tokens, auditoria, sistema | ✅ (rede ⏸️) | Senha temporária e token exibidos uma vez; conferência da cadeia da auditoria; exportação CSV. A tela de papéis das interfaces de rede depende do `/system/network`, ainda não implementado |

### Marco M14 — Presets, MPTS, transcoder e importação

| Tarefa | Situação | Resultado |
|---|---|---|
| T14.1 Presets | ✅ | CRUD, modelos semeados, "salvar como preset" sem segredos nem entrada |
| T14.2 Canal a partir de preset | ✅ | Só nome, entrada e destinos |
| T14.3 Exportação e importação | ✅ | Simulação com `create`/`skip`/`error`/`manual`; esquema mais novo recusado (`SCHEMA_TOO_NEW`) |
| T14.4 MPTS | ✅ emulação | Processo `morfeu-worker mpts`; remapeamento proposto (409) e aceito; PAT com os serviços, PCR por serviço, CBR com nulos; 0 erros P1/P2 |
| T14.5 Serviço sem entrada no MPTS | ✅ | O serviço continua na PAT; o painel mostra "sem sinal do canal" |
| T14.6 Transcoder | ✅ emulação | SCTE-35 relido antes do demux e reenviado com IDR no corte; legenda preservada |
| T14.7 Telas de presets e MPTS | ✅ | Importação em duas etapas (prévia e confirmação); remapeamento para conferir e aceitar |

### Marco M15 — Pacote e modo emulação

| Tarefa | Situação | Resultado |
|---|---|---|
| T15.1 Pacote `.deb` | ✅ | `scripts/build-deb.sh`; instalado num Ubuntu 24.04 limpo (debootstrap); `lintian` sem erros além do e-mail provisório; artefato da CI |
| T15.2 systemd e nftables | ✅ | `systemd-analyze security`: 1,6 (API) e 1,0 (cópia), "OK"; firewall validado com `nft -c`, aplicado à mão |
| T15.3 TLS e cabeçalhos | ✅ | Autoassinado na instalação; `morfeuctl tls-instalar` confere o par; CSP, HSTS e demais cabeçalhos testados pelo `curl` e pela CI |
| T15.4 Modo emulação no notebook | ✅ | `deploy/emulacao/`: o mesmo `.deb` num contêiner; painel usado do assistente ao canal no ar |
| T15.5 Atualização sem derrubar canais | ✅ código · ⏸️ servidor | Só a API reinicia; backup antes de instalar e `morfeuctl reverter` (`scripts/test-update-revert.sh`) |
| T15.6 Cópia diária e restauração | ✅ | `morfeu-backup.timer` + `morfeuctl`; `scripts/test-backup-restore.sh` na CI |
| T15.7 Aceitação no servidor | ⏸️ servidor | — |

Testes do Lote E: 22 novos no `morfeu-core` (alarmes, saúde, Prometheus, MPTS, leitura de TS), 25 na API (alarmes, notificações, presets, MPTS, transcoder, pacote, sessão), 3 no worker (transcoder e MPTS) e 20 no painel (componentes, cliente da API, WebSocket), que substituem o teste provisório da Fase 3. Total do projeto: **330 testes Rust + 20 web**, clippy e oxlint sem avisos.

Defeitos achados e corrigidos neste lote:
- nginx não mandava `X-Real-IP`: o bloqueio de login por IP veria todo mundo como 127.0.0.1 e a auditoria ficava sem o IP real.
- CSP bloqueava as fontes do painel e os estilos dos medidores; `http2 on` não existe no nginx do Ubuntu 24.04.
- `resume_on_boot` nunca era chamado pelo binário da API (canais não voltavam ao ar sozinhos depois de reiniciar o processo); a API não tratava SIGTERM.
- Painel recarregado perdia o token CSRF (agora vem do `/auth/me`); a lista de canais mostrava sempre 0 alarmes.
- Aviso de erro com um problema só mostrava "1 campo inválido" em vez da mensagem.
- Medidor de áudio repetia a escala de cores em células altas.

## Fase 5 — QA (em emulação) — ✅ aprovada em 2026-12-09

Entregáveis em `docs/04-qa/`:
- `TEST_REPORT.md`: os 95 critérios de aceite. 73 estão cobertos por teste automatizado, 9 em emulação com conferência no servidor e 8 só no servidor. 4 atendem em parte e 1 não atende (US-1.2). O relatório traz também as métricas do PRD, os testes de longa duração e de carga e os defeitos.
- `SECURITY_AUDIT.md`: 16 achados, nenhum acesso indevido.
  - Corrigidos: 1 alto, 2 médios, 5 baixos e 2 informativos.
  - Aceitos com justificativa: 6.
  - Matriz de permissões: 413 chamadas.
  - `security_probe.py`: 31 de 31.
  - RustSec: 2 avisos informativos.
  - npm: 0.
- `JANELA_SERVIDOR.md`: roteiro de 5 dias para as tarefas de servidor, com a lista de aceitação.
- `dados/soak/`: dados brutos da longa duração.
- Scripts em `scripts/qa/`: `soak.py`, `load.py`, `rbac_matrix.py`, `security_probe.py` e `rustsec_check.py`.

Resultados:
- **Longa duração:** 60 min com 11 falhas provocadas, todas recuperadas sozinhas.
  - Encoder de volta em 1,2 s depois do SIGKILL.
  - Decoder de volta 1,9 a 3,1 s depois do SRT voltar.
  - 0 erros da API.
- **Carga:** 733 requisições/s com 20 painéis, p95 68 ms, 0 erros; canais firmes a 30 fps.
- **Testes:** 335 Rust e 25 web; clippy e oxlint sem avisos.

Defeitos achados e corrigidos (13 funcionais e 7 de segurança; lista em `TEST_REPORT.md` §6):
- Erro numa saída derrubava o canal inteiro. A limpeza do HLS disputava com o `hlssink2` e levava o canal a `FALHA`. Agora a saída sai sozinha com `SAIDA_FALHOU` e tenta de novo a cada 30 s.
- Saída SRT cifrada ou BISS a quente era recusada. O editor reiniciava o canal ao mexer em saídas. `GET`→`PATCH` de saída dava 422.
- Medidores 1×/s (agora 5×/s) e `AUDIO_SILENCIO` inexistente (migration 0006). Miniatura a cada 2 s (agora 1 s). Estatísticas SRT incompletas na tela.
- Limite de requisições travava o multiview com 5 ou mais canais. Limite de WebSocket por usuário não existia (agora 20).
- `serde_json` com estouro de pilha e `libsqlite3-sys` com CVE: `sqlx` 0.9. DNS rebinding no webhook. `Origin` no WebSocket.

Observações para a janela do servidor:
- **O1:** a memória do decoder sobe ~3 MB por reconexão nos primeiros minutos e vai se firmando; falta confirmar numa noite inteira.
- **O2:** o estimador de capacidade sobra ~3× nesta máquina; calibrar no T1.10.

## Fase 6 — Operação (em emulação) — ✅ aprovada em 2026-12-10

Lacunas da Fase 5 fechadas, com teste:

| Item | O que ficou | Testes |
|---|---|---|
| US-1.2 papéis de rede | `GET/PATCH /system/network` (migration 0007); tela Sistema → Rede; entradas e saídas UDP/RTP só em interface de mídia; `REDE_SEM_LINK`; sempre uma de gestão | 4 na API, `Network.test`, 2 no editor |
| US-2.1 validação | O editor chama `POST /channels/validate` 400 ms depois da última tecla; Salvar só libera sem erro; `?channel_id=` para editar | 1 na API, 1 no editor |
| US-9.1 alerta sonoro | Dois bipes em alarme crítico novo; liga e desliga por navegador | `criticalAlert.test` (3) |
| US-1.1 hardware no assistente | `GET /setup` lista DeckLink e GPU (driver e NVENC pelo `nvidia-smi`) até concluir; assistente em 2 etapas | 1 na API, `nvidia_smi`, `Setup.test` (2) |

Operação:
- `.github/workflows/seguranca.yml`: matriz de permissões, `security_probe.py`, RustSec e
  `npm audit` toda segunda e em PR dos scripts. Falha só com problema novo.
- `docs/05-operacao/`:
  - `DEPLOYMENT_GUIDE.md`: instalação, atualização, volta de versão e remoção;
  - `OBSERVABILITY.md`: alarmes, notificações, Prometheus e retenção;
  - `RUNBOOK.md`: do sintoma à solução;
  - `USER_MANUAL.md`: o painel, menu a menu.
- `docs/04-qa/DEMO_FASE_6.md`: passo a passo de teste por menu, com 7 telas gravadas por
  `scripts/demo-fase-6.py` num navegador real.
- Correção visual: o Mosaico sem canais mostrava uma faixa vazia.

Cobertura das histórias: **77 de 95** critérios com teste automatizado, 9 em emulação com
conferência no servidor, 8 só no servidor, **1 ⚠️** (US-10.2: o aviso de reinício não estima
os segundos) e **nenhum ❌**.

## Progresso por fase

| Fase | Entregáveis | Estado |
|---|---|---|
| 1 — Produto | `docs/01-produto/PRD.md`, `USER_STORIES.md`, `USER_FLOWS.md` | ✅ Aprovada em 2026-12-06 |
| 2 — Arquitetura | `ARCHITECTURE.md`, `DATABASE_SCHEMA.md`, `API_SPEC.md` + `openapi.yaml`, `SECURITY_AND_COMPLIANCE.md`, `ADR/001–005` | ✅ Aprovada em 2026-12-06 |
| 3 — Planejamento | `EXECUTION_PLAN.md`, `CONTRIBUTING.md`, `STYLE_GUIDE.md`, setup do repositório | ✅ Aprovada em 2026-12-06 |
| 4 — Desenvolvimento | Milestones do plano de execução | 🔄 Lote A: 5 de 10 · Lote B: ✅ validado (42 de 47; 5 no servidor) · Lote C: ✅ validado (20 de 24; 4 no servidor) · Lote D: ✅ validado (18 de 21; 3 no servidor) · Lote E: ✅ validado (32 de 35; 3 no servidor) |
| 5 — QA | `TEST_REPORT.md`, `SECURITY_AUDIT.md`, `JANELA_SERVIDOR.md` | ✅ Aprovada (2026-12-09). Medidas de hardware na janela do servidor |
| 6 — Operação | CI de segurança semanal, `DEPLOYMENT_GUIDE.md`, `OBSERVABILITY.md`, `RUNBOOK.md`, `USER_MANUAL.md`, 4 lacunas | ✅ Aprovada (2026-12-10) |

## Marco M0 — Setup (Fase 3)

| Tarefa | Situação |
|---|---|
| T0.1 Workspace Cargo com 5 crates, lints e toolchain | ✅ |
| T0.2 Testes de fumaça (IPC, GStreamer 1.24, pipeline sintético, `/healthz`) | ✅ 9 testes Rust |
| T0.3 `morfeu-worker check` | ✅ |
| T0.4 Interface web (Vite, React 19, TypeScript, oxlint, Prettier, Vitest) | ✅ 1 teste, build ok |
| T0.5 Docker Compose de desenvolvimento | ⚠️ Arquivos prontos; **não testado** (o Docker Hub não é acessível daqui; o contêiner de emulação do Lote E foi testado sobre uma base local) |
| T0.6 `.env.example`, `.editorconfig`, `.gitignore`, `Makefile` | ✅ `make check` verde |
| T0.7 CI mínima (GitHub Actions) | ✅ Arquivo válido; roda quando o repositório existir |
| T0.8 `CONTRIBUTING.md`, `STYLE_GUIDE.md`, `EXECUTION_PLAN.md` | ✅ |

## Verificações feitas

- Fase 2: `openapi.yaml` validado; 16 diagramas Mermaid renderizados sem erro.
- Fase 3: `make check` verde (fmt, clippy sem avisos, 9 testes Rust, lint/tipos/teste/build da web); `morfeu-api` respondeu `/healthz` rodando; diagrama do plano renderizado.
- `morfeu-worker check` no ambiente de desenvolvimento: todos os elementos de emulação presentes (SRT, decodificadores, `hlssink2`, `cccombiner` e o `fdkaacenc` compilado pelo pacote); ausentes os de produção esperados (DeckLink, NVENC).
- Lote D: TSDuck decifra as saídas BISS-1 e BISS-E; ffprobe confirma HE-AAC v1 e v2; ffmpeg lê a legenda no TS; `openapi.yaml` validado.
- Fase 6: suíte completa (341 Rust + 35 web), clippy, oxlint e tsc sem avisos; matriz de permissões (406, sem desvio), `security_probe.py` (31/31) e RustSec (só os 2 aceitos); roteiro com navegador real (`demo-fase-6.py`).
- Fase 5: suíte completa (335 Rust + 25 web) e clippy sem avisos com os binários finais; longa duração, carga, matriz de permissões e `security_probe.py` repetidos depois das últimas correções; `nginx -t` na configuração nova.
- Lote E: suíte completa (330 Rust + 20 web), clippy e oxlint sem avisos; `openapi.yaml` validado pelo Redocly; `.deb` instalado num Ubuntu 24.04 limpo e usado por HTTPS; contêiner de emulação `healthy` e painel usado num navegador (Chromium); `systemd-analyze security`, `nft -c`, `lintian` e `shellcheck` limpos.

## Ambiente de desenvolvimento usado

Ubuntu 24.04, GStreamer 1.24.2, Rust estável 1.97, Node 22, x264, libdvbcsa, TSDuck 3.45 (pacote oficial do GitHub), ffmpeg, plugin `fdkaac` compilado por `packaging/fdkaac/build.sh`.

## Próximo passo

**Fases 1 a 6 aprovadas: o desenvolvimento em emulação está completo.** O que falta depende do servidor de referência: a janela de 4 a 5 dias do
`JANELA_SERVIDOR.md` (T1.6–T1.10, T4.9, T4.10, T5.14, T6.8, T7.4, T7.6, T7.7, T9.8, T10.5,
T11.6, T12.6, T15.5, T15.7) e a aceitação assinada.

As medidas de hardware seguem o roteiro `JANELA_SERVIDOR.md` quando o servidor chegar.
