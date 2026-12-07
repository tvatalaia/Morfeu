# ARCHITECTURE — Morfeu

> **Status:** Rascunho v0.1 — aguardando aprovação (Gate da Fase 2)
> Base: `docs/01-produto/PRD.md` (com as decisões da §10) e `USER_STORIES.md`.
> Decisões estruturais registradas em `docs/02-arquitetura/ADR/`.

---

## 1. Visão geral

O Morfeu é dividido em **três camadas**, com uma regra central: **o sinal no ar nunca depende da interface web nem da API**. Se a API cair, for atualizada ou reiniciada, os canais continuam transmitindo.

| Camada | O que faz | Processo |
|---|---|---|
| **Plano de mídia** | Captura, decodifica, codifica, multiplexa, cifra e envia. Um processo isolado por canal. | `morfeu-worker` (um por canal, unidade systemd `morfeu-worker@<id>`) |
| **Plano de controle** | API REST, WebSocket, autenticação, banco de dados, alarmes, notificações, auditoria | `morfeu-api` |
| **Borda** | HTTPS, entrega dos arquivos HLS e da interface web | `nginx` |

```mermaid
flowchart LR
    subgraph Fontes
        SDIin[SDI de entrada<br/>DeckLink]
        SRTin[SRT caller ou listener]
        UDPin[UDP/RTP multicast]
    end

    subgraph Servidor["Servidor Morfeu (Ubuntu Server LTS)"]
        direction TB
        subgraph Midia["Plano de mídia — um processo por canal"]
            W1[morfeu-worker@canal-1]
            W2[morfeu-worker@canal-2]
            W3[morfeu-worker@canal-3]
            W4[morfeu-worker@canal-4]
        end
        subgraph Controle["Plano de controle"]
            API[morfeu-api<br/>REST + WebSocket]
            DB[(SQLite WAL)]
            SUP[Supervisor<br/>systemd via D-Bus]
            NOT[Despachante de notificações<br/>SNMP trap e webhook]
        end
        NGX[nginx<br/>HTTPS, UI e HLS]
        HLS[(NVMe<br/>segmentos HLS)]
        GPU{{GPU NVIDIA<br/>NVENC e NVDEC}}
        DL{{DeckLink 8K Pro}}
    end

    subgraph Destinos
        SDIout[SDI de saída<br/>switcher]
        SRTout[SRT para parceiros]
        UDPout[UDP multicast<br/>mux da emissora]
        Players[Players HLS<br/>Íris e portal A8SE]
    end

    SDIin --> DL --> W1
    SRTin --> W2
    UDPin --> W3
    W1 & W2 & W3 & W4 <--> GPU
    W2 --> DL --> SDIout
    W1 --> SRTout
    W3 --> UDPout
    W1 & W4 --> HLS --> NGX --> Players
    API <-- IPC por socket Unix --> W1 & W2 & W3 & W4
    API --> SUP -.inicia e para.-> Midia
    API <--> DB
    API --> NOT
    NGX <--> API
    Usuarios([Navegador dos operadores]) --> NGX
    Sistemas([Íris, Chronos e NMS]) --> NGX
```

---

## 2. Stack tecnológica

