# Re-mux BTS para retransmissora (H0)

> Documento técnico do re-mux de BTS do ISDB-Tb (ADR-009). Etapas H1 a H5 na seção 7.
> Referências: ABNT NBR 15601 (transmissão), ABNT NBR 15603 (SI), ARIB STD-B31 anexo
> (estrutura do BTS e IIP), ARIB STD-B10 (descritores). PIDs em decimal com o hexadecimal
> entre parênteses.

## 1. Para que serve
Levar o sinal que sai do mux da emissora (Hitachi) para uma **retransmissora em outro
canal**, ajustando só o que é do novo canal. O Morfeu recebe o BTS por IP, troca o que a
retransmissora precisa e entrega o BTS novo para o excitador dela, por IP (e, mais adiante,
ASI). A Hitachi não muda (ADR-007).

```
Hitachi ──BTS multicast──► Morfeu (re-mux) ──BTS por IP/SRT/ASI──► excitador da retransmissora
                              │
                              └── Chronos monitora a entrada e a saída
```

### O transmissor das retransmissoras
Teletronix TE7040H-1K-250D (250 W digital, catálogo recebido em 26/12/2026):
- **entrada digital só por ASI** (ASI-1 e ASI-2, BNC 75 ohms, formato BTS) e saída ASI de
  passagem; não tem entrada de BTS por IP;
- ISDB-Tb com DQPSK, QPSK, 16QAM e 64QAM, FEC 1/2 a 7/8, guarda 1/4 a 1/32, IFFT 2K/4K/8K;
- VHF 7 a 13 e UHF 14 a 68; GPS interno com 10 MHz e 1PPS (MFN e SFN).

**Atualização (26/12/2026, página do produto "Transmissor de TV Digital 250W (UBX)",
TE7040H):** a versão digital UBX lista **entrada BTS Ethernet (GbE)** e outra entrada
Ethernet, além de ASI A e B (TS ou BTS), satélite DVB-S/S2, recepção do ar, GPS,
**descompressor de BTS** (com troca de canal virtual e NIT, para outras marcas de compressor
também) e remux por software. A página não diz se a entrada IP é de série ou opcional, nem o
protocolo (UDP/RTP, multicast, tamanho do buffer). A lâmina anterior (ASI só) era de outra
versão ou desatualizada.

Consequência: **se as unidades instaladas tiverem a entrada BTS Ethernet, o Morfeu entrega o
BTS direto por IP e o H4 (ASI) deixa de ser necessário.** Falta confirmar com a Teletronix,
para as unidades instaladas: entrada GbE presente (ou como habilitar); UDP ou RTP; unicast e
multicast; pacote de 204 bytes; pacotes por datagrama; tamanho do buffer de jitter; e o
formato aceito pelo descompressor de BTS (se for aberto, o Morfeu pode mandar o BTS
comprimido e economizar banda). Os modos do transmissor cobrem tudo o que o H2 gera.

## 2. O pacote do BTS (204 bytes)

| Bytes | Conteúdo |
|---|---|
| 0–187 | Pacote TS (sincronismo 0x47) |
| 188–195 | Informação ISDB-T (8 bytes, abaixo) |
| 196–203 | Paridade Reed-Solomon (204,196) dos 196 primeiros, **ou** bytes de enchimento |

Informação ISDB-T (ARIB STD-B31, anexo 5.5):

| Bits | Campo |
|---|---|
| byte 188: 7–6 | `TMCC_identifier` (2 = terrestre) |
| byte 188: 4 | `buffer_reset_control_flag` |
| byte 188: 3 | `switch-on_control_flag_for_emergency_broadcasting` |
| byte 188: 2 | `initialization_timing_head_packet_flag` |
| byte 188: 1 | `frame_head_packet_flag` (primeiro pacote do quadro) |
| byte 188: 0 | `frame_indicator` |
| byte 189: 7–4 | `layer_indicator`: 0 nulo (não vai ao ar), 1 A, 2 B, 3 C, 4 dados AC, 8 IIP |
| byte 189: 3–0 | `count_down_index` |
| bytes 190–191 | `AC_data_invalid_flag`, `AC_data_effective_bytes`, `TSP_counter` (13 bits) |
| bytes 192–195 | dados AC ou reservado |

Paridade: Reed-Solomon sobre GF(256) com polinômio 0x11D e raízes α⁰ a α⁷. É a mesma conta
que o Chronos usa para dizer se a paridade "confere".

**Regra de ouro do re-mux:** o número de pacotes, a ordem, a camada de cada posição, o
contador TSP e o início de quadro definem o sincronismo com o modulador. Mexer em qualquer
um deles exige remontar o quadro inteiro (seção 5). No H1 nenhum deles muda.

