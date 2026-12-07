# EXECUTION_PLAN — Morfeu

> **Status:** Rascunho v0.1 — aguardando aprovação (Gate da Fase 3)
> Base: `docs/01-produto` (aprovada) e `docs/02-arquitetura` (aprovada).

---

## 1. Como ler este plano

- **Marco (M):** um bloco vertical que entrega algo testável de ponta a ponta.
- **Lote:** um grupo de marcos apresentado para validação. Ao fim de cada lote, o trabalho para até você dar "APROVADO".
- **Tarefa (T):** no máximo **2 horas** de trabalho, com critério de pronto verificável.
- **Ambiente:** 💻 roda em modo emulação (sem DeckLink nem GPU; pode ser feito na nuvem ou no notebook) · 🖥️ exige o servidor de referência com DeckLink e GPU.
- **US:** história de usuário atendida (`USER_STORIES.md`).

### 1.1 Definição de pronto (vale para toda tarefa)

1. O código compila sem avisos (`cargo clippy -D warnings`, `npm run lint`).
2. Há testes do caminho feliz **e** dos casos de erro da tarefa, e toda a suíte passa.
3. A formatação está aplicada (`cargo fmt`, `prettier`).
4. O `STATUS.md` está atualizado; decisões novas viram ADR.
5. O commit segue o Conventional Commits (`CONTRIBUTING.md`).

---

## 2. Visão geral dos lotes

```mermaid
flowchart LR
    M0[M0 Setup<br/>Fase 3] --> L1
    subgraph L1["Lote A — PoC"]
        M1[M1 Prova de conceito<br/>dos riscos]
    end
    L1 --> L2
    subgraph L2["Lote B — Encoder ponta a ponta"]
        M2[M2 Domínio] --> M3[M3 API base e acesso]
        M2 --> M4[M4 Worker encoder]
        M3 --> M5[M5 Controle de canais]
        M4 --> M5
    end
    L2 --> L3
    subgraph L3["Lote C — Externa via SRT"]
        M6[M6 SRT] --> M7[M7 Decoder IRD]
        M6 --> M8[M8 Saídas a quente e HLS]
    end
    L3 --> L4
    subgraph L4["Lote D — Broadcast"]
        M9[M9 SCTE-35]
        M10[M10 Closed caption]
        M11[M11 BISS]
    end
    L4 --> L5
    subgraph L5["Lote E — Operação"]
        M12[M12 Alarmes] --> M13[M13 Interface web]
        M14[M14 Presets, MPTS, transcoder]
        M15[M15 Empacotamento e emulação]
    end
    L5 --> F5[Fase 5 QA] --> F6[Fase 6 Operação]
```

| Lote | Marcos | O que você consegue ver funcionando no fim | Tarefas | Horas estimadas |
|---|---|---|---|---|
| — | M0 | Repositório montado, testes passando (esta fase) | 8 | 10 |
| **A** | M1 | Relatório da PoC com os 6 riscos medidos | 10 | 18 |
| **B** | M2–M5 | Criar um canal encoder pela API e vê-lo no ar em UDP, com login, auditoria e reinício automático | 45 | 78 |
| **C** | M6–M8 | **Cenário da externa:** SRT chegando, saindo em SDI e em HLS para a Íris | 24 | 38,5 |
| **D** | M9–M11 | Breaks SCTE-35, closed caption e BISS funcionando | 20 | 34 |
| **E** | M12–M15 | Painel web completo, alarmes por SNMP/webhook, pacote instalável | 35 | 62 |
| | | **Total** | **142** | **~240 h** |

As horas são de trabalho de desenvolvimento; o calendário depende das janelas de teste no servidor (tarefas 🖥️) e das aprovações dos lotes.

---

## 3. Marcos e tarefas

### M0 — Setup do repositório (Fase 3) 💻