| Componente | Escolha | Justificativa | Alternativas descartadas |
|---|---|---|---|
| Motor de mídia | **GStreamer 1.24+** com os plugins oficiais e o conjunto `gst-plugins-rs` | Pipelines vivos de longa duração, com ramos adicionados e removidos sem parar o resto (US-2.3); elementos prontos para DeckLink, NVENC/NVDEC, SRT com estatísticas, MPEG-TS com SCTE-35, HLS e troca para slate (`fallbackswitch`); extensível com elementos próprios | **FFmpeg CLI**: um processo por execução, adicionar uma saída exige reiniciar; **libav direto**: tudo teria de ser escrito à mão. Ver ADR-001 |
| Linguagem (workers e API) | **Rust** (edição 2021, toolchain estável) | Bindings oficiais do GStreamer (`gstreamer-rs`), segurança de memória num processo 24/7, binário único sem runtime, os mesmos tipos de configuração no worker e na API | Python (GIL e pausas no caminho de mídia), Go (bindings GStreamer menos maduros), C/C++ (risco de memória). Ver ADR-002 |
| Framework web | **axum** + **tokio** | Assíncrono, WebSocket nativo, maduro no ecossistema Rust | actix-web (equivalente; axum tem integração melhor com tower) |
| Banco de dados | **SQLite em modo WAL** via `sqlx`, com migrations versionadas | Servidor único no MVP; zero administração; backup = copiar um arquivo; transações ACID suficientes para o volume (dezenas de escritas por minuto) | PostgreSQL (mais um serviço para operar sem ganho no MVP; a migração está prevista para a Release 2 de redundância). Ver ADR-003 |
| Supervisão dos canais | **systemd** (unidades template `morfeu-worker@.service`) | Reinício automático, limite de falhas (5 em 10 min, US-10.3), limites de CPU e memória por canal, logs no journald; os canais sobrevivem a reinícios da API | Supervisor próprio dentro da API (a API viraria ponto único de falha). Ver ADR-004 |
| Interface web | **React 19 + TypeScript + Vite**, TanStack Query, componentes Radix | Painel com atualização em tempo real; tipagem dos contratos da API gerada a partir do OpenAPI | Interface renderizada no servidor (pior para o painel ao vivo) |
| Proxy e TLS | **nginx** | Entrega estática eficiente dos segmentos HLS, TLS, limitação de taxa na borda | Servir HLS pela API (desperdiça a API com tráfego de mídia) |
| Criptografia BISS | **libdvbcsa** (LGPL) via elemento GStreamer próprio | Implementação aberta de DVB-CSA usada há anos em projetos de TV | Implementar o CSA do zero (risco de erro de interoperabilidade) |
| SNMP | **net-snmp** (`snmptrap`) chamado pelo despachante | Padrão de mercado, compatível com NMS existentes | Crate Rust de SNMP (menos testado para traps v3) |
| Sincronização de relógio | **chrony** (NTP), com PTP opcional | Horário correto em logs, auditoria e eventos SCTE | — |

### 2.1 Versões mínimas

| Item | Versão |
|---|---|
| Ubuntu Server | 24.04 LTS |
| Kernel | o padrão da 24.04 (HWE permitido) |
| GStreamer | 1.24 ou mais novo (compilado com `nvcodec`, `decklink`, `srt`) |
| gst-plugins-rs | versão compatível com o GStreamer instalado (`fallbackswitch`, `hlssink3`, `closedcaption`) |
| Blackmagic Desktop Video | a mais recente estável no momento da instalação |
| Driver NVIDIA | ramo de produção mais recente (série 550 ou mais nova) |
| Rust | estável mais recente, fixado em `rust-toolchain.toml` |

---

## 3. Plano de mídia (`morfeu-worker`)

### 3.1 Um processo por canal

Cada canal roda num processo próprio, iniciado pelo systemd com o identificador do canal. Ao iniciar, o worker:

1. Lê a configuração em `/run/morfeu/channels/<id>/config.json` (escrita pela API de forma atômica, permissão `0600`, já com os segredos decifrados — o diretório `/run` fica só em memória).
2. Monta o pipeline GStreamer de acordo com o tipo do canal.
3. Abre o socket de controle `/run/morfeu/channels/<id>/ctl.sock`.
4. Publica estado, métricas (1 vez por segundo) e eventos pelo socket.
5. Grava a miniatura de preview em `/run/morfeu/channels/<id>/thumb.jpg`.

A falha de um worker afeta só o próprio canal. O systemd reinicia o processo; a API detecta pelo socket e gera o alarme `CANAL_REINICIADO`.

**Formato da configuração** (`morfeu-proto::worker::WorkerConfig`): o canal (`ChannelSpec`), o modo emulação, o diretório em `/run` e os segredos **à parte**, num mapa `caminho do campo → valor` (`outputs[0].srt.passphrase`), porque os campos secretos sempre se serializam mascarados.