## 3. O que muda numa retransmissora

Hoje, na NIT da Hitachi (PID 16 (0x0010), `table_id` 0x40, versão 8, Network ID 2305):

| Campo | Onde | Valor hoje |
|---|---|---|
| Frequência | `ISDB_terrestrial_delivery_system_descriptor` (0xFA), unidade 1/7 MHz | 599,142857 MHz (canal 35) |
| Código de área | mesmo descritor, 12 bits | 1803 |
| Modo e guarda | mesmo descritor (têm de bater com o TMCC) | modo 3, 1/16 |
| Canal virtual | `TS_information_descriptor` (0xCD), `remote_control_key_id` | 8 |
| Nome do TS | mesmo descritor | TV ATALAIA |
| Tipo de transmissão por camada | mesmo descritor, `transmission_type_info` | 0x2F (camada A, QPSK) e 0x5F (camada B, 16QAM) |
| Nome da rede | `network_name_descriptor` (0x40) | TV ATALAIA |

Frequência central do canal físico (canais de 6 MHz, deslocamento de +1/7 MHz):
- VHF alto, canais 7 a 13: 177 + 6 × (canal − 7) + 1/7 MHz;
- UHF, canais 14 a 51: 473 + 6 × (canal − 14) + 1/7 MHz. Exemplo: canal 35 → 599,142857 MHz.

No descritor vai `frequência × 7` (canal 35 → 4194).

**Ficam iguais no H1:** TSID e Network ID. Eles definem os Service IDs (regra do SBTVD: bits
15–5 do Service ID vêm do Network ID). Trocar o Network ID muda os Service IDs em todas as
tabelas (PAT, PMT, SDT, EIT, NIT) e depende da outorga da retransmissora (Anatel). Fica para
depois da resposta da engenharia.

## 4. H1 — re-mux leve (troca de tabelas no lugar)

Entrada: BTS por UDP (multicast ou unicast), com ou sem RTP. Saída: BTS por UDP, com ou sem
RTP (tipo 33), 7 pacotes por datagrama (1428 bytes).

Processamento, pacote a pacote, **sem mudar a quantidade nem a ordem dos pacotes**:
1. Pacotes fora do PID 16 (0x0010) passam iguais, com os 16 bytes do fim intactos.
2. As seções da NIT (`table_id` 0x40) são lidas, reescritas com os campos do novo canal e
   recebem o CRC novo. A reescrita de cada seção (por versão e número de seção) fica
   guardada; a partir da segunda repetição ela sai **na mesma posição** da original.
3. A NIT nova ocupa as posições do PID 16 (0x0010). Se ficar maior (nome mais longo), usa os
   pacotes nulos (PID 8191 (0x1FFF)) **da mesma camada** que vêm logo depois. Se ficar menor,
   as posições que sobram viram pacotes nulos da mesma camada. Nunca usa os pacotes de camada
   0 (não vão ao ar).
4. A camada, o contador TSP e os flags de cada posição não mudam. Nos pacotes alterados, a
   paridade é recalculada quando a entrada traz paridade de verdade; quando a entrada traz
   enchimento, fica o enchimento.
5. O contador de continuidade do PID 16 (0x0010) é do Morfeu (os pacotes saem na sequência).

O ritmo da saída é o da entrada: cada datagrama sai assim que é processado (atraso de
microssegundos). O ritmo constante com relógio próprio entra no H2, quando os quadros
passam a ser montados pelo Morfeu.

O IIP, o TMCC, a EIT, a SDT, a PAT, as PMTs e os serviços passam como estão.

## 5. H2 — re-mux completo (troca de modulação e camadas)

Quando a retransmissora usa outra modulação, outro intervalo de guarda ou outra divisão de
segmentos, a capacidade de cada camada muda e o BTS é remontado:
- capacidade por camada (pacotes por quadro) pela configuração nova; o painel recusa se os
  serviços não couberem e mostra quanto falta;
- quadros com a quantidade certa de pacotes (modo 3, guarda 1/16: 4352 por quadro), cada
  camada nas suas posições e nulos de camada 0 no resto;
- IIP novo (TMCC atual e próximo, sem SFN);
- PCR recalculado pela posição nova de cada pacote;
- NIT com modo, guarda e `transmission_type_info` novos;
- saída com relógio próprio a 512/63 × 4 Mb/s (≈ 32,5079 Mb/s).