| ID | Tarefa | Depende | h | Pronto quando |
|---|---|---|---|---|
| T0.1 | Workspace Cargo com 5 crates, lints e toolchain fixada | — | 1 | `cargo build` sem avisos |
| T0.2 | Testes de fumaça: protocolo IPC, GStreamer 1.24+, pipeline sintético, `/healthz` | T0.1 | 1,5 | `cargo test` verde |
| T0.3 | Comando `morfeu-worker check` (elementos de emulação e de produção) | T0.1 | 1 | Lista presentes e ausentes |
| T0.4 | Interface `web/` com Vite, React, TypeScript, ESLint, Prettier, Vitest | — | 1,5 | `lint`, `test` e `build` verdes |
| T0.5 | Docker Compose de desenvolvimento com GStreamer e Rust | T0.1 | 1,5 | Arquivos prontos (validados na primeira máquina com Docker) |
| T0.6 | `.env.example`, `.editorconfig`, `.gitignore`, `Makefile` | — | 1 | `make check` roda tudo |
| T0.7 | CI mínima (GitHub Actions): fmt, clippy, testes, web | T0.2, T0.4 | 1 | Workflow válido |
| T0.8 | `CONTRIBUTING.md`, `STYLE_GUIDE.md` e este plano | — | 1,5 | Aprovados no gate |

### M1 — Prova de conceito dos riscos (Lote A)

Objetivo: medir os 6 riscos da §9 do `ARCHITECTURE.md` **antes** de construir o produto. O código da PoC fica em `poc/` e não vai para produção.

| ID | Tarefa | Amb. | Depende | h | Pronto quando |
|---|---|---|---|---|---|
| T1.1 | Instalar TSDuck (analisador TS) e criar o verificador `scripts/tr101290.py` | 💻 | M0 | 1 | Analisa um TS e devolve erros P1/P2 |
| T1.2 | Pipeline encoder sintético → `mpegtsmux` CBR → UDP, medido pelo TSDuck | 💻 | T1.1 | 2 | 0 erros P1/P2 em 10 min |
| T1.3 | Troca para slate com `fallbackswitch` (compilar `gst-plugins-rs` se o pacote não existir) | 💻 | T1.2 | 2 | Troca ≤ 1 s, 0 erros P1 |
| T1.4 | SRT caller/listener em loopback com carimbo de tempo no vídeo, medindo latência | 💻 | T1.2 | 2 | Latência medida e registrada |
| T1.5 | BISS-1 com libdvbcsa: protótipo cifra e TSDuck decifra | 💻 | T1.2 | 2 | TSDuck decifra com a mesma chave |
| T1.6 | Preparar o servidor: Ubuntu 24.04, driver NVIDIA, Desktop Video, GStreamer com `nvcodec` e `decklink` | 🖥️ | — | 2 | `morfeu-worker check` sem ausências |
| T1.7 | Capacidades do NVENC: codificação entrelaçada e número de sessões | 🖥️ | T1.6 | 1 | ADR-005 atualizado com o resultado |
| T1.8 | Latência glass-to-glass SDI → SRT → SDI com claquete de vídeo | 🖥️ | T1.4, T1.6 | 2 | ≤ 400 ms ou plano de ajuste |
| T1.9 | Captura VANC: CC 608/708 e SCTE-104 de um sinal de teste | 🖥️ | T1.6 | 2 | Dados extraídos; decidir se `morfeuvanc` é necessário |
| T1.10 | Teste de carga com 4 canais e todas as saídas por 1 h + relatório da PoC | 🖥️ | T1.7 | 2 | Relatório em `docs/04-qa/POC_REPORT.md`; ADRs revistos |

> **Lote A — validação:** apresento o relatório da PoC. Se algum risco falhar, a arquitetura é revista antes do Lote B.

### M2 — Domínio: tipos, validação e regras (Lote B) 💻