**Isolamento das conexões (Lote C):** a recepção de rede do decoder (`srtsrc`/`udpsrc` → `tsdemux` → decodificador) e cada saída SRT rodam em **pipelines próprios**, ligados ao pipeline do canal por `appsink`/`appsrc` (achados A10 e A13). Quando a conexão cai, só esse pipeline é desmontado e remontado; o canal segue com congelado e slate, e as outras saídas não percebem. Os quadros recebidos são recarimbados na chegada.

**Saídas como blocos (M8):** cada saída é um `gst::Bin` ligado aos `tee` do canal (TS, vídeo cru e áudio cru), sempre atrás de uma fila com vazamento. Entra e sai com o canal no ar (`sync_state_with_parent` e sonda `IDLE` no pad do `tee`). O HLS usa `hlssink2` por perfil (o `hlssink3` não está nos pacotes, A12), GOP fixo de um segmento igual em todos os perfis e playlist master gravada pelo worker.

**Supervisor em emulação (M5):** sem systemd, a própria API sobe cada worker como processo filho, aplica a mesma política de reinício (5 falhas em 10 min) e não repete falhas determinísticas (códigos 2 e 5). Ao encerrar a API em emulação, os workers param junto; em produção eles seguem no ar (ADR-004). O caminho do socket (`<run_dir>/<id>/ctl.sock`) precisa caber nos 108 bytes do `sun_path`; a API confere antes de iniciar.

**Códigos de saída do worker** (o systemd e a API usam para decidir o alarme): 0 parado a pedido · 2 configuração inválida · 3 não entrou no ar em 10 s · 4 erro do pipeline · 5 falha ao iniciar. O SIGTERM do systemd encerra de forma limpa (EOS no mux antes de parar). O worker escreve diagnósticos no stderr, que vai para o journald.

### 3.2 Pipeline do canal ENCODER (SDI → IP)

```mermaid
flowchart LR
    SRC[decklinkvideosrc<br/>decklinkaudiosrc<br/>porta N] --> VANC[Extração VANC<br/>CC 608/708 e SCTE-104]
    SLATE[Slate<br/>imagem e áudio] --> FB
    VANC --> FB[fallbackswitch<br/>troca para slate<br/>em até 1 s]
    FB --> TV{tee de vídeo}
    TV --> ENC[Encoder principal<br/>NVENC ou x264]
    TV --> ABR[Escada ABR<br/>escala e NVENC<br/>até 4 perfis]
    TV --> PRV[Preview<br/>baixa prioridade<br/>JPEG 1 a 5 qps]
    FB --> AUD[Áudio<br/>seleção de pares<br/>AAC, MP2 ou pass-through<br/>medidores level]
    ENC --> MUX[mpegtsmux<br/>PSI/SI, PCR, CBR<br/>PID SCTE-35]
    AUD --> MUX
    SCTE[Gerador SCTE-35<br/>de SCTE-104, manual ou API] --> MUX
    SCTE -.força IDR.-> ENC
    SCTE -.força IDR.-> ABR
    MUX --> BISS[morfeubiss<br/>DVB-CSA opcional]
    BISS --> TT{tee de TS}
    TT --> O1[srtsink]
    TT --> O2[udpsink / RTP]
    ABR --> HLSS[hlssink2 por perfil<br/>playlist com CUE<br/>e legendas WebVTT]
    AUD --> HLSS
```

- Cada saída fica atrás de uma **fila com vazamento** (`queue leaky=downstream`). Uma saída travada descarta os próprios pacotes e não segura o resto (US-2.3).
- **Perda de entrada (implementado no M4):** o `fallbackswitch` tem três entradas com prioridade: ao vivo (0), congelado (1) e slate (2), com espera de 300 ms (achado A3). O "congelado" é uma fonte que repete o último quadro ao vivo enquanto a queda durar menos que `input_loss.freeze_ms`; depois ela para e o slate assume. Cada faixa de áudio tem o mesmo esquema com silêncio.
- **Formato forçado em 4:2:0 (I420)** antes do codificador (achado A2); os testes conferem o perfil High e o `chroma_format_idc` no SPS.
- Saídas são adicionadas e removidas **a quente** ligando e desligando ramos do `tee` (US-2.3, fluxo 9 dos User Flows).
- O **preview** tem a menor prioridade e taxa limitada; se faltar recurso, ele é o primeiro a perder quadros.