### Como ficou (entregue em 2026-12-26)
- **Configuração:** `layout` no re-mux (modo, guarda, recepção parcial e, por camada,
  segmentos, modulação, FEC, entrelaçamento e `source`: de qual camada da entrada vem o
  conteúdo; sem `source`, a camada sai só com nulos). Sem `layout`, continua o H1.
  Validação (`isdb_frame::check_layout`): 1 a 3 camadas, soma de 13 segmentos, entrelaçamento
  válido no modo, cada camada de origem usada uma vez, recepção parcial ⇒ A com 1 segmento.
- **Capacidade** (ABNT NBR 15601): pacotes por segmento por quadro no modo 1 (QPSK/DQPSK
  12-16-18-20-21, 16QAM 24-32-36-40-42, 64QAM 36-48-54-60-63 para FEC 1/2 a 7/8), dobrando a
  cada modo. Hoje: A 0,441 Mb/s e B 11,895 Mb/s; B em 64QAM 3/4 leva 17,84 Mb/s.
- **Arranjo do quadro:** IIP na posição 0; o j-ésimo pacote de cada camada em (j+1)·N/k
  (N posições no quadro, k pacotes da camada), colisão vai para a próxima livre; o resto é
  nulo de camada 0. Cada camada tem fila de até um quadro; o que passa disso é descartado e
  contado (`dropped`).
- **PCR:** reescrito pela posição nova: correção = (posição de saída − posição de entrada −
  base) × 1355,484375 (ticks de 27 MHz por posição), com a base fixada no primeiro PCR.
- **Relógio:** uma linha de execução recebe e outra envia 7 posições por datagrama a cada
  7 × 1632 / 32.507.936 s, com prazos absolutos. Para seguir o relógio do mux, o envio
  acelera ou desacelera até 100 ppm conforme a distância entre entrada e saída (alvo: um
  quadro). Sem entrada, a saída continua (quadros com IIP e nulos), para o transmissor não
  perder o sincronismo; se a entrada some e volta, a saída se realinha sozinha.
- **NIT:** além do H1, o descritor 0xFA leva o modo e a guarda novos e o 0xCD a modulação nova
  de cada tipo de transmissão.
- **API:** com o re-mux no ar, um `layout` em que o conteúdo que chega numa camada não cabe
  na camada nova é recusado com 422 `DOES_NOT_FIT` (com as taxas).
- **Ponto em aberto:** o arranjo exato e o ponteiro do IIP do equipamento real não são
  conhecidos. O receptor/transmissor aceita o arranjo uniforme, mas a comparação com uma
  captura do BTS real da Hitachi fecha a dúvida antes do campo (H5).

## 5b. H3 — SRT até a retransmissora e Morfeu Edge (autorizado em 2026-12-26)

O transmissor recebe o BTS por UDP/RTP comum, sem reenvio: no enlace (internet, VPN) uma
perda de 0,01% já dá uma falha no ar a cada 3 ou 4 s (≈ 2.850 datagramas/s a 32,5 Mb/s). A
proteção fica no enlace:

```
emissora: re-mux ──SRT (reenvio, AES)──▶ retransmissora: Morfeu Edge ──UDP (cabo local)──▶ TE7040H (BTS Ethernet)
```

- **Re-mux:** saída por UDP (como antes) ou **SRT** (caller ou listener, latência, senha
  AES). Mensagens SRT de 6 pacotes de 204 bytes (1.224 bytes, abaixo do limite de 1.316 do
  modo ao vivo), sem fragmentar na VPN.
- **Morfeu Edge** (`morfeu-worker edge <config>`): recebe o SRT e entrega o BTS por UDP (ou
  RTP), 7 pacotes por datagrama (configurável), ao transmissor. O SRT entrega cada pacote no
  instante em que saiu da emissora mais a latência, então o ritmo do relógio próprio do
  re-mux chega intacto ao transmissor. Relatório por segundo e **`GET /status`** (JSON) numa
  porta de gerência: SRT (perdidos, recuperados, descartados, RTT), taxas e saltos do
  contador TSP (pacotes que faltaram de verdade).
- **Painel:** o cartão do re-mux mostra o lado da emissora (SRT conectado, RTT, perdidos,
  reenviados, descartados) e, com o endereço de status do Edge, o lado da retransmissora.
- **Alarmes:** `REMUX_SEM_ENTRADA`, `REMUX_SRT_DESCONECTADO`, `REMUX_PERDA_NAO_RECUPERADA`,
  `REMUX_RETRANSMISSORA_SEM_RESPOSTA`.
- **Aparelho de referência:** NanoPi R5S (RK3568, 4 GB, 3 portas) com Debian; também roda em
  contêiner na MikroTik (ARM64) ou em mini PC.