| ID | Tarefa | Depende | h | US | Pronto quando |
|---|---|---|---|---|---|
| T2.1 | Tipos de configuração do canal (`morfeu-proto`): vídeo, áudio, TS, SCTE, CC, perda de entrada | M1 | 2 | 2.1–2.4 | Serializa igual ao exemplo do `DATABASE_SCHEMA.md` |
| T2.2 | Tipos de entrada e saída (SDI, SRT, UDP/RTP, HLS) e de segredo mascarado | T2.1 | 2 | 2.3, 3.1 | Testes de ida e volta JSON |
| T2.3 | Mensagens IPC (comandos, estado, métricas, eventos) e enquadramento por linha | T2.1 | 1,5 | — | Testes de mensagens parciais e inválidas |
| T2.4 | Validação de faixas (bitrate, GOP, latência SRT, segmento HLS) com erros por campo | T2.1 | 2 | 2.1 | Mensagens iguais às do `API_SPEC.md` §3 |
| T2.5 | Validação de PIDs (reservados, duplicados) e do bitrate total do TS com folga mínima de 10% (ADR-006) | T2.4 | 1,5 | 2.4 | Casos de borda da US-2.4 cobertos |
| T2.6 | Validação de áudio (formato × bitrate, pares, idioma) | T2.4 | 1 | 2.2 | Casos de borda da US-2.2 |
| T2.7 | Detecção de conflitos de rede e de porta SDI (regra pura) | T2.2 | 1,5 | 2.3, 3.1 | Conflitos de listener, multicast e SDI detectados |
| T2.8 | Estimador de capacidade (tabela de custos por operação) | T2.2 | 1,5 | 9.3 | Usa números da PoC; testes com 4 canais |
| T2.9 | Máquina de estados do canal (transições válidas e inválidas) | T2.1 | 1,5 | 10.2, 10.3 | Todas as transições do User Flow 5 testadas |

### M3 — API base, autenticação e auditoria (Lote B) 💻

| ID | Tarefa | Depende | h | US | Pronto quando |
|---|---|---|---|---|---|
| T3.1 | SQLite com `sqlx`, PRAGMAs e migration inicial (usuários, sessões, tokens, ajustes) | M0 | 2 | — | Migrations aplicadas em teste |
| T3.2 | Erros Problem Details, `request_id` e logs estruturados | T3.1 | 1,5 | — | Formato igual ao `API_SPEC.md` §3 |
| T3.3 | Hash de senha Argon2id e política de senha | T3.1 | 1,5 | 11.1 | Testes de senha fraca e forte |
| T3.4 | Login, logout, sessão por cookie e token CSRF | T3.3 | 2 | 11.1 | Testes de cookie, expiração e CSRF ausente |
| T3.5 | Bloqueio por tentativas e mensagem genérica de login | T3.4 | 1 | 11.1 | 5 falhas → 423 |
| T3.6 | Middleware de RBAC e matriz de permissões | T3.4 | 2 | 11.1 | Teste de cada perfil × cada permissão |
| T3.7 | Tokens de API (criação, hash, revogação, permissões explícitas) | T3.6 | 1,5 | 5.2, 11.1 | Token aparece uma vez; revogado → 401 |
| T3.8 | Auditoria com cadeia de hashes, mascaramento e verificação | T3.1 | 2 | 11.2 | Alteração manual detectada por `/audit/verify` |
| T3.9 | Endpoints do assistente de configuração inicial | T3.3, T3.8 | 2 | 1.1 | Casos de borda da US-1.1 |
| T3.10 | CRUD de usuários, desbloqueio e reset de senha | T3.6 | 2 | 11.1 | Último Admin não pode ser removido |
| T3.11 | Limite de requisições por sessão e token | T3.6 | 1 | — | 429 com `Retry-After` |
| T3.12 | Consulta e exportação CSV da auditoria (paginação por cursor) | T3.8 | 1,5 | 11.2 | Filtros e cursor testados |

### M4 — Worker encoder (Lote B)