**SCTE-35 (M9):** a seção não passa por elemento próprio. Uma sonda no `src` do `mpegtsmux` troca pacotes nulos pela seção (o mux entrega listas de buffers, A15) e renumera o contador de continuidade do PID; um `splice_null` a cada 2 s mantém o PID vivo para o TR 101 290. No corte, o worker manda um evento `GstForceKeyUnit` a cada codificador (principal e perfis ABR) com o mesmo tempo de execução e pede ao `splitmuxsink` de cada perfil um segmento novo nesse instante. O PTS do `splice_insert` é o do quadro IDR (tempo de execução × 90 kHz + a base de 1 h do mux). SCTE-104 do playout entra pelo mesmo caminho quando a DeckLink entregar (T9.8).

**Playlist do HLS com marcas (M9, A12):** o `hlssink2` grava `index.m3u8.raw`; a cada segmento novo (sinal `format-location-full`), o worker publica a `index.m3u8` com `EXT-X-CUE-OUT:DURATION` e `EXT-X-CUE-IN` no segmento que contém o corte, por gravação atômica.

**Closed caption (M10):** a `decklinkvideosrc` com `output-cc` põe o CEA-608/708 do VANC no `GstVideoCaptionMeta`, que o `x264enc` grava como SEI A/53 (A16). Na emulação, um `cccombiner` injeta uma legenda de teste em roll-up. Sem repasse, a sonda da entrada tira o meta; o congelado também tira (não repete a última legenda). A mesma sonda alimenta a métrica `captions_present` e o alarme `CC_AUSENTE` (só com sinal ao vivo). Com `webvtt`, o HLS ganha `subs/index.m3u8` e um `.vtt` por segmento, cortado nos mesmos instantes do vídeo, com `X-TIMESTAMP-MAP` tirado do PTS real do primeiro quadro do segmento.

**BISS (M11):** a cifra DVB-CSA usa a libdvbcsa por FFI no módulo `csa.rs`, o único do projeto com `unsafe` (lint liberado só nele). Cada saída de TS (UDP, RTP, SRT) com BISS cifra os PIDs escolhidos numa sonda na sua fila de entrada; a entrada do decoder decifra antes do demux e abre `BISS_CHAVE_INVALIDA` quando a chave não confere (o canal fica no slate). BISS-E: a palavra de sessão é decifrada com DES usando o ID injetado.

**HE-AAC (T4.12, A14):** o pacote traz o plugin `fdkaac` do GStreamer 1.24.2 compilado com a fdk-aac 2.0.3 estática (`packaging/fdkaac/build.sh`), porque a biblioteca do Ubuntu não tem SBR. AAC-LC continua com o `avenc_aac`.

### 3.3 Pipeline do canal DECODER (IP → SDI)

```mermaid
flowchart LR
    IN[srtsrc ou udpsrc] --> UNB[morfeubiss<br/>decifra opcional]
    UNB --> DMX[tsdemux<br/>seleção do serviço]
    DMX --> VD[NVDEC<br/>H.264, HEVC, MPEG-2]
    DMX --> AD[Decodificação de áudio<br/>ou pass-through SMPTE 337]
    VD --> CONV[Escala, desentrelaçamento<br/>e conversão de cadência]
    CONV --> FB[fallbackswitch<br/>congela e depois slate]
    AD --> FB
    FB --> OUT[decklinkvideosink<br/>decklinkaudiosink<br/>com CC no VANC cc-line 9<br/>travado na referência]
    DMX -.opcional.-> TT[Transcodificação<br/>para HLS ou SRT]
```

- O canal **TRANSCODER** é a combinação: entrada do decoder + caminho de codificação do encoder.
- O decoder **nunca entrega SDI sem sinal**: com a entrada perdida, congela o último quadro e depois troca para o slate.