### Como ficou (entregue em 2026-12-26)
- **SRT enxuto** (`morfeu-worker/src/bts_srt.rs`): `appsrc → srtsink` e `srtsrc → appsink`
  carregando bytes, um pipeline por sessão, reconexão com espera crescente (1 a 30 s; a
  escuta volta em 200 ms), escuta refeita se o outro lado some sem fechar (3 s sem dados).
  Contadores do `libsrt` somados entre sessões; `loss_pct` do último segundo.
- **Re-mux:** `output_srt` no lugar do UDP; mensagens de 6 pacotes, a última incompleta sai
  em até 10 ms. Funciona com H1 (ritmo da entrada) e H2 (relógio próprio).
- **Edge:** junta 7 pacotes por datagrama (`per_datagram`), confere o contador TSP (sobe de 1
  em 1, volta a 0 no início do quadro) e responde `GET /status` com o mesmo JSON do relatório.
- **API:** senha do SRT no cofre (AES-GCM, como as dos canais), nunca devolvida nem
  auditada; arquivo do processo em 0600; `edge_status_url` consultado a cada 2 s pela vigia
  (`remux_monitor`), que abre e fecha os alarmes `REMUX_*`.
- **Pacote `morfeu-edge`** (`scripts/build-edge-deb.sh`, `packaging/edge/`): binário,
  serviço systemd endurecido (reinício sempre, prioridade −10), `edge.json` 0640 e guia de
  instalação no NanoPi e na MikroTik (Dockerfile).

## 5a. H4 — saída ASI na retransmissora (plano aprovado em 2026-12-26)

O Teletronix TE7040H só recebe BTS por ASI. Desenho escolhido:
- **Equipamento no site:** mini PC com **DekTec DTU-245B** (USB-2, 1 entrada + 1 saída ASI
  em BNC 75 Ω, alimentada pela USB, 16 MB de buffer por porta, driver Linux). Versão
  **DTU-245B-SLP** (a mais simples; quem gera o sinal é o Morfeu). Alternativa com slot PCIe
  gen2 x8: DTA-2178 (8 portas ASI).
- **Ligação com a placa:** o Morfeu entrega o BTS a um processo filho do **TSDuck**
  (`tsp … -O dektec`), que fala com a placa pelo DTAPI. Sem código próprio para a placa e sem
  `unsafe` no Morfeu.
- **Enlace:** SRT da emissora até o site (H3), unicast; VPN só para gerência. Datagramas
  com menos pacotes quando a VPN reduz o MTU. Opção de mandar só o TS dos serviços e remontar
  o BTS no site (H2 local), reduzindo a banda para menos da metade.
- **Antes de comprar para todas as retransmissoras:** teste de bancada com uma DTU-245B
  ligada direto no Teletronix, conferindo:
  1. pacotes de 204 bytes aceitos na entrada ASI do transmissor;
  2. o transmissor trava no IIP e modula com o TMCC enviado (inclusive com a camada B em
     outra modulação);
  3. taxa estável em 32,5079 Mb/s por horas, sem estouro nem falta no buffer da placa;
  4. recuperação quando o enlace cai e volta (a saída continua com IIP e nulos).
- **Cuidados no site:** ventilação, nobreak, BIOS que liga sozinha quando a energia volta,
  watchdog.

## 6. Como se confere
- Testes de unidade com BTS gerado no teste: quadros, camadas, IIP, NIT e paridade.
- TSDuck: `tsp -I file --format RS204 … -P isdbinfo` e `tstables --brazil` na saída.
- Analisador de BTS do Chronos (`servidor/chronos/bts.py`) na entrada e na saída: contador
  TSP, camadas, quadro, IIP e paridade iguais; só a NIT diferente.
- Contador de pacotes de entrada = saída; posição de cada camada igual.

## 7. Etapas

| Etapa | Entrega |
|---|---|
| H0 | Este documento e o ADR-009 |
| H1 | Re-mux leve: NIT do novo canal (canal, área, canal virtual, nomes), saída BTS por IP, tela no painel |
| H2 | Re-mux completo: modulação, camadas, IIP, PCR, relógio próprio (**entregue**) |
| H3 | SRT, alarmes, Chronos monitorando a saída |
| H4 | ASI de saída (e entrada) com DekTec DTU-245B pelo TSDuck, em mini PC no site (seção 5a): **necessário** para o Teletronix TE7040H, que só recebe BTS por ASI |
| H5 | Teste em campo com o transmissor da retransmissora (Teletronix TE7040H, entrada ASI) |