| ID | Tarefa | Amb. | Depende | h | US | Pronto quando |
|---|---|---|---|---|---|---|
| T4.1 | Leitura da configuração em `/run` e montagem da fonte (teste ou DeckLink) | 💻 | T2.1 | 2 | 2.1 | Fonte escolhida pelo tipo de entrada |
| T4.2 | Ramo de vídeo: escolha do codificador (`auto`, NVENC, x264), parâmetros e 4:2:0 forçado (achado A2) | 💻 | T4.1 | 2 | 2.1 | Perfil High 4:2:0 conferido no TS |
| T4.3 | Ramo de áudio: seleção de pares, AAC e MP2, medidores | 💻 | T4.1 | 2 | 2.2 | Níveis publicados |
| T4.4 | Multiplexação TS com PSI/SI e CBR, PCR fixo em 35 ms e teste de matriz na CI (ADR-006) | 💻 | T4.2, T4.3 | 2 | 2.4 | TSDuck: PIDs e nomes corretos, 0 erros P1/P2 em toda a matriz |
| T4.5 | Saída UDP/RTP com interface de mídia e TTL | 💻 | T4.4 | 1 | 2.3 | Recebido por `tsp` |
| T4.6 | Servidor IPC no socket Unix (ping, estado, métricas por segundo) | 💻 | T2.3 | 2 | 9.1 | Cliente de teste recebe métricas |
| T4.7 | Slate com congelamento e troca (`fallbackswitch` com espera ≤ 300 ms; congelamento como fonte de reserva, achado A3) | 💻 | T4.4, T1.3 | 2 | 10.4 | Perda de entrada → slate ≤ 1 s, 0 erros P1 |
| T4.8 | Miniatura de preview em baixa prioridade | 💻 | T4.1 | 1,5 | 9.1 | JPEG atualizado; CPU do preview medida |
| T4.9 | Detecção e mudança de formato de entrada (auto-formato) | 🖥️ | T4.1 | 2 | 2.1 | Troca 1080i → 720p tratada |
| T4.10 | Encoder com DeckLink e NVENC/x264 reais, incluindo áudio embutido do SDI (seleção de pares) | 🖥️ | T4.9 | 2 | 2.1, 2.2 | Canal real no ar com 0 erros P1/P2 |
| T4.11 | TSID, ONID, nome do serviço e provedor no TS (tabela SDT e PAT), que o `mpegtsmux` 1.24 não expõe (achado A7) | 💻 | T4.4 | 2 | 2.4 | TSDuck mostra TSID e nome do serviço configurados |
| T4.12 | HE-AAC v1/v2 por faixa, ao lado do AAC-LC (padrão): compilar o `fdkaacenc` (achado A8) no pacote — **feito no Lote D**: plugin compilado com a fdk-aac 2.0.3 (achado A14) | 💻 | T4.3 | 2 | 2.2 | Faixa HE-AAC no ar, conferida no TS |

### M5 — Controle de canais (Lote B)

| ID | Tarefa | Amb. | Depende | h | US | Pronto quando |
|---|---|---|---|---|---|---|
| T5.1 | Migration de canais, entradas, saídas, `network_binding`, `secret`, `sdi_port` | 💻 | T3.1 | 2 | — | Índices de unicidade testados |
| T5.2 | Cofre de segredos AES-256-GCM e chave mestra | 💻 | T5.1 | 2 | 8.1 | Segredo nunca aparece em log nem em JSON |
| T5.3 | `POST /channels/validate` e `POST /channels` | 💻 | T2.4–T2.8, T5.2 | 2 | 2.1 | Conflitos → 409; capacidade → 422 |
| T5.4 | `GET/PATCH/DELETE /channels` com ETag e `If-Match` | 💻 | T5.3 | 2 | 10.2 | 412 com quem alterou |
| T5.5 | Supervisor: systemd por D-Bus e supervisor de emulação (processos filhos) | 💻 | T4.6 | 2 | 10.3 | Os dois implementam a mesma interface |
| T5.6 | Escrita atômica da configuração em `/run` e start/stop/restart | 💻 | T5.5 | 2 | 10.2 | Idempotência e confirmação por nome |
| T5.7 | Cliente IPC na API e estado ao vivo em memória | 💻 | T5.6 | 2 | 9.1 | Estado reflete o worker em ≤ 2 s |
| T5.8 | WebSocket `channel.status` e `config.changed` | 💻 | T5.7 | 2 | 9.1 | Assinatura por tópico testada |
| T5.9 | Watchdog: falha do worker, 5 em 10 min → `FALHA` | 💻 | T5.7 | 1,5 | 10.3 | Teste matando o processo |
| T5.10 | Retomada no boot (`autostart`) e detecção de hardware ausente | 💻 | T5.6 | 1,5 | 10.3 | Fluxo 7 dos User Flows testado |
| T5.11 | `actions/apply` com rollback automático | 💻 | T5.6 | 2 | 10.2 | Configuração rejeitada volta à anterior |
| T5.12 | Canal protegido e `CHANNEL_PROTECTED` | 💻 | T5.6, T3.6 | 1 | 10.2 | Operador recebe 403 |
| T5.13 | Upload e recodificação de slate | 💻 | T5.1 | 1,5 | 10.4 | Arquivo malformado → 415 |
| T5.14 | Unidade systemd `morfeu-worker@.service`, regra polkit e detecção das portas SDI reais (parte de produção do T5.10) | 🖥️ | T5.5 | 2 | 10.3 | API controla só `morfeu-worker@*`; portas da DeckLink listadas |