> **Como ficou no M14 (transcoder):** o canal reaproveita o `Receiver` do decoder (SRT/UDP/RTP, BISS, seleção do serviço) e o caminho de codificação do encoder, com desentrelaçamento adaptativo opcional (`video.deinterlace`). O closed caption 608/708 atravessa pelo meta do `avdec`; o SCTE-35 recebido é lido do TS **antes** do demux (`tsread::ScteWatcher`) e reenviado no TS de saída com o preroll recalculado e IDR no ponto de corte. As faixas de áudio podem ser recodificadas por destino.

### 3.3.1 MPTS (M14)

Um MPTS junta vários canais num transport stream só. Ele **não** é um ramo do pipeline de um canal: é um processo próprio, `morfeu-worker mpts <config.json>`, filho da API e supervisionado por ela (reinício com espera crescente). Cada canal membro ganha uma saída UDP interna em `127.0.0.1:<porta>` (47000 em diante); o processo recebe esses TS, desloca os PIDs de cada serviço (`pid_offset`), refaz PAT e PMTs a cada 100 ms, mantém o PCR de cada serviço e completa com pacotes nulos até a taxa configurada (CBR). Uma vez por segundo ele escreve as estatísticas em JSON na saída padrão (taxa de saída, taxa e presença de cada membro), que a API mostra no painel. Ao criar, a API confere se PIDs ou Service IDs se repetem e devolve a proposta de remapeamento (409 `MPTS_REMAP_REQUIRED`) para a pessoa aceitar.

### 3.4 Elementos GStreamer próprios

| Elemento | Função | Por que próprio |
|---|---|---|
| `morfeubiss` | Cifra e decifra BISS-1/BISS-E sobre pacotes TS de 188 bytes, por PID | **Feito sem elemento registrado (M11):** sonda na fila de cada saída (e na recepção do decoder), em Rust com a libdvbcsa |
| `morfeuscte` | Converte SCTE-104 do VANC em SCTE-35, recebe splices manuais/API, força IDR e entrega a seção ao `mpegtsmux` e as tags ao HLS | **Feito sem elemento registrado (M9):** sonda no mux e eventos de IDR, no módulo `scte.rs` |
| `morfeuvanc` | Extrai pacotes VANC da DeckLink (SCTE-104 e o que o elemento padrão não entregar) | **Somente se** a PoC mostrar que o elemento DeckLink padrão não expõe esses dados |

### 3.5 Estratégia de codificação: NVENC + CPU

| Saída | Codificador | Motivo |
|---|---|---|
| HLS (progressivo, todos os perfis) | **NVENC** (`nvh264enc`) | Libera a CPU; o maior volume de sessões |
| Contribuição progressiva (720p, 1080p) | **NVENC** H.264 ou HEVC | Baixa latência, qualidade boa |
| Contribuição e distribuição **entrelaçadas** (1080i, padrão do ISDB-Tb) | **x264 na CPU** (`x264enc`, codificação entrelaçada) | ⚠️ **Risco a validar:** pelo que consta da documentação da NVIDIA, gerações recentes de GPU não oferecem codificação por campos. A PoC vai consultar as capacidades da placa; se o NVENC não suportar, o 1080i vai para a CPU |
| Decodificação | **NVDEC** | Libera a CPU |

**Consequência para o hardware:** se o 1080i for para a CPU, a recomendação de CPU sobe para **24 a 32 núcleos** (estimativa a confirmar no teste de carga da PoC). Ver ADR-005.

### 3.6 Modos de latência

| Modo | Configuração típica | Uso |
|---|---|---|
| **Baixa latência** | Sem B-frames, GOP curto, lookahead desligado, buffer de taxa de 1 quadro | Contribuição ao vivo e retorno |
| **Qualidade** | B-frames, GOP de 1 a 2 s, lookahead ligado | Distribuição e OTT |

### 3.7 Orçamento de capacidade (a validar na PoC)

