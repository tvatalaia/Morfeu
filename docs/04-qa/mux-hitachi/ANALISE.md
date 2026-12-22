# Mux principal (Hitachi): análise do backup e simulação das tabelas

> **Decisão (2026-12-21, ADR-007): a tabela da Hitachi não se altera; o Morfeu se adapta a ela.**
> As correções de H1–H4 abaixo ficam só como registro.

> 2026-12-21. Base: `backup_Mux_Princ_161226.xml` (TableGenerator do remux ISDB-Tb da
> Hitachi, de 16/12/2026). Tudo nesta pasta se refaz com os scripts ao lado e o TSDuck 3.45
> (`tsp`, `tstabcomp`, `tstables --brazil`).

## 1. Resumo

1. **A configuração do mux está coerente.**
   - Os Service IDs seguem a regra da ABNT a partir do Network ID.
   - A PMT do 1SEG está no PID obrigatório 0x1FC8.
   - As camadas somam os 13 segmentos (1 + 12).
   - A capacidade bate com a modulação: **440,6 kbit/s** para o 1SEG e **11.895 kbit/s** para
     o HD.
2. **A parte de interatividade (Ginga) tem quatro defeitos no próprio backup**
   (seção 3): component tags repetidos e dois descritores com tamanho errado. Não afetam
   vídeo nem áudio, mas podem fazer um receptor ignorar o aplicativo Ginga ou parte dele.
3. **O Morfeu ainda não serve para alimentar este mux sem ajustes.** Ele montou o MPTS com os
   mesmos Service IDs e PIDs sem pedir remapeamento. Mas faltam três coisas que este mux
   espera (seção 5):
   - **áudio AAC em LATM**: hoje sai em ADTS;
   - **PCR em PID próprio**;
   - **legenda no formato ABNT**, num PID próprio; hoje sai CEA-708 dentro do vídeo.
4. **O Morfeu não substitui a Hitachi.** O remux gera NIT, SDT, EIT, TOT e BIT e entrega o
   BTS com TMCC para o transmissor. O MPTS do Morfeu gera só PAT e PMT. O caminho realista é
   o Morfeu como **encoder** na frente da Hitachi.

## 2. O que o backup diz

### Rede

| Campo | Valor | Leitura |
|---|---|---|
| Network ID | 2305 (0x0901) | Base dos Service IDs |
| Nome da rede / do TS | TV ATALAIA | Vai na NIT e no TS information |
| Area code | 1803 (0x70B) | Vai no descritor de entrega terrestre |
| Canal virtual | 8 | Tecla do controle remoto (`remote_control_key_id`): aparece como 8.x |
| Canal físico | UHF 35 | Centro em 599,142857 MHz (596–602 MHz + 1/7 MHz) |

### Serviços

| | TV Atalaia HD | TV Atalaia 1SEG |
|---|---|---|
| Camada | B | A (recepção parcial) |
| Service ID | 8224 (0x2020) = rede 257, tipo TV, nº 0 | 8248 (0x2038) = rede 257, tipo 1SEG, nº 0 |
| Tipo do serviço | TV digital (0x01) | Dados (0xC0), o normal para 1SEG |
| PMT | 257 (0x101), versão 8 | 8136 (0x1FC8), versão 9 |
| PCR | 768 (0x300), PID só de PCR | 512 (0x200), PID só de PCR |
| Vídeo | 273 (0x111), H.264, tag 0x00 | 641 (0x281), H.264, tag 0x81 |
| Áudio | 274–277, quatro AAC-LATM, tags 0x10–0x13 | 643, AAC-LATM, tag 0x83 |
| Legenda | 278, PES privado, tag 0x30 | 530, PES privado, tag 0x87 |
| Ginga | Carrosséis DSM-CC 900 e 901; AITs 500 e 501 | — |
| EIT | Programação e p/f | Só p/f (na camada do 1SEG) |

