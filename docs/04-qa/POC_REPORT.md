# POC_REPORT — Morfeu (Lote A, marco M1)

> **Status:** Parcial — tarefas em emulação (💻 T1.1 a T1.5) concluídas em 2026-12-06. Tarefas no servidor (🖥️ T1.6 a T1.10) aguardando o hardware.
> Ambiente: nuvem, Ubuntu 24.04, **2 núcleos de CPU, sem GPU e sem DeckLink**, GStreamer 1.24.2, x264, libdvbcsa, TSDuck 3.45.
> Código: `poc/` (não vai para produção) e `scripts/tr101290.py`.

---

## 1. Resumo

| # | Risco (ARCHITECTURE §9) | Situação | Resultado |
|---|---|---|---|
| — | TS conforme TR 101 290 (T1.2) | ✅ **Aprovado** | 10 min, 0 erros P1/P2, CBR exato de 5,000 Mbit/s, PCR sem jitter > 1 ms |
| 6 | Troca para slate ≤ 1 s (T1.3) | ✅ **Aprovado com ajuste** | 392 ms, volta em 1 quadro, 0 erros — **exige espera ≤ 300 ms** (ver A3) |
| 1 | Latência (parte de rede, T1.4) | ✅ **Aprovado (parcial)** | 135 ms de encoder + mux + SRT 120 ms + decoder; AES-256 sem custo mensurável |
| 5 | BISS-1 com libdvbcsa (T1.5) | ✅ **Aprovado (parcial)** | TSDuck decifra para o original **byte a byte**; falta o IRD comercial (T11.6) |
| 1 | Latência glass-to-glass com SDI (T1.8) | ⏳ Aguarda servidor | — |
| 2 | 1080i no NVENC (T1.7) | ⏳ Aguarda servidor | — |
| 3 | Capacidade com 4 canais (T1.10) | ⏳ Aguarda servidor | — |
| 4 | VANC: CC e SCTE-104 (T1.9) | ⏳ Aguarda servidor | — |

> ⚠️ **Correção (2026-12-06, durante o M4):** a propriedade `pcr-interval` do `mpegtsmux` é em **ticks de 90 kHz**, não em milissegundos. Nos testes T1.2 a T1.4 e na matriz do A1, os valores 20 a 40 significaram **0,2 a 0,4 ms**, não 20 a 40 ms. Refeita com a unidade certa (3150 ticks = 35 ms), a matriz **não travou em nenhuma combinação**, nem com o mux apertado. Os achados A1 e A5 foram revistos abaixo; os resultados de conformidade, latência, slate e BISS continuam válidos (o PCR em excesso não gerou erro de TR 101 290).

**Achado mais importante:** o multiplexador TS do GStreamer 1.24.2 **trava o processo** quando se pede PCR em intervalos abaixo de 1 ms em modo CBR (ver A1). Com o intervalo normal (35 a 40 ms), não trava. O intervalo fica fixo no código e coberto por teste automatizado.

---

## 2. Resultados por tarefa

### T1.1 — Verificador TR 101 290 (`scripts/tr101290.py`)

O TSDuck não tem um verificador TR 101 290 completo, então foi escrito um verificador próprio com os indicadores de prioridade 1 (sincronismo, PAT, continuidade, PMT, PID referenciado) e de prioridade 2 (erro de transporte, CRC, repetição e descontinuidade de PCR, PTS), usando o PCR como base de tempo.

**Validação:** num TS corrompido de propósito (3 pacotes removidos, 1 bit TEI ligado, 1 byte de sincronismo quebrado), o verificador acusou os três defeitos. O TSDuck acusou os mesmos dois defeitos que ele verifica (perda de sincronismo e 3 pacotes faltando). Num TS íntegro, os dois não acusaram nada.

### T1.2 — Encoder → TS CBR → UDP, 10 minutos

Configuração: 1280×720 a 29,97 qps, x264 `superfast` 4 Mbit/s CBR sem B-frames, AAC 128 kbit/s, `mpegtsmux` CBR 5 Mbit/s, PCR a cada 35 ms, saída em arquivo e UDP ao mesmo tempo.

| Medida | Resultado |
|---|---|
| Duração | 599,995 s (1.994.671 pacotes) |
| Erros P1 / P2 (verificador próprio) | **0 / 0** |
| Continuidade (TSDuck) | 0 erros |
| PCR (TSDuck `pcrverify`) | 1.912.228 PCRs, **0 com jitter acima de 1 ms** |
| Bitrate médio do arquivo | **5,000 Mbit/s** (configurado 5,000) |
| CPU (720p, `superfast`) | cerca de 60% de um núcleo |