| Cenário de referência | Sessões NVENC | Núcleos de CPU estimados |
|---|---|---|
| 4 encoders 1080i (x264, CPU) + 4 escadas HLS de 3 perfis (NVENC) | 12 | 20 a 28 |
| 2 encoders + 2 decoders, todos com HLS | 6 a 8 (+2 NVDEC) | 10 a 16 |

A API calcula a capacidade restante antes de salvar um canal (US-9.3) usando uma tabela de custos por operação, ajustada pelos resultados do teste de carga.

---

## 4. Plano de controle (`morfeu-api`)

### 4.1 Módulos internos

```mermaid
flowchart TB
    subgraph API["morfeu-api"]
        HTTP[Rotas REST /api/v1]
        WS[WebSocket /api/v1/ws]
        AUTH[Autenticação e RBAC]
        CH[Serviço de canais<br/>validação, conflitos, capacidade]
        SUPV[Supervisor<br/>systemd por D-Bus]
        IPC[Cliente IPC<br/>um socket por worker]
        STATE[Estado em memória<br/>métricas e estado ao vivo]
        AL[Motor de alarmes<br/>limites, persistência, histerese]
        OUT[Outbox de notificações]
        AUD[Auditoria]
        MET[Agregador de métricas<br/>1 min e /metrics Prometheus]
        SEC[Cofre de segredos<br/>AES-256-GCM]
    end
    HTTP --> AUTH --> CH
    CH --> SEC
    CH --> SUPV
    CH --> AUD
    IPC --> STATE --> WS
    STATE --> AL --> OUT
    STATE --> MET
    AL --> WS
```

> **Como ficou no M12 (alarmes):** o motor (`morfeu_core::alarm::Tracker`) recebe as condições do worker (`signal`) e as medições (`observe`), aplica `persistence_ms` antes de abrir e `clear_persistence_ms` antes de fechar, e transforma aberturas repetidas em `ALARME_INTERMITENTE`. Cada transição grava `alarm_event` e, na mesma transação, uma linha na outbox para cada destino com severidade suficiente; depois sai pelo WebSocket (tópico `alarms`). A saúde do servidor vem de `/proc`, `/sys` e `nvidia-smi` a cada 5 s; a cada minuto, as médias vão para `metric_minute`. A retenção roda de hora em hora. O "Supervisor por D-Bus" do diagrama continua previsto para produção (T5.14); até lá os workers são filhos da API.

### 4.2 Comunicação API ↔ worker

| Direção | Mensagem | Frequência |
|---|---|---|
| Worker → API | `state` (mudança de estado do canal ou da saída) | Por evento |
| Worker → API | `metrics` (bitrate, qps, quadros perdidos, estatísticas SRT, níveis de áudio, presença de CC) | 1 por segundo |
| Worker → API | `event` (SCTE processado, formato de entrada mudou, cliente SRT conectado) | Por evento |
| API → Worker | `add_output`, `remove_output`, `update_output` | Por ação do usuário |
| API → Worker | `splice` (iniciar ou encerrar break) | Por ação do usuário ou da API |
| API → Worker | `ping` | A cada 2 s (sem resposta em 6 s → canal considerado travado) |

Formato: JSON delimitado por quebra de linha sobre socket Unix, com campo `v` (versão do protocolo) e `id` de correlação para comandos. Os tipos ficam no crate compartilhado `morfeu-proto`.

### 4.3 Estratégia de cache

| Dado | Onde fica | Por quê |
|---|---|---|
| Estado e métricas ao vivo | Memória da API (estrutura por canal) | Atualiza 1 vez por segundo; não precisa ir ao disco |
| Métricas históricas (24 h a 7 dias) | Tabela `metric_minute` no SQLite | Gráficos de 24 h (US-9.3) sem serviço extra |
| Configuração de canais | SQLite, com leitura direta (sem cache) | Volume pequeno; leitura direta evita inconsistência |
| Miniaturas | Arquivo em `/run` lido sob demanda, `Cache-Control: max-age=1` | Sem custo de processamento na API |
| Segmentos HLS | Disco NVMe, servidos pelo nginx | Playlist `max-age=1`; segmentos `max-age=3600, immutable` |