> **Lote B — validação:** demonstração na nuvem (emulação) e no servidor: login, criar canal pela API, canal no ar em UDP, matar o processo e ver o retorno automático, auditoria registrada.

### M6 — SRT (Lote C)

| ID | Tarefa | Amb. | Depende | h | US | Pronto quando |
|---|---|---|---|---|---|---|
| T6.1 | Saída SRT caller/listener/rendezvous com passphrase e tamanho de chave | 💻 | M5 | 2 | 3.1 | Conexão cifrada em loopback |
| T6.2 | Estatísticas SRT por segundo (RTT, perdas, retransmissões) | 💻 | T6.1 | 1,5 | 3.1 | Publicadas no IPC e no WebSocket |
| T6.3 | Reconexão com backoff e estado `RECONECTANDO` | 💻 | T6.1 | 1,5 | 3.1 | Destino derrubado e restaurado no teste |
| T6.4 | Entrada SRT listener com Stream ID e lista de IPs | 💻 | T6.1 | 2 | 3.2 | Stream ID e IP errados → recusado |
| T6.5 | Detecção de codec e formato na entrada; `CODEC_NAO_SUPORTADO` | 💻 | T6.4 | 1,5 | 3.2 | VP9 de teste gera alarme |
| T6.6 | Alarmes de SRT: autenticação, perda alta, entrada instável | 💻 | T6.2 | 1,5 | 3.1, 3.2 | Eventos gerados com persistência |
| T6.7 | Regra: passphrase obrigatória em portas expostas | 💻 | T6.4 | 1 | — | Validação testada |
| T6.8 | Teste com kit de externa real pela internet (4G/5G) | 🖥️ | T6.4 | 2 | 3.2 | Conexão estável por 30 min |

### M7 — Decoder / IRD (Lote C)

| ID | Tarefa | Amb. | Depende | h | US | Pronto quando |
|---|---|---|---|---|---|---|
| T7.1 | Pipeline decoder: demux, seleção de serviço em MPTS | 💻 | M6 | 2 | 4.1 | Serviço escolhido por Service ID |
| T7.2 | Decodificação de vídeo (software na emulação, NVDEC no servidor) | 💻 | T7.1 | 1,5 | 4.1 | H.264, HEVC e MPEG-2 decodificados |
| T7.3 | Escala, desentrelaçamento e conversão de cadência para a saída | 💻 | T7.2 | 2 | 4.1, 12.1 | Formatos diferentes convertidos |
| T7.4 | Áudio decodificado (💻 feito) e pass-through SMPTE 337 até a DeckLink (🖥️) | 💻🖥️ | T7.1 | 2 | 4.1 | Dolby passa intacto |
| T7.5 | Perda de entrada: congelar e depois slate, saída nunca sem sinal | 💻 | T7.3 | 1,5 | 4.1 | Linha do tempo do User Flow 5.1 |
| T7.6 | Saída SDI na DeckLink com áudio embutido | 🖥️ | T7.5 | 2 | 4.1 | Switcher recebe o sinal |
| T7.7 | Genlock na referência e alarme `REF_AUSENTE` | 🖥️ | T7.6 | 1,5 | 4.2 | Saída travada; alarme sem referência |
| T7.8 | Contagem de erros de continuidade e `TS_ERROS_CC` | 💻 | T7.1 | 1 | 4.1 | Erros injetados são contados |

### M8 — Saídas a quente e HLS (Lote C)