A regra do Service ID: bits 15–5 = Network ID (11 bits), bits 4–3 = tipo (00 TV, 11 1SEG),
bits 2–0 = número. Os dois batem com o Network ID 2305.

### Transmissão (TMCC)

Modo 3, intervalo de guarda 1/16, recepção parcial ligada.

| Camada | Segmentos | Modulação | FEC | Intercalamento | Por segmento | Camada |
|---|---|---|---|---|---|---|
| A (1SEG) | 1 | QPSK | 2/3 | 3 | 440,56 kbit/s | **440,6 kbit/s** |
| B (HD) | 12 | 16QAM | 3/4 | 2 | 991,27 kbit/s | **11.895,2 kbit/s** |
| Total útil | | | | | | **12.335,8 kbit/s** |

A conta é 384 portadoras × bits por símbolo × FEC × 188/204, dividido pelo símbolo de
1008 µs × (1 + 1/16).

O bloco `LayerA` com 13 segmentos em QPSK 1/2 é um **resto de configuração antiga**. Vale o
que está em `Layers` (1 + 12). Não faz mal, mas confunde quem lê o backup.

**Orçamento do 1SEG (440,6 kbit/s):** os 280 kbit/s de vídeo com 70 kbit/s de áudio que o
Morfeu produziu na simulação, mais legenda, PMT, PCR e a cópia de PAT/NIT/EIT que vai na
camada A, cabem com folga de uns 60 kbit/s. Mais do que isso no vídeo começa a apertar.

## 3. Defeitos encontrados no backup

Todos na interatividade (Ginga) do serviço HD. Decodificados pelo TSDuck em
`tabelas_hitachi_simuladas.txt`.

| # | O quê | Onde | Efeito possível |
|---|---|---|---|
| H1 | **Component tag 0x00 em três componentes:** vídeo (273) e as duas AITs (500 e 501) | PMT 257 | A tag deve ser única no serviço; receptor pode associar a AIT ao componente errado |
| H2 | **Dois `stream_identifier` por carrossel:** o PID 901 sai com 0x42 (campo do backup) e 0x40 (nos descritores digitados); o 900 com 0x43 e 0x40 | PMT 257 | Tag contraditória e 0x40 repetida em dois PIDs; o aplicativo pode carregar do carrossel errado ou não carregar |
| H3 | **`association_tag` do PID 900 declara 10 bytes de seletor e tem 8** (`... 0x0A 0x80 0x00 0x00 0x00 0xFF 0xFF 0xFF 0xFF`) | PMT 257 | Descritor mal formado; receptor mais rígido descarta |
| H4 | **`carousel_identifier` do PID 901 com 4 bytes**, sem o FormatID (o do 900 tem 5) | PMT 257 | Fora da norma; a maioria tolera, um receptor rígido descarta |

> **Cuidado com H1 e H2:** a simulação põe um `stream_identifier` a partir do campo
> *Component Tag* e copia os descritores digitados como estão. Se a Hitachi deixa de gerar o
> dela quando já existe um digitado, H2 some, mas H1 e a tag 0x40 repetida continuam. Uma
> captura de 30 s do ar (seção 6) responde isso.

**Correção possível (não aplicar: a Hitachi não se altera, ADR-007):**
1. Dar tags únicas às AITs (ex.: 0x44 e 0x45; a faixa de dados vai de 0x40 a 0x7F).
2. Apagar o `0x52 0x01 0x40` dos descritores digitados dos PIDs 900 e 901.
3. No PID 900, trocar `0x0A` por `0x08`.
4. No PID 901, completar o carousel identifier: `0x13 0x05 0x00 0x00 0x00 0x01 0x00`.

Combine antes com quem gera o Ginga (os carrosséis podem referenciar as tags por número).

## 4. Simulação