**Redis não é necessário no MVP:** há um único servidor e todo o estado volátil cabe na memória da API.

### 4.4 Filas e mensageria

| Necessidade | Solução | Garantia |
|---|---|---|
| Eventos internos (métricas, alarmes) | Canais `tokio::broadcast` em memória | Melhor esforço; quem chegar tarde perde a amostra |
| Notificações (SNMP trap, webhook) | **Outbox transacional** na tabela `notification_outbox` | Pelo menos uma entrega, com até 3 novas tentativas (10 s, 60 s, 300 s); depois, alarme `NOTIFICACAO_FALHOU` (US-9.2). Webhook assinado com HMAC-SHA256; trap pelo `snmptrap` com a credencial num arquivo 0600 |
| Comandos para workers | Socket Unix com confirmação | Resposta síncrona ou timeout de 5 s |

**Sem Kafka, RabbitMQ ou NATS no MVP:** são componentes extras para operar e não resolvem um problema que o servidor único tenha.

---

## 5. Integrações externas

| Sistema | Direção | Interface | Observação |
|---|---|---|---|
| Íris | Íris → Morfeu | API REST (token de integração) + HLS/SRT | Descobre canais e URLs (US-5.2) |
| Chronos | Chronos → Morfeu | Saída UDP/SRT de um canal | Gravação do que foi enviado |
| NMS / monitoramento | Morfeu → NMS | SNMP trap v2c/v3 + `/metrics` Prometheus | MIB própria publicada em `docs/` na Fase 6 |
| Equipe técnica | Morfeu → webhook | HTTP POST JSON | Pode alimentar WhatsApp/e-mail por uma automação externa |
| Playout | Playout → Morfeu | SCTE-104 no VANC do SDI ou chamada de API | Premissa da §10.3 do PRD |
| Kit de externa | Kit → Morfeu | SRT caller | Stream ID e passphrase por evento |

---

## 6. Armazenamento em disco

| Caminho | Conteúdo | Tipo |
|---|---|---|
| `/var/lib/morfeu/db/morfeu.db` | Banco SQLite (pasta só do serviço) | NVMe, com backup diário (`morfeu-backup.timer`) |
| `/var/lib/morfeu/slates/` | Imagens e áudios de slate | NVMe |
| `/var/lib/morfeu/hls/<canal>/` | Segmentos e playlists HLS | NVMe dedicado ou partição separada |
| `/etc/morfeu/morfeu.toml` | Configuração do servidor | Disco |
| `/etc/morfeu/master.key` | Chave mestra do cofre de segredos | Disco, `0400`, dono `morfeu` (ou credencial do systemd com TPM) |
| `/run/morfeu/channels/<id>/` | Configuração ativa, socket de controle, miniatura | Memória (tmpfs) |

---

## 7. Topologia de rede

```mermaid
flowchart LR
    subgraph Gestao["Rede de gestão (1 GbE)"]
        OPS[Operadores e engenharia]
        NMS[NMS]
    end
    subgraph Midia["Rede de mídia (2 × 10 GbE)"]
        MUX[Mux e modulador]
        SW[Encoders e IRDs]
    end
    subgraph Internet["Internet (via firewall)"]
        KIT[Kits de externa]
        PARC[Parceiros]
    end
    M[Servidor Morfeu]
    OPS -- HTTPS 443 --> M
    NMS -- SNMP 162 e /metrics --> M
    M -- UDP multicast --> MUX
    M <-- SRT/UDP --> SW
    KIT -- SRT portas listener --> FW[Firewall da emissora<br/>NAT só das portas SRT] --> M
    M -- SRT caller --> FW --> PARC
```

- A interface web **nunca** fica exposta para a internet. Para a internet, só as portas SRT configuradas, de preferência com lista de IPs permitidos.
- O multicast sai apenas pelas interfaces marcadas como "mídia" (US-1.2).

---

## 8. Atualização e implantação