### T1.3 — Troca para slate (`fallbackswitch`)

A entrada principal "cai" entre 10 s e 20 s; o slate é uma barra de cores fixa.

| Espera configurada | Queda → slate | Volta → ao vivo | Erros P1/P2 |
|---|---|---|---|
| 500 ms | 583 ms | 33 ms (1 quadro) | **2 erros P1** (PAT e PMT sem envio por 570 ms) |
| **300 ms** | **392 ms** | **33 ms** | **0** |

O `fallbackswitch` foi incorporado **estaticamente** no binário (crate `gst-plugin-fallbackswitch` 0.13), sem precisar instalar o pacote de plugins Rust no sistema. A mesma abordagem serve para o `hlssink3`.

### T1.4 — Latência do SRT (loopback, mesmo relógio)

Os quadros foram casados pelo PTS do PES dentro do TS, na saída do mux e na chegada do receptor. 720p, x264 `superfast` com `zerolatency`, 30 s por medição.

| Latência SRT configurada | Encoder | Mux (p95) | Mux → SRT → receptor | Decoder | **Soma das medianas** |
|---|---|---|---|---|---|
| 20 ms | 8,9 ms | 0,1 (35,5) ms | 21,0 ms | 2,7 ms | **32,7 ms** |
| 120 ms | 9,5 ms | 0,1 (36,7) ms | 122,1 ms | 3,0 ms | **134,8 ms** |
| 120 ms + AES-256 | 10,0 ms | 0,1 (36,3) ms | 121,1 ms | 3,2 ms | **134,4 ms** |
| 500 ms | — | — | — | 2,9 ms | **514,8 ms** |

Conclusões:
- O SRT entrega exatamente a latência configurada, mais cerca de 1 ms em loopback. **A criptografia AES-256 não acrescentou latência mensurável.**
- O pipeline em software acrescenta cerca de 13 ms (mediana). O p95 do mux chega a 36 ms por causa do agrupamento de 7 pacotes por envio.
- **Estimativa para o glass-to-glass na LAN** (a confirmar no T1.8): 135 ms + captura SDI (~1 quadro) + saída SDI (1 a 2 quadros) ≈ **235 a 270 ms**, abaixo da meta de 400 ms.
- Na internet, a latência SRT recomendada é de 3 a 4 vezes o RTT; ela deve ser o primeiro ajuste da externa.

### T1.5 — BISS-1 com libdvbcsa

Palavra de sessão de teste `A1B2C3D4E5F6` → control word `A1B2C316D4E5F6AF` (bytes de checagem BISS calculados pelo Morfeu). 5 s de TS com vídeo e áudio, PIDs 0x41 e 0x42.

| Verificação | Resultado |
|---|---|
| Pacotes cifrados | 16.162 de 26.544 (só os PIDs de vídeo e áudio) |
| **TSDuck decifra o TS do Morfeu com a mesma CW** | **Resultado idêntico ao original, byte a byte** |
| TSDuck cifra o original com a mesma CW e compara | O conteúdo cifrado é idêntico; mudam só 44 pacotes de marcação (ver A4) |

---

## 3. Achados e decisões para o produto