1. `decodifica.py` lê o backup e faz as contas da seção 2 (`decodificado.json`).
2. `gera_tabelas.py` escreve as tabelas que a Hitachi transmite em XML do TSDuck
   (`tabelas/`): PAT, as duas PMTs, NIT, SDT e TOT.
3. As tabelas foram compiladas e injetadas num TS de 12,34 Mbit/s:
   - PAT, PMTs e NIT a cada 100 ms;
   - SDT a cada 1 s;
   - TOT a cada 5 s.
4. O `tstables --brazil` decodificou tudo sem erro de CRC.
5. A NIT completa está em `tabelas_hitachi_simuladas.txt`. Ela leva:
   - nome da rede;
   - identificação ISDB-T;
   - lista de serviços;
   - entrega terrestre (área 1803, modo 3, 1/16, 599,142857 MHz);
   - recepção parcial (8248);
   - TS information (tecla 8, "TV ATALAIA", tipo a QPSK → 8248, tipo b 16QAM → 8224).

**O que o backup não traz e foi suposto** (confirmar na captura):

| Item | Usado | Por quê |
|---|---|---|
| Transport Stream ID | 2305 | Costuma ser igual ao Network ID no ISDB-Tb |
| Identificação do sistema (`system_management`) | radiodifusão, ISDB-T terrestre | O backup traz "ND" |
| Tipo de transmissão no TS information | 0x2F (a, QPSK) e 0x5F (b, 16QAM) | Tirado das camadas do backup |
| EIT e BIT | Não simuladas | Dependem da grade de programação e da configuração de afiliadas |

## 5. O Morfeu alimentando este mux

> **Atualização (2026-12-22, Lote F):** M1, M2, M4 e M5 feitos com o **perfil ISDB-Tb** do
> canal. A mesma simulação passa no `scripts/qa/confere_isdb.py`:
> - PMT igual à tabela;
> - PCR nos PIDs 768 e 512 a cada 32–35 ms, sem jitter acima de 1 µs na saída do canal;
> - todos os quadros de áudio em LATM.
>
> M3 (legenda ABNT) também feito: o CC1 que chega no SDI sai como legenda ABNT NBR 15606-1
> no PID 278 (tag 0x30) e no 530 (tag 0x87), conferida com a libaribcaption. Falta confirmar
> o CRC e o modo de exibição com uma captura do ar. A tabela abaixo é a de antes do Lote F.
>
> **Observação O3:** passando pelo MPTS do Morfeu, o PCR ganha cerca de 28 ms de jitter no
> 1SEG. Isso vale também para o PCR do vídeo, sem o perfil: o MPTS junta os canais sem refazer
> o PCR. Não afeta o desenho com a Hitachi, que recebe cada serviço direto.

`simula_morfeu.py` montou no Morfeu, em emulação, a mesma programação:
- **HD:** 8224, PMT 257, vídeo 273, quatro áudios 274–277;
- **1SEG:** 8248, PMT 0x1FC8, vídeo 641 com H.264 Baseline 320×240, áudio 643 com
  HE-AAC v2 a 48 kbit/s;
- os dois num MPTS com TSID 2305.

O vídeo do HD saiu em 640×360 porque a máquina de testes tem 2 núcleos; o que se compara aqui
são PIDs e tabelas. Saída decodificada em `tabelas_morfeu_mpts.txt` e
`analise_morfeu_mpts.txt`.