| ID | Tarefa | Amb. | Depende | h | US | Pronto quando |
|---|---|---|---|---|---|---|
| T8.1 | Adicionar e remover saídas com o canal no ar (`tee` + filas com vazamento) | 💻 | M5 | 2 | 2.3 | Outras saídas sem interrupção (TSDuck) |
| T8.2 | Saída travada não afeta as outras | 💻 | T8.1 | 1 | 2.3 | Destino lento simulado |
| T8.3 | Endpoints de saídas (`/outputs`) e ativar/desativar | 💻 | T8.1 | 1,5 | 2.3 | Limite de 6 saídas |
| T8.4 | Escada ABR com GOP alinhado | 💻 | T8.1 | 2 | 5.1 | IDR no mesmo instante em todos os perfis |
| T8.5 | `hlssink2` (achado A12), playlist master e `ENDLIST` ao parar | 💻 | T8.4 | 2 | 5.1 | Player de referência troca de perfil |
| T8.6 | Retenção de segmentos e alarmes de disco | 💻 | T8.5 | 1,5 | 5.1 | Disco a 98% → limpeza antes de parar |
| T8.7 | Configuração do nginx para HLS (cabeçalhos de cache) | 💻 | T8.5 | 1 | 5.1 | `max-age` conforme a arquitetura |
| T8.8 | URLs de saída na API para a Íris (perfil integração) | 💻 | T8.5, T3.7 | 1 | 5.2 | Íris descobre as URLs |

> **Lote C — validação:** o cenário âncora 1 (externa do Sergipano) de ponta a ponta: kit SRT → Morfeu → SDI no switcher e HLS para a Íris.

### M9 — SCTE-35 (Lote D)

| ID | Tarefa | Amb. | Depende | h | US | Pronto quando |
|---|---|---|---|---|---|---|
| T9.1 | Codificação e decodificação de `splice_insert` (biblioteca pura, com testes de bytes) | 💻 | M2 | 2 | 6.1 | Bate com exemplos da norma |
| T9.2 | Parser de SCTE-104 (`splice_request_data`) | 💻 | T9.1 | 2 | 6.1 | Mensagens válidas e malformadas testadas |
| T9.3 | Elemento `morfeuscte`: inserção no `mpegtsmux` com PTS alinhado | 💻 | T9.1 | 2 | 6.1 | TSDuck mostra o SCTE-35 no PID certo |
| T9.4 | Forçar IDR no ponto de corte (principal e ABR) | 💻 | T9.3 | 1,5 | 6.1 | IDR no quadro do corte |
| T9.5 | Tags `CUE-OUT`/`CUE-IN` no HLS e segmento no ponto de corte | 💻 | T9.4, T8.5 | 2 | 6.1 | Playlist conferida |
| T9.6 | API `/splices` idempotente e `auto_return` | 💻 | T9.3 | 1,5 | 6.2 | Duplo clique não duplica |
| T9.7 | Log de eventos SCTE e endpoint `/events` | 💻 | T9.3 | 1 | 6.1 | Eventos filtráveis |
| T9.8 | SCTE-104 real vindo do playout pela DeckLink | 🖥️ | T9.2, T1.9 | 2 | 6.1 | Break do playout aparece no TS |

### M10 — Closed caption (Lote D)

| ID | Tarefa | Amb. | Depende | h | US | Pronto quando |
|---|---|---|---|---|---|---|
| T10.1 | CC 608/708 do VANC para SEI no H.264/HEVC | 💻 | M4 | 2 | 7.1 | Decoder de referência mostra as legendas |
| T10.2 | WebVTT na saída HLS (±200 ms) | 💻 | T10.1, T8.5 | 2 | 7.1 | Player exibe as legendas |
| T10.3 | Indicador de presença e alarme `CC_AUSENTE` | 💻 | T10.1 | 1 | 7.1 | Alarme após o tempo configurado |
| T10.4 | Preservação do CC no transcoder e inserção no VANC do decoder | 💻 | T10.1, M7 | 2 | 4.1, 12.1 | CC sobrevive a mudança de resolução |
| T10.5 | Validação com sinal real de legenda da emissora | 🖥️ | T10.1 | 1,5 | 7.1 | Legenda correta no ar de teste |

### M11 — BISS (Lote D)