| ID | Achado | Impacto | Decisão / ação | Onde entra |
|---|---|---|---|---|
| **A1** *(revisto)* | `mpegtsmux` (GStreamer 1.24.2) **trava o processo** em CBR quando o PCR é pedido a cada fração de milissegundo e sobra pouca banda (a PoC pediu isso sem querer, por erro de unidade). Matriz refeita com a unidade certa (vídeo 4 Mbit/s, mux de 4,5 a 8 Mbit/s): **20, 35 e 40 ms nunca travaram**; só 20 *ticks* (0,2 ms) trava | Médio: só alcançável com um intervalo absurdo | 1) Intervalo de PCR **fixo em 35 ms (3150 ticks)**, não exposto ao usuário; 2) validação de folga mínima do mux; 3) **teste de matriz na CI**; 4) avaliar GStreamer 1.26 se outro defeito aparecer | T2.5, T4.4, ADR-006 |
| **A2** | Sem formato fixado, o x264 escolheu sozinho **4:4:4 (High 4:4:4 Predictive)**, que receptores de TV não decodificam | Alto: sinal no ar incompatível | Forçar **4:2:0 (I420/NV12)** antes do codificador e conferir o perfil num teste automatizado | T4.2 |
| **A3** | Durante a espera do `fallbackswitch`, nada chega ao mux e **o TS para de sair**: com 500 ms, PAT e PMT ficaram 570 ms sem envio (erro P1) | Médio: erro de conformidade em toda queda de entrada | Espera da troca **≤ 300 ms**; o "congelar por N s" (US-4.1, US-10.4) vira uma **fonte de reserva com o último quadro** (`imagefreeze`), e não uma pausa | T4.7, T7.5 |
| **A4** | Em pacotes com menos de 8 bytes de dados, o DVB-CSA não cifra. O TSDuck marca esses pacotes como cifrados mesmo assim; o protótipo os deixava em claro | Baixo: os dois são decifráveis; um IRD pode estranhar a diferença | Seguir o comportamento do TSDuck (marcar como cifrado) | T11.2 |
| **A5** *(explicado)* | O PCR em quase todos os pacotes de vídeo era efeito do mesmo erro de unidade (PCR a cada 0,4 ms). Os campos de adaptação com PCR inflaram o PID de vídeo para 4,8 Mbit/s. Com 35 ms, há cerca de 29 PCRs por segundo | Nenhum | Conferir a taxa do PID de vídeo no T4.4 | T4.4 |
| **A6** | O `timeoverlay` (plugin `pango`) não vem nos pacotes instalados | Baixo | Para medir latência visual no T1.8, instalar `gstreamer1.0-x` ou usar claquete por padrão de imagem | T1.8 |

### 3.0 Achados do marco M4 (implementação do encoder em emulação)

| ID | Achado | Decisão / ação | Onde entra |
|---|---|---|---|
| **A7** | O `mpegtsmux` 1.24 não expõe TSID, ONID, nome do serviço nem provedor, e não gera SDT. Service ID e PID da PMT funcionam pelo `prog-map` (o PID da PMT precisa ir como inteiro **sem sinal**; com inteiro com sinal o mux ignora em silêncio) | Nova tarefa T4.11 (SDT e TSID). Antes da multiprogramação, que é a etapa 4 da adoção | T4.11 |
| **A8** | O codificador HE-AAC (`fdkaacenc`) não vem nos pacotes do Ubuntu (a biblioteca fdk-aac não é livre). HE-AAC é o áudio típico do ISDB-Tb | Nova tarefa T4.12: compilar o plugin ou definir alternativa com a Engenharia. AAC-LC e MP2 já funcionam | T4.12 |

### 3.0.1 Achados do Lote C (SRT, decoder e HLS em emulação)

Sondas em `poc/src/bin/probe_srt_*.rs` e `probe_srtsrc_listener.rs`.

| ID | Achado | Decisão / ação | Onde entra |
|---|---|---|---|
| **A9** | No GStreamer 1.24.2, a propriedade `authentication` do `srtsrc`/`srtsink` anuncia padrão `true`, mas só vale se for definida explicitamente. Sem isso, o sinal `caller-connecting` nunca dispara e **o Stream ID não é conferido** (qualquer caller entra) | O worker sempre define `authentication=true`; teste de ponta a ponta recusa Stream ID errado | T6.4 |
| **A10** | Com `auto-reconnect`, o `srtsink` fica preso dentro do envio tentando reconectar a cada ~10 ms, sem devolver o pacote; o ramo da saída trava | Cada saída SRT roda num **pipeline próprio** (`appsrc → srtsink`, sem `auto-reconnect`), alimentado pelo canal por um `appsink`. Na queda, só esse pipeline é remontado, com espera de 1, 2, 4… 30 s | T6.1, T6.3 |
| **A11** | A biblioteca não informa o motivo da recusa (passphrase errada). Medido: o erro chega em ~10 ms quando o outro lado responde e recusa, e em ~3 s quando não há ninguém | 3 recusas rápidas seguidas = `SRT_FALHA_AUTENTICACAO`, com espera máxima de 30 s entre tentativas (User Flow 6) | T6.6 |
| **A12** | O `hlssink3` (gst-plugins-rs) não vem nos pacotes do Ubuntu 24.04 | HLS com o **`hlssink2`** (plugins-good), que atende: segmentos, playlist, retenção e `ENDLIST` no fim. Playlist master gravada pelo worker. Sem tags `CUE` nativas: o M9 (SCTE-35 no HLS) terá de reescrever a playlist ou compilar o `hlssink3` | T8.5, T9.5 |
| **A13** | O `srtsrc` listener manda EOS quando o caller sai e **não volta a escutar**. Se o kit cai sem avisar (sem rede), o listener ainda considera o caller conectado até o tempo de inatividade do SRT | A recepção do decoder roda num pipeline próprio, remontado a cada queda; e, se um caller novo chega enquanto o antigo está mudo há mais de 1 s, a escuta é reaberta na hora | T6.4, T7.5 |