| Item | Hitachi espera | Morfeu entrega | Situação |
|---|---|---|---|
| Service IDs e PIDs da PMT | 8224/257 e 8248/0x1FC8 | Iguais, sem remapeamento | ✅ |
| PIDs de vídeo e áudio | 273, 274–277, 641, 643 | Iguais | ✅ |
| Vídeo do 1SEG | H.264 Baseline, 1SEG | Constrained Baseline, nível 1.3, 320×240 | ✅ |
| Áudio do 1SEG | HE-AAC | HE-AAC v2 | ✅ (depende da licença, pendência do Jurídico) |
| **Formato do áudio** | **0x11, AAC em LATM** | **0x0F, AAC em ADTS** | ❌ Receptor que segue a tabela da Hitachi espera LATM |
| **PCR** | **PID próprio: 768 (HD) e 512 (1SEG)** | No PID do vídeo (273 e 641); PCR em PID próprio é recusado | ❌ O Morfeu passa a ter PCR em PID próprio (a tabela da Hitachi não muda) |
| **Legenda** | **PES privado, PIDs 278 e 530** (padrão ABNT) | CEA-708 dentro do vídeo; nenhum PID de legenda | ❌ CEA-708 não é a legenda do padrão brasileiro; o receptor procura o PID de legenda |
| Component tags | Em todos os componentes | Nenhum `stream_identifier` | ❌ Segue a tabela (ADR-007) |
| Ginga (DSM-CC e AIT) | PIDs 500, 501, 900 e 901 | Não tem | ⚠️ Continua vindo do servidor Ginga direto para a Hitachi |
| NIT, SDT, EIT, TOT, BIT | Gerados pela Hitachi | MPTS do Morfeu não gera (só PAT e PMT) | — A Hitachi continua fazendo |
| BTS com TMCC e camadas | Saída da Hitachi para o transmissor | Fora do escopo do Morfeu | — A Hitachi continua fazendo |
| Descritor "HDMV" no vídeo | Não tem | O multiplexador põe (resto do Blu-ray) | ❌ Tirar: a tabela não tem (ADR-007) |

### O que mudar no Morfeu para alimentar este mux (proposta)

Em ordem de prioridade:

| # | Mudança | Por quê | Tamanho |
|---|---|---|---|
| M1 | Áudio AAC em **LATM/LOAS** com `stream_type` 0x11, opcional por canal ("perfil ISDB-Tb") | Sem isso o áudio não toca no receptor | Médio: trocar o empacotamento AAC no pipeline e testar com receptor |
| M2 | **PCR em PID próprio** | A tabela da Hitachi declara 768 e 512 e não muda | Médio |
| M3 | **Legenda no padrão ABNT** (PES privado com a legenda codificada), convertida do CEA-608/708 que vem do SDI | A emissora já transmite legenda nesses PIDs; sem isso ela some no receptor | Grande: conversão de formato e testes com receptor |
| M4 | `stream_identifier` (component tag) por componente na PMT | ISDB usa as tags (EIT, Ginga) | Pequeno |
| M5 | Tirar o descritor "HDMV" | Limpeza | Pequeno |

M1, M2 e M4 cabem num lote curto. M3 é o maior e precisa de receptores reais para
validar. Proponho levar os três primeiros à janela do servidor junto com uma captura do ar.

## 6. Próximo passo sugerido

Gravar 30 s do TS que sai da Hitachi (pela saída IP ou ASI de monitoração) e rodar:

```bash
tstables --brazil captura.ts > tabelas_ar.txt
tsanalyze --brazil captura.ts > analise_ar.txt
```

Isso confirma as suposições da seção 4 e se H1–H4 vão mesmo ao ar. Com isso, dá para
comparar o que o encoder atual entrega com o que o Morfeu entregaria.

## Arquivos

| Arquivo | Conteúdo |
|---|---|
| `backup_Mux_Princ_161226.xml` | Backup original |
| `decodifica.py`, `decodificado.json` | Leitura do backup e contas de capacidade |
| `gera_tabelas.py`, `tabelas/*.xml` | Tabelas da Hitachi em XML do TSDuck |
| `tabelas_hitachi_simuladas.txt` | Tabelas simuladas, decodificadas |
| `simula_morfeu.py` | Monta a mesma programação no Morfeu e grava a saída |
| `tabelas_morfeu_mpts.txt`, `analise_morfeu_mpts.txt` | Saída do MPTS do Morfeu, decodificada |