| ID | Tarefa | Amb. | Depende | h | US | Pronto quando |
|---|---|---|---|---|---|---|
| T11.1 | Ligação com a libdvbcsa (FFI isolada num módulo com `unsafe` revisado) | 💻 | T1.5 | 2 | 8.1 | Testes de vetor conhecido |
| T11.2 | Elemento `morfeubiss` (cifrar), seleção de PIDs, pacotes curtos marcados como no TSDuck (achado A4) | 💻 | T11.1 | 2 | 8.1 | TSDuck decifra para o original byte a byte |
| T11.3 | BISS-E: decifrar a palavra de sessão com o ID | 💻 | T11.2 | 2 | 8.1 | Vetores BISS-E conferidos |
| T11.4 | Decifração na entrada do decoder e `BISS_CHAVE_INVALIDA` | 💻 | T11.2, M7 | 1,5 | 8.2 | Chave errada → slate e alarme |
| T11.5 | Revelação auditada de chaves e mascaramento | 💻 | T5.2 | 1 | 8.1 | Só A e E revelam |
| T11.6 | Interoperabilidade com IRD comercial da emissora | 🖥️ | T11.3 | 2 | 8.1 | IRD decodifica BISS-1 e BISS-E |
| T11.7 | Passphrase SRT fora de logs, exportação e respostas | 💻 | T6.1 | 1 | 8.3 | Teste procura o segredo em toda saída |

> **Lote D — validação:** break do playout virando SCTE-35 no TS e no HLS; legenda aparecendo num decoder; IRD comercial decifrando o BISS.

### M12 — Alarmes, notificações e métricas (Lote E) 💻

| ID | Tarefa | Depende | h | US | Pronto quando |
|---|---|---|---|---|---|
| T12.1 | Migration de alarmes, eventos, outbox, métricas | M5 | 1,5 | 9.2 | Definições semeadas |
| T12.2 | Motor de alarmes: limite, persistência, histerese, intermitente | T12.1 | 2 | 9.2 | Testes de "piscar" |
| T12.3 | Endpoints de alarmes ativos, histórico, reconhecimento, definições | T12.2 | 2 | 9.2 | Paginação e filtros |
| T12.4 | Outbox e webhook com HMAC e novas tentativas | T12.2 | 2 | 9.2 | Receptor fora do ar → 3 tentativas |
| T12.5 | SNMP traps v2c e v3 + MIB do Morfeu | T12.4 | 2 | 9.2 | Trap recebido por `snmptrapd` |
| T12.6 | Saúde do servidor (CPU, GPU, RAM, disco, temperatura, rede) | M5 | 2 | 9.3 | Valores coletados no servidor |
| T12.7 | Agregação por minuto e histórico de 24 h | T12.6 | 1,5 | 9.3 | Gráfico com dados |
| T12.8 | `/metrics` no formato Prometheus | T12.6 | 1 | 9.3 | Raspado pelo Prometheus |
| T12.9 | Tarefa de retenção (métricas, eventos, auditoria, exclusões lógicas, anonimização) | T12.1 | 1,5 | 11.2 | Prazos do `DATABASE_SCHEMA.md` §4 |

### M13 — Interface web (Lote E) 💻

| ID | Tarefa | Depende | h | US | Pronto quando |
|---|---|---|---|---|---|
| T13.1 | Cliente da API gerado do OpenAPI, tratamento de erros e sessão | M3 | 2 | — | Tipos gerados na CI |
| T13.2 | Login, troca de senha, bloqueio | T13.1 | 1,5 | 11.1 | Testes de componente |
| T13.3 | Assistente de configuração inicial | T13.1 | 2 | 1.1 | Fluxo 1 dos User Flows |
| T13.4 | Painel multiview: cartões, miniaturas, estado, alarmes | T13.1, M12 | 2 | 9.1 | Atualização em tempo real |
| T13.5 | Medidores de áudio e reconexão do WebSocket | T13.4 | 1,5 | 9.1 | Faixa "sem conexão" |
| T13.6 | Detalhe do canal: preview, estatísticas, log de eventos | T13.4 | 2 | 9.1 | — |
| T13.7 | Editor de canal (vídeo, áudio, TS) com validação por campo | T13.1 | 2 | 2.1–2.4 | Erros da API no campo certo |
| T13.8 | Editor de saídas (SRT, UDP, HLS, SDI, BISS) | T13.7 | 2 | 2.3, 3.1 | — |
| T13.9 | Iniciar, parar com confirmação por nome, aplicar com aviso de interrupção | T13.6 | 1,5 | 10.2 | Fluxos 8 e 9 |
| T13.10 | Botões de break e estado do break | T13.6 | 1 | 6.2 | — |
| T13.11 | Alarmes: lista, histórico, reconhecimento, configuração, destinos | M12 | 2 | 9.2 | — |
| T13.12 | Usuários, tokens, auditoria, sistema e rede | T13.1 | 2 | 11.1, 11.2, 1.2, 9.3 | — |