### 3.0.2 Achados do Lote D (SCTE-35, closed caption, BISS e HE-AAC em emulação)

| ID | Achado | Decisão / ação | Onde entra |
|---|---|---|---|
| **A12** *(resolvido)* | Sem `hlssink3`, o `hlssink2` não grava tags `CUE` | O `hlssink2` grava a playlist em `index.m3u8.raw`; o worker publica a `index.m3u8` com `CUE-OUT`/`CUE-IN` a cada segmento novo. O início de cada segmento vem do sinal `format-location-full` do `splitmuxsink` (as mensagens `splitmuxsink-fragment-*` não chegam ao barramento: o `hlssink2` as consome) | T9.5 |
| **A14** | A libfdk-aac do Ubuntu 24.04 vem **sem SBR**: o HE-AAC falha com "Unable to set AOT 5". Só o AAC-LC funciona com ela | O pacote compila a fdk-aac 2.0.3 completa, estática, dentro do plugin `fdkaac` do GStreamer 1.24.2 (`packaging/fdkaac/build.sh`). Os caps de saída precisam de `stream-format=adts` para o `mpegtsmux` | T4.12 |
| **A15** | O `mpegtsmux` entrega listas de buffers (`BUFFER_LIST`), não buffers soltos; uma sonda só de `BUFFER` nunca vê o TS. E ele soma uma base de 1 h aos PTS | A inserção do SCTE-35 trata os dois tipos, troca pacotes nulos pela seção (renumerando o contador de continuidade do PID) e calcula o PTS como tempo de execução × 90 kHz + 324 000 000. Um `splice_null` a cada 2 s evita erro de PID no TR 101 290 | T9.3 |
| **A16** | O `x264enc` grava o `GstVideoCaptionMeta` como SEI A/53 sem configuração; o `avdec_h264` devolve a legenda como o mesmo meta, e ele sobrevive a escala, desentrelaçamento e cadência | O CC não precisa de elemento próprio na emulação. O congelado tira a legenda (não repete a última). No servidor falta confirmar o `output-cc` da `decklinkvideosrc` e o `cc-line` da `decklinkvideosink` (T10.5) | T10.1, T10.4 |

### 3.1 Efeito no plano

- **Nenhum risco reprovou.** A arquitetura se mantém.
- Tarefas atualizadas pelos achados: T2.5 (folga do mux), T4.2 (4:2:0), T4.4 (PCR fixo e teste de matriz), T4.7 e T7.5 (congelamento como fonte de reserva), T11.2 (marcação de pacotes curtos).
- Novo ADR a registrar: **ADR-006 — Parâmetros fixos do multiplexador TS** (PCR a 35 ms, folga mínima, teste de matriz).

---

## 4. Pendências no servidor (🖥️)

| Tarefa | O que medir | Pré-requisito |
|---|---|---|
| T1.6 | Preparar o servidor: Ubuntu 24.04, driver NVIDIA, Desktop Video, GStreamer com `nvcodec` e `decklink`; `morfeu-worker check` sem ausências | Servidor com DeckLink e GPU |
| T1.7 | Capacidades do NVENC: codificação entrelaçada (1080i) e número de sessões → decide o ADR-005 e a CPU | T1.6 |
| T1.8 | Latência glass-to-glass SDI → SRT → SDI na LAN (meta ≤ 400 ms) | T1.6 + gerador de sinal ou câmera com claquete |
| T1.9 | CC 608/708 e SCTE-104 no VANC capturado → decide se o `morfeuvanc` é necessário | T1.6 + sinal com legenda e SCTE-104 (playout) |
| T1.10 | 4 canais com todas as saídas por 1 h | T1.7 |

## 5. Como reproduzir

```bash
cd poc && cargo build --release
./target/release/poc_encoder 600 /tmp/longo.ts           # T1.2
python3 -I ../scripts/tr101290.py /tmp/longo.ts
./target/release/poc_slate /tmp/slate.ts 300              # T1.3
./target/release/poc_srt 30 120 [passphrase]              # T1.4
./target/release/poc_biss entrada.ts saida.ts A1B2C3D4E5F6 65,66   # T1.5
tsp -I file saida.ts -P descrambler 1 --cw A1B2C316D4E5F6AF -O file decifrado.ts
cmp entrada.ts decifrado.ts
```