- **Pacote `.deb`** com binários, unidades systemd, configuração do nginx e migrations. Instalação nativa, não em container, para acesso direto à DeckLink e à GPU sem camadas extras.
- **Atualização sem derrubar o ar:** a atualização reinicia só a `morfeu-api`. Os workers em execução continuam com o binário antigo até o próximo reinício do canal, que o operador agenda.
- **Docker Compose** é usado **só no desenvolvimento e na CI**, com fontes de teste (`videotestsrc`, arquivos TS de referência) no lugar da DeckLink.
- **Modo emulação** (para rodar no notebook, como no Chronos e no Sentinela): os workers usam fontes de teste e codificação por software, sem DeckLink nem GPU.

> **Como ficou no M15:** `scripts/build-deb.sh` monta `morfeu_<versão>_amd64.deb` com as dependências calculadas pelo `dpkg-shlibdeps`. O pacote instala `/usr/lib/morfeu/{morfeu-api,morfeu-worker}`, o painel em `/usr/share/morfeu/web`, `morfeuctl` em `/usr/sbin`, as unidades `morfeu-api.service`, `morfeu-backup.service` e `morfeu-backup.timer`, o site do nginx e a MIB. Na primeira instalação cria o usuário `morfeu` (grupos `video`, `render` e `morfeu-hls`), a chave mestra, um certificado autoassinado (`morfeuctl tls-instalar` troca pelo da CA interna) e liga o site. A unidade roda sem capacidades, com `ProtectSystem=strict`, filtro de chamadas de sistema e lista de dispositivos (DeckLink e GPU): `systemd-analyze security` dá 1,6 ("OK"). O banco fica em `/var/lib/morfeu/db/` (0750) e o HLS em `/var/lib/morfeu/hls/` com setgid no grupo `morfeu-hls`, o único que o nginx (`www-data`) também tem: o nginx lê o HLS e mais nada. O firewall (`/etc/morfeu/nftables.nft`) **não** é aplicado sozinho: a pessoa revisa as redes e roda `morfeuctl firewall aplicar`. No modo emulação, o mesmo `.deb` roda num contêiner (`deploy/emulacao/`), para o notebook.
>
> **Pendente no servidor (T5.14, T15.5):** em produção, os workers ainda são filhos da API; a unidade `morfeu-worker@.service` com a regra polkit, que deixa os canais no ar durante a atualização da API, entra na janela de testes no servidor.

---

## 9. Prova de conceito (primeiro marco da Fase 4)

Antes de desenvolver o produto, um marco curto verifica os riscos técnicos:

| # | Verificação | Critério de sucesso |
|---|---|---|
| 1 | Latência SDI → SRT → SDI numa LAN | ≤ 400 ms glass-to-glass |
| 2 | Codificação 1080i: capacidades do NVENC na GPU escolhida × x264 | Decisão registrada no ADR-005 |
| 3 | Capacidade: 4 canais com todas as saídas | CPU < 70% e GPU < 80% por 1 h |
| 4 | Extração de SCTE-104 e CC do VANC da DeckLink | Mensagens lidas e CC exibido num decoder de referência |
| 5 | BISS-1 com libdvbcsa × IRD comercial | IRD decodifica o sinal cifrado |
| 6 | Troca para slate e volta | ≤ 1 s, sem erro TR 101 290 de prioridade 1 |

Se algum item falhar, a arquitetura é revista **antes** do desenvolvimento das funcionalidades.

---

## 10. Estrutura do repositório (prévia; detalhada na Fase 3)

```
Morfeu/
├── crates/
│   ├── morfeu-proto/      # tipos de configuração e mensagens IPC
│   ├── morfeu-core/       # validação, conflitos, capacidade
│   ├── morfeu-worker/     # binário do plano de mídia
│   ├── morfeu-api/        # binário do plano de controle
│   └── gst-morfeu/        # elementos GStreamer próprios (biss, scte, vanc)
├── web/                   # interface React
├── packaging/             # .deb, systemd, nginx
├── deploy/dev/            # Docker Compose de desenvolvimento
├── tests/fixtures/        # TS e sinais de referência
├── docs/
└── STATUS.md
```