### M14 — Presets, MPTS, transcoder e importação (Lote E) 💻

| ID | Tarefa | Depende | h | US | Pronto quando |
|---|---|---|---|---|---|
| T14.1 | Presets: CRUD e "salvar como preset" | M5 | 2 | 10.1 | Modelo sem destinos |
| T14.2 | Criar canal a partir de preset | T14.1 | 1 | 10.1 | Operador só escolhe a entrada |
| T14.3 | Exportação e importação de configuração com simulação | T14.1 | 2 | 10.1 | Esquema mais novo → recusado |
| T14.4 | MPTS: migration, remapeamento de PIDs, mux | M5 | 2 | 2.5 | PAT com todos os serviços |
| T14.5 | MPTS: serviço sem entrada continua no mux | T14.4 | 1,5 | 2.5 | Testado com TSDuck |
| T14.6 | Canal transcoder (entrada IP + caminho de codificação) | M7, M8 | 2 | 12.1 | SCTE e CC preservados |
| T14.7 | Telas de presets e MPTS | T14.1, T14.4, M13 | 2 | 10.1, 2.5 | — |

### M15 — Empacotamento e modo emulação (Lote E)

| ID | Tarefa | Amb. | Depende | h | Pronto quando |
|---|---|---|---|---|---|
| T15.1 | Pacote `.deb` (binários, unidades, nginx, migrations) | 💻 | M13 | 2 | Instala numa VM Ubuntu limpa |
| T15.2 | Endurecimento systemd e nftables | 💻 | T15.1 | 2 | `systemd-analyze security` com nota boa |
| T15.3 | TLS no nginx e cabeçalhos de segurança | 💻 | T15.1 | 1,5 | Teste de cabeçalhos |
| T15.4 | Modo emulação para o notebook (fontes de teste, sem GPU) | 💻 | T15.1 | 2 | Roda no notebook como o Chronos |
| T15.5 | Atualização sem derrubar canais | 🖥️ | T15.1 | 1,5 | Canais no ar durante a atualização |
| T15.6 | Backup diário e teste de restauração | 💻 | T15.1 | 1,5 | Restauração testada |
| T15.7 | Teste de aceitação no servidor com os 5 cenários do PRD | 🖥️ | todos | 2 | Lista de verificação assinada |

> **Lote E — validação:** sistema instalado pelo pacote no servidor, painel web completo e os 5 cenários do PRD executados.

> **Como ficou (2026-12-07):** M12, M13 e M14 concluídos em emulação; M15 concluído menos T15.5 e T15.7 (servidor). O pacote foi instalado num Ubuntu 24.04 limpo e usado por HTTPS; o modo emulação virou um contêiner com o mesmo `.deb` (`deploy/emulacao/`). Detalhes e pendências em `STATUS.md` e `docs/04-qa/DEMO_LOTE_E.md`.

---

## 4. Caminho crítico e paralelismo

- **Caminho crítico:** M0 → M1 → M2 → M4 → M5 → M6 → M8 → M9 → M13 → M15.
- **Dá para paralelizar:** M3 com M4; M7 com M8; M10 e M11 entre si; M12 com M14.
- **Tarefas 🖥️** podem ser agrupadas em janelas de teste no servidor. Até o servidor chegar, o trabalho segue em emulação e as tarefas 🖥️ ficam acumuladas.

## 5. Riscos do plano

| Risco | Efeito | Resposta |
|---|---|---|
| Servidor de referência atrasa | Tarefas 🖥️ e o Lote A param | Fazer as tarefas 💻 da PoC primeiro; usar um servidor parado da emissora com uma GPU emprestada |
| `gst-plugins-rs` não empacotado no Ubuntu 24.04 | Compilação extra | T1.3 inclui a compilação dos plugins necessários e o script fica no repositório |
| PoC reprova um risco | Revisão da arquitetura | O plano é refeito a partir de M2; os ADRs mostram o que muda |
| Tempo de compilação alto | Ciclos lentos | Cache de compilação na CI e no desenvolvimento |
