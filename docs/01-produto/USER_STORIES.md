# User Stories — Morfeu (MVP)

> **Status:** Rascunho v0.1 — aguardando aprovação (Gate da Fase 1)
> Personas: **P1** Engenheiro de Transmissão · **P2** Operador do Controle Mestre · **P3** Técnico de Externa · **P4** Administrador de TI · **P5** Produtor Digital / Sistemas integrados (ver `PRD.md` §2)
> Prioridade: **M** = Must (MVP) · **S** = Should (MVP se couber) · **C** = Could (Release 2)

---

## Glossário rápido

| Termo | Significado |
|---|---|
| **Canal** | Uma instância de processamento: uma entrada → N saídas. Tipo: `ENCODER`, `DECODER` ou `TRANSCODER`. |
| **Entrada** | SDI (porta DeckLink), SRT (caller/listener), UDP/RTP (unicast/multicast). |
| **Saída** | SDI (porta DeckLink), SRT, UDP/RTP TS, HLS. |
| **Preset** | Conjunto salvo de parâmetros de codificação (codec, resolução, bitrate, GOP, áudio, PIDs). |
| **Slate** | Imagem e áudio de segurança mostrados quando a entrada cai. |
| **Estado do canal** | `PARADO` → `INICIANDO` → `NO_AR` → (`DEGRADADO` / `SEM_ENTRADA`) → `PARANDO` → `PARADO`; ou `FALHA`. |

---

## ÉPICO 1 — Instalação e configuração inicial

### US-1.1 — Assistente de primeira configuração (M)
**Como** Administrador de TI (P4), **quero** um assistente de primeira execução que detecte o hardware e crie o usuário administrador, **para** colocar o servidor em uso sem editar arquivos de configuração.

**Critérios de aceite**
- **Dado** um servidor recém-instalado sem usuários, **quando** eu abrir a interface web, **então** sou levado ao assistente, e nenhuma outra tela fica acessível.
- **Dado** o assistente na etapa de hardware, **quando** ele terminar a detecção, **então** lista cada placa DeckLink (modelo, número de portas, versão do driver) e cada GPU NVIDIA (modelo, driver, memória e se o NVENC está disponível).
- **Dado** que criei o administrador com uma senha que cumpre a política (12+ caracteres, letras, números e símbolo), **quando** eu concluir, **então** o assistente nunca mais aparece e sou levado ao painel.

**Casos de borda**
- Nenhuma DeckLink detectada → aviso "Sem placas SDI: apenas canais IP→IP estarão disponíveis", e a instalação continua.
- Nenhuma GPU ou NVENC indisponível → aviso de capacidade reduzida (codificação em CPU), e a instalação continua.
- Driver DeckLink com versão abaixo da mínima suportada → bloqueia a criação de canais SDI e mostra a versão exigida.
- Duas abas tentando concluir o assistente ao mesmo tempo → só a primeira cria o admin; a segunda recebe erro "Configuração já concluída".

### US-1.2 — Configuração das interfaces de rede (M)
**Como** Engenheiro de Transmissão (P1), **quero** escolher qual interface de rede é de gestão e quais são de mídia, **para** separar o tráfego como nos appliances.

**Critérios de aceite**
- **Dado** um servidor com várias NICs, **quando** eu abrir Configurações → Rede, **então** vejo cada interface com IP, velocidade do link e estado.
- **Dado** que marquei uma NIC como "mídia", **quando** eu criar uma saída multicast, **então** só as NICs de mídia aparecem como opção de interface de saída.

**Casos de borda**
- NIC de mídia sem link → as saídas ligadas a ela ficam com alarme `REDE_SEM_LINK`.
- Tentar remover o papel "gestão" da única NIC de gestão → bloqueado, para evitar perder o acesso.

---

## ÉPICO 2 — Canais de encoder (SDI → IP)

### US-2.1 — Criar canal encoder a partir de SDI (M)
**Como** Engenheiro de Transmissão (P1), **quero** criar um canal que capture uma porta SDI e codifique em H.264 ou HEVC, **para** transmitir o sinal por IP.

**Critérios de aceite**
- **Dado** uma porta SDI livre, **quando** eu criar um canal `ENCODER` escolhendo essa porta, **então** o formato de entrada (ex.: 1080i59.94) é detectado e exibido automaticamente.
- **Dado** o canal sendo criado, **quando** eu escolher o codec, **então** posso configurar: codec (H.264 / HEVC), perfil e nível, resolução de saída, taxa de quadros, modo de bitrate (CBR / VBR com teto), bitrate, tamanho de GOP, B-frames (liga/desliga), modo baixa latência.
- **Dado** as faixas válidas, **quando** eu digitar um valor fora (ex.: H.264 HD abaixo de 1 Mbit/s ou acima de 80 Mbit/s), **então** o campo mostra o erro e o botão Salvar fica desabilitado.
- **Dado** um canal salvo, **quando** eu clicar em Iniciar, **então** em até 10 s o estado passa para `NO_AR`, e o bitrate medido de saída fica dentro de ±5% do configurado (modo CBR, média de 10 s).

**Casos de borda**
- Porta SDI já usada por outro canal → não aparece como opção (ou aparece desabilitada com o nome do canal que a usa).
- O formato de entrada muda com o canal no ar (ex.: 1080i → 720p) → o canal reconfigura sozinho se "auto-formato" estiver ligado; se não estiver, entra em `DEGRADADO` com alarme `FORMATO_INCOMPATIVEL`.
- Entrada SDI sem sinal na hora de iniciar → o canal inicia em `SEM_ENTRADA` e transmite o slate.
- Limite de sessões NVENC atingido → o início falha com a mensagem "Capacidade de GPU esgotada (X de Y sessões em uso)", sem afetar os canais que já estão no ar.

### US-2.2 — Áudio do canal encoder (M)
**Como** Engenheiro de Transmissão (P1), **quero** escolher quais pares de áudio embutidos no SDI serão codificados e em qual formato, **para** enviar o áudio correto (programa, internacional, descrição de áudio).

**Critérios de aceite**
- **Dado** um SDI com até 16 canais embutidos, **quando** eu configurar o áudio, **então** posso criar até **8 faixas**, cada uma com: pares de origem, formato (AAC-LC, HE-AAC v1/v2, MPEG-1 Layer II, pass-through), bitrate, idioma (ISO 639) e PID.
- **Dado** um canal no ar, **quando** eu abrir o detalhe, **então** vejo medidores de nível (dBFS) de cada faixa, atualizados pelo menos 5 vezes por segundo.
- **Dado** uma faixa em pass-through e um SDI com Dolby (AC-3/E-AC-3, SMPTE 337), **quando** o canal estiver no ar, **então** o fluxo Dolby sai sem modificação no TS.

**Casos de borda**
- Par de áudio em silêncio (abaixo de −60 dBFS) por mais tempo que o limite configurado (padrão 10 s) → alarme `AUDIO_SILENCIO`.
- Pass-through escolhido mas o par não contém Dolby → alarme `PASSTHROUGH_SEM_DOLBY`, e a faixa é omitida (não vira ruído).
- Bitrate escolhido inválido para o formato (ex.: HE-AAC v2 a 256 kbit/s) → erro de validação.

### US-2.3 — Saídas simultâneas do canal (M)
**Como** Engenheiro de Transmissão (P1), **quero** adicionar várias saídas ao mesmo canal (SRT, UDP/RTP e HLS), **para** usar uma única codificação em vários destinos.

**Critérios de aceite**
- **Dado** um canal encoder, **quando** eu adicionar saídas, **então** posso ter até **6 saídas** por canal, de qualquer combinação de tipos.
- **Dado** duas saídas TS (ex.: SRT e UDP), **quando** o canal estiver no ar, **então** as duas carregam **o mesmo TS** (mesmos PIDs e mesmo conteúdo), sem codificar de novo.
- **Dado** uma saída com problema (ex.: destino SRT inacessível), **quando** ela falhar, **então** só essa saída fica em alarme, e as outras continuam sem interrupção.
- **Dado** um canal no ar, **quando** eu adicionar ou remover uma saída, **então** as outras saídas não sofrem interrupção.

**Casos de borda**
- Dois canais configurados para o mesmo grupo multicast e porta → bloqueado no salvamento com "Conflito de destino com o canal X".
- Duas saídas listener SRT na mesma porta → bloqueado.

### US-2.4 — Transport Stream e tabelas PSI/SI (M)
**Como** Engenheiro de Transmissão (P1), **quero** definir Service ID, PMT PID, PIDs de vídeo e áudio, nome do serviço e provedor, **para** que o TS entre corretamente no multiplexador da emissora.

**Critérios de aceite**
- **Dado** a configuração de TS, **quando** eu salvar, **então** posso definir: Transport Stream ID, Original Network ID, Service ID, nome do serviço, nome do provedor, PMT PID, PCR PID, PIDs de cada componente.
- **Dado** valores padrão, **quando** eu não alterar nada, **então** o sistema sugere PIDs sem conflito (ex.: PMT 0x100, vídeo 0x101, áudio 0x102…).
- **Dado** um canal no ar, **quando** o TS for analisado num analisador TR 101 290, **então** não há erros de prioridade 1 nem de prioridade 2.
- **Dado** a saída em CBR, **quando** medida, **então** o TS sai com bitrate total constante (com pacotes nulos de preenchimento) e o intervalo de PCR é de no máximo 40 ms.

**Casos de borda**
- PID duplicado entre componentes → erro de validação.
- PID reservado (0x0000–0x001F e 0x1FFF) → erro de validação.
- Bitrate total do TS menor que a soma de vídeo + áudios + overhead → erro "Bitrate de TS insuficiente: mínimo X".

### US-2.5 — MPTS simples (S)
**Como** Engenheiro de Transmissão (P1), **quero** juntar até 4 canais encoder num único MPTS, **para** alimentar um modulador que espera vários serviços num só fluxo.

**Critérios de aceite**
- **Dado** 2 a 4 canais encoder, **quando** eu criar um "Mux MPTS" com eles, **então** é gerado um TS com uma PAT listando todos os serviços e uma PMT por serviço.
- **Dado** um MPTS no ar, **quando** um dos canais componentes perder a entrada, **então** o serviço dele continua no mux com o slate, e os outros não são afetados.

**Casos de borda**
- Service IDs ou PIDs conflitantes entre os canais componentes → o sistema propõe um remapeamento automático e pede confirmação.
- A soma dos bitrates passa do bitrate configurado do MPTS → erro de validação.

---

## ÉPICO 3 — SRT (entrada e saída)

### US-3.1 — Saída SRT caller e listener (M)
**Como** Engenheiro de Transmissão (P1), **quero** configurar uma saída SRT nos modos caller, listener ou rendezvous, com latência e criptografia, **para** enviar o sinal pela internet com recuperação de perdas.

**Critérios de aceite**
- **Dado** uma saída SRT, **quando** eu configurar, **então** posso definir: modo, endereço e porta, latência (20–8000 ms), passphrase (10–79 caracteres), tamanho de chave (AES-128/192/256), Stream ID e overhead de banda máximo.
- **Dado** uma saída SRT no ar, **quando** eu abrir o detalhe, **então** vejo RTT, banda estimada, pacotes perdidos, retransmitidos e descartados, e o estado da conexão, atualizados a cada segundo.
- **Dado** modo listener, **quando** um caller se conectar, **então** o endereço IP de origem é registrado no log e exibido na tela.

**Casos de borda**
- O destino cai (caller) → o sistema tenta reconectar com backoff (1 s, 2 s, 4 s… até 30 s), sem parar o canal, e a saída fica em `RECONECTANDO`.
- Passphrase errada do outro lado → alarme `SRT_FALHA_AUTENTICACAO`, sem expor a passphrase no log.
- Listener recebe um segundo caller enquanto um já está conectado → recusado por padrão (opção configurável: aceitar múltiplos).
- Perda de pacotes acima do limite configurado (padrão 1% em 10 s) → alarme `SRT_PERDA_ALTA`.

### US-3.2 — Entrada SRT (M)
**Como** Técnico de Externa (P3), **quero** que a emissora tenha uma entrada SRT listener sempre pronta para o meu kit se conectar, **para** subir o sinal da externa sem depender de alguém na base configurando na hora.

**Critérios de aceite**
- **Dado** um canal `DECODER` ou `TRANSCODER` com entrada SRT listener, **quando** o kit de externa se conectar com a passphrase correta, **então** o canal sai de `SEM_ENTRADA` para `NO_AR` em até 3 s.
- **Dado** a entrada conectada, **quando** o operador olhar o painel, **então** vê o IP de origem, o formato de vídeo detectado, o bitrate de chegada e as estatísticas SRT.
- **Dado** que existe Stream ID configurado, **quando** um caller se conectar com um Stream ID diferente, **então** a conexão é recusada.

**Casos de borda**
- O sinal chega com codec não suportado (ex.: VP9) → alarme `CODEC_NAO_SUPORTADO`, com o codec detectado na mensagem.
- Queda da conexão → o canal vai para `SEM_ENTRADA` e mostra o slate em até 1 s; volta sozinho quando o caller reconectar.
- Oscilação de rede (conecta e desconecta mais de 5 vezes em 1 min) → alarme `ENTRADA_INSTAVEL`.

---

## ÉPICO 4 — Decoder / IRD (IP → SDI)

### US-4.1 — Decodificar TS para SDI (M)
**Como** Operador do Controle Mestre (P2), **quero** que um stream recebido (SRT ou UDP) saia numa porta SDI, **para** levá-lo ao switcher como qualquer outra fonte.

**Critérios de aceite**
- **Dado** um canal `DECODER` com saída SDI, **quando** a entrada estiver presente, **então** o vídeo sai na porta SDI no formato configurado (ex.: 1080i59.94), com o áudio embutido nos pares configurados.
- **Dado** um TS com vários serviços (MPTS), **quando** eu configurar o decoder, **então** posso escolher qual serviço decodificar (por Service ID ou pela lista detectada).
- **Dado** um stream com resolução ou cadência diferente da saída, **quando** o canal estiver no ar, **então** o sistema converte (escala e/ou converte a taxa de quadros) para o formato de saída.
- **Dado** um stream com closed caption 608/708, **quando** decodificado, **então** o CC é inserido no VANC da saída SDI (SMPTE 334).

**Casos de borda**
- A entrada cai → a saída SDI **nunca fica preta sem aviso**: mostra conforme configuração **congelar último quadro** (padrão por 2 s) e depois **slate**, ou **preto + silêncio**.
- Stream chegando com erros de continuidade → o decoder segue decodificando, conta os erros e gera alarme `TS_ERROS_CC` acima do limite.
- A porta SDI de saída está configurada como entrada na DeckLink → bloqueado na criação, com explicação.

### US-4.2 — Sincronismo da saída SDI (S)
**Como** Engenheiro de Transmissão (P1), **quero** que a saída SDI do decoder possa ser travada na referência da emissora (genlock), **para** entrar no switcher sem frame synchronizer externo.

**Critérios de aceite**
- **Dado** uma DeckLink com entrada de referência, **quando** a referência estiver presente e o genlock ligado, **então** a saída SDI trava na referência, e o estado "Ref: travado" aparece no painel.
- **Dado** a referência ausente, **quando** o genlock estiver ligado, **então** a saída roda livre e aparece o alarme `REF_AUSENTE`.

---

## ÉPICO 5 — OTT / HLS ABR

### US-5.1 — Saída HLS com escada ABR (M)
**Como** Produtor Digital (P5), **quero** que um canal gere HLS com vários perfis, **para** alimentar o player do portal e a Íris.

**Critérios de aceite**
- **Dado** um canal encoder ou transcoder, **quando** eu adicionar uma saída HLS, **então** posso definir de 1 a **4 perfis** (resolução, bitrate, perfil H.264), duração do segmento (2–10 s) e quantidade de segmentos na playlist.
- **Dado** a saída HLS no ar, **quando** um player HLS padrão abrir a URL da playlist master, **então** a reprodução começa e troca de perfil sem travar.
- **Dado** que todos os perfis têm GOP alinhado, **quando** os segmentos forem gerados, **então** todos começam com quadro IDR no mesmo instante (requisito para a troca de perfil sem defeito).
- **Dado** a saída HLS, **quando** o canal for parado, **então** a playlist recebe `#EXT-X-ENDLIST` e os segmentos antigos são apagados conforme a política de retenção (padrão: 10 minutos).

**Casos de borda**
- Disco de segmentos acima de 90% → alarme `DISCO_CHEIO`; acima de 98% → o sistema apaga os segmentos mais antigos antes de parar a saída.
- Perfil configurado com resolução maior que a da entrada → aviso (não bloqueia), sugerindo remover o perfil.
- Entrada cai → os segmentos continuam sendo gerados com o slate, para o player não travar.

### US-5.2 — Consumo de HLS/SRT pela Íris (S)
**Como** Sistema Íris (P5), **quero** descobrir pela API quais canais estão no ar e suas URLs de saída, **para** escolher a fonte das transmissões sem configuração manual.

**Critérios de aceite**
- **Dado** um token de API com perfil "integração", **quando** eu chamar a listagem de canais, **então** recebo id, nome, estado e URLs de saída (HLS e SRT listener) de cada canal.
- **Dado** um token sem permissão de controle, **quando** eu tentar iniciar ou parar um canal, **então** recebo 403.

---

## ÉPICO 6 — SCTE-35 e marcação de breaks

### US-6.1 — Converter SCTE-104 do SDI em SCTE-35 (M)
**Como** Engenheiro de Transmissão (P1), **quero** que os triggers SCTE-104 que chegam no VANC do SDI virem SCTE-35 no TS e no HLS, **para** que os parceiros e as plataformas digitais façam a troca de comerciais.

**Critérios de aceite**
- **Dado** um canal encoder com "SCTE-104 → SCTE-35" ligado, **quando** chegar uma mensagem `splice_request_data` no VANC, **então** um `splice_insert` equivalente é inserido no PID de SCTE-35 do TS, com o PTS alinhado ao quadro indicado (tolerância de ±1 quadro).
- **Dado** um splice-out, **quando** o encoder processar o ponto de corte, **então** é forçado um quadro IDR naquele quadro (condicionamento de ponto de corte).
- **Dado** uma saída HLS, **quando** houver um splice, **então** a playlist recebe as tags `#EXT-X-CUE-OUT` / `#EXT-X-CUE-IN` (ou `#EXT-X-DATERANGE` com SCTE35-OUT/IN), e o segmento começa no ponto de corte.
- **Dado** qualquer evento SCTE, **quando** for processado, **então** fica registrado no log de eventos do canal (horário, tipo, event_id, duração).

**Casos de borda**
- SCTE-104 malformado → ignorado, com alarme `SCTE104_INVALIDO` e o conteúdo em hexadecimal no log.
- `splice_insert` chega com `pre_roll` menor que o mínimo que o encoder consegue cumprir → inserido assim mesmo, com aviso no log.
- Cue-in que nunca chega → o sistema gera o retorno automático quando a `break_duration` vencer, se `auto_return` estiver ligado.

### US-6.2 — Inserção manual e via API de SCTE-35 (M)
**Como** Operador do Controle Mestre (P2), **quero** um botão para iniciar e encerrar o break manualmente, **para** marcar intervalos quando o playout não enviar SCTE-104.

**Critérios de aceite**
- **Dado** um canal encoder no ar, **quando** eu clicar em "Iniciar break" e informar a duração (ou "sem duração"), **então** é inserido um `splice_insert` out-of-network imediato.
- **Dado** um break em andamento, **quando** eu clicar em "Encerrar break", **então** é inserido o `splice_insert` de retorno.
- **Dado** a API, **quando** um sistema externo chamar o endpoint de splice com o mesmo conteúdo, **então** o comportamento é idêntico ao do botão.

**Casos de borda**
- Clique duplo em "Iniciar break" → idempotente: um break em andamento não gera segundo cue-out.
- Operador sem permissão de "operar breaks" → o botão não aparece, e a API devolve 403.

---

## ÉPICO 7 — Closed Caption

### US-7.1 — Repassar closed caption do SDI para o stream (M)
**Como** Engenheiro de Transmissão (P1), **quero** que o closed caption embutido no SDI (CEA-608/708, SMPTE 334) seja levado para o stream codificado, **para** cumprir as obrigações de acessibilidade.

**Critérios de aceite**
- **Dado** um SDI com CC no VANC, **quando** o canal encoder estiver no ar, **então** o CC é inserido no vídeo H.264/HEVC como SEI (ATSC A/53 `cc_data`), e um decoder de referência exibe as legendas.
- **Dado** uma saída HLS, **quando** "Gerar WebVTT" estiver ligado, **então** a playlist master tem uma faixa de legenda WebVTT sincronizada com o vídeo (tolerância de ±200 ms).
- **Dado** o painel do canal, **quando** o CC estiver presente, **então** um indicador "CC" fica ativo; quando ausente por mais de 30 s (configurável), aparece o alarme `CC_AUSENTE`.

**Casos de borda**
- SDI sem CC e alarme de ausência desligado → nenhum alarme e nenhum dado de CC no stream.
- Mudança de resolução no transcoder → o CC é preservado.
- CC ISDB-Tb (ABNT NBR 15606-1) → **fora do MVP** (ver PRD, anti-escopo item 10).

---

## ÉPICO 8 — Criptografia

### US-8.1 — Criptografia BISS-1 e BISS-E na saída TS (M)
**Como** Engenheiro de Transmissão (P1), **quero** cifrar o TS de saída com BISS, **para** que só IRDs autorizados decodifiquem o link de contribuição.

**Critérios de aceite**
- **Dado** uma saída TS, **quando** eu ligar BISS, **então** posso escolher modo 1 (palavra de sessão de 12 dígitos hexadecimais) ou modo E (palavra cifrada de 16 dígitos hexadecimais + ID), e quais PIDs cifrar (padrão: todos os elementares, conforme EBU R139).
- **Dado** BISS ligado, **quando** o TS for recebido por um IRD comercial configurado com a mesma chave, **então** o IRD decodifica normalmente.
- **Dado** a chave salva, **quando** qualquer usuário abrir a configuração depois, **então** a chave aparece mascarada (`••••••••AB12`), e só o perfil Engenharia ou Admin pode revelar, o que fica registrado na auditoria.

**Casos de borda**
- Chave com caracteres não hexadecimais ou tamanho errado → erro de validação.
- BISS ligado numa saída HLS → não disponível (HLS não é TS cifrado por BISS); a opção não aparece.

### US-8.2 — Decifrar BISS na entrada do decoder (M)
**Como** Operador do Controle Mestre (P2), **quero** que o decoder aceite um stream cifrado com BISS, **para** receber feeds de parceiros protegidos.

**Critérios de aceite**
- **Dado** um decoder com chave BISS correta, **quando** chegar o stream cifrado, **então** a saída SDI mostra o conteúdo normalmente.
- **Dado** uma chave errada, **quando** o stream chegar, **então** a saída mostra o slate e aparece o alarme `BISS_CHAVE_INVALIDA` (detectado pelo fracasso na decodificação de vídeo).

### US-8.3 — Criptografia AES no SRT (M)
Coberto pela US-3.1 (passphrase e tamanho de chave). **Critério adicional:** passphrase SRT armazenada cifrada em repouso e nunca exibida em log, export de configuração ou resposta da API.

---

## ÉPICO 9 — Monitoramento, preview e alarmes

### US-9.1 — Painel multiview de canais (M)
**Como** Operador do Controle Mestre (P2), **quero** uma tela com todos os canais, preview de imagem, medidores de áudio e estado, **para** acompanhar tudo de uma vez.

**Critérios de aceite**
- **Dado** o painel principal, **quando** eu abrir, **então** vejo um cartão por canal com: nome, tipo, estado (com cor), miniatura de vídeo atualizada pelo menos 1 vez por segundo, medidores das 2 primeiras faixas de áudio, bitrate atual e alarmes ativos.
- **Dado** um canal em alarme crítico, **quando** o estado mudar, **então** o cartão fica vermelho em até 2 s, e um alerta sonoro opcional toca no navegador.
- **Dado** um cartão, **quando** eu clicar, **então** abro o detalhe com preview de maior resolução, todos os medidores, estatísticas das saídas e log de eventos.

**Casos de borda**
- Navegador perde a conexão com o servidor → faixa "Sem conexão com o servidor — dados podem estar desatualizados" e tentativa de reconexão automática.
- 4 canais com preview ligado → o preview não pode tirar mais que 5% de CPU nem afetar a codificação (o preview é de baixa prioridade).

### US-9.2 — Alarmes e notificações (M)
**Como** Engenheiro de Transmissão (P1), **quero** receber alarmes por SNMP trap e webhook, **para** integrar com o NMS e com o WhatsApp/e-mail da equipe técnica.

**Critérios de aceite**
- **Dado** a lista de alarmes do sistema, **quando** eu abrir Configurações → Alarmes, **então** posso definir severidade (Crítico, Maior, Menor, Aviso), limite e tempo de persistência de cada tipo.
- **Dado** um alarme que dispara, **quando** a condição durar mais que o tempo de persistência, **então** é enviado SNMP trap (v2c ou v3) e/ou um webhook HTTP POST com JSON (canal, alarme, severidade, horário, valor).
- **Dado** um alarme que normaliza, **quando** a condição terminar, **então** é enviada a notificação de "limpeza" correspondente.
- **Dado** a tela de histórico, **quando** eu filtrar por canal e período, **então** vejo todos os alarmes com início, fim e duração.

**Casos de borda**
- Alarme "piscando" (abre e fecha muitas vezes em pouco tempo) → aplica histerese e agrega em `ALARME_INTERMITENTE` em vez de enviar dezenas de notificações.
- Webhook fora do ar → até 3 novas tentativas com backoff; falha registrada no log sem bloquear o sistema.

### US-9.3 — Saúde do servidor (M)
**Como** Administrador de TI (P4), **quero** ver uso de CPU, GPU (codificador e memória), RAM, disco, temperatura e rede, **para** saber se o servidor aguenta um novo canal.

**Critérios de aceite**
- **Dado** a tela "Sistema", **quando** eu abrir, **então** vejo esses indicadores em tempo real e em gráfico das últimas 24 h.
- **Dado** a criação de um canal novo, **quando** a capacidade estimada passar dos limites (ex.: sessões NVENC), **então** o sistema avisa antes de salvar.
- **Dado** o endpoint `/metrics` (formato Prometheus), **quando** consultado, **então** expõe as métricas do sistema e de cada canal.

---

## ÉPICO 10 — Operação do dia a dia

### US-10.1 — Presets (M)
**Como** Engenheiro de Transmissão (P1), **quero** salvar configurações como presets, **para** que o operador crie canais padronizados sem errar parâmetros.

**Critérios de aceite**
- **Dado** um canal configurado, **quando** eu clicar em "Salvar como preset", **então** o preset guarda codificação, áudio, TS e saídas (sem destinos específicos, se eu marcar "modelo").
- **Dado** um preset, **quando** o operador criar um canal a partir dele, **então** só precisa escolher a entrada e, se quiser, ajustar o destino.
- **Dado** presets e canais, **quando** eu exportar, **então** recebo um JSON; ao importar em outro servidor, os itens são recriados (segredos não são exportados por padrão).

**Casos de borda**
- Importar um preset que referencia uma porta SDI inexistente → importado sem a entrada, com aviso.
- Importar um JSON de versão de esquema mais nova → recusado com mensagem clara.

### US-10.2 — Iniciar, parar e reiniciar com segurança (M)
**Como** Operador do Controle Mestre (P2), **quero** iniciar, parar e reiniciar canais com confirmação, **para** não derrubar um sinal no ar por engano.

**Critérios de aceite**
- **Dado** um canal `NO_AR`, **quando** eu clicar em Parar, **então** aparece uma confirmação com o nome do canal e o aviso "Este canal está no ar com N saídas", e eu preciso digitar o nome ou confirmar com segundo clique.
- **Dado** um canal marcado como "Protegido (no ar)", **quando** um Operador tentar parar, **então** é bloqueado; só Engenharia ou Admin pode.
- **Dado** um pedido de parada, **quando** confirmado, **então** o canal encerra as saídas de forma limpa (HLS com ENDLIST, SRT com fechamento de sessão) em até 5 s.

**Casos de borda**
- Dois usuários editando o mesmo canal → o segundo a salvar recebe conflito ("O canal foi alterado por Fulano às hh:mm"), sem sobrescrever.
- Alterar parâmetro que exige reinício (ex.: codec) com o canal no ar → o sistema avisa "Esta mudança causa interrupção de ~N s" e pede confirmação.

### US-10.3 — Recuperação automática (M)
**Como** Operador do Controle Mestre (P2), **quero** que o sistema se recupere sozinho de falhas de processo e de reinício do servidor, **para** que o sinal volte sem intervenção na madrugada.

**Critérios de aceite**
- **Dado** um canal `NO_AR` cujo processo de mídia morre, **quando** o watchdog detectar, **então** o canal é reiniciado em até 5 s, e é registrado o alarme `CANAL_REINICIADO`.
- **Dado** um reinício do servidor, **quando** o serviço voltar, **então** todos os canais que estavam `NO_AR` (com "iniciar automaticamente" ligado) voltam ao ar sem intervenção.
- **Dado** um canal que falha 5 vezes em 10 min, **quando** ocorrer a 5ª falha, **então** o watchdog para de tentar, o canal vai para `FALHA` e é disparado alarme crítico.

### US-10.4 — Slate e imagem de segurança (M)
**Como** Engenheiro de Transmissão (P1), **quero** carregar uma imagem (PNG/JPG) e um áudio de segurança por canal, **para** que nunca vá ao ar tela preta quando a entrada cair.

**Critérios de aceite**
- **Dado** um upload de imagem, **quando** concluir, **então** a imagem é validada (formato, até 10 MB) e redimensionada para a resolução do canal.
- **Dado** a perda de entrada, **quando** passar o tempo de congelamento configurado, **então** o slate entra em até 1 s, com o mesmo formato e bitrate do canal (o TS e o HLS não quebram).

---

## ÉPICO 11 — Usuários, acesso e auditoria

### US-11.1 — Gestão de usuários e perfis (M)
**Como** Administrador de TI (P4), **quero** criar usuários com perfis (Admin, Engenharia, Operador, Somente-leitura) e tokens de API, **para** controlar quem pode alterar o ar.

**Critérios de aceite**
- **Dado** um Admin, **quando** criar um usuário, **então** escolhe o perfil, e o usuário precisa trocar a senha no primeiro acesso.
- **Dado** os perfis, **quando** cada um usar o sistema, **então** as permissões seguem a matriz:

| Ação | Admin | Engenharia | Operador | Somente-leitura |
|---|:-:|:-:|:-:|:-:|
| Ver painel e preview | ✅ | ✅ | ✅ | ✅ |
| Iniciar / parar canal comum | ✅ | ✅ | ✅ | ❌ |
| Parar canal protegido | ✅ | ✅ | ❌ | ❌ |
| Inserir break (SCTE-35) | ✅ | ✅ | ✅ | ❌ |
| Criar / editar canal e preset | ✅ | ✅ | ❌ | ❌ |
| Revelar chaves BISS / SRT | ✅ | ✅ | ❌ | ❌ |
| Usuários, rede e sistema | ✅ | ❌ | ❌ | ❌ |

- **Dado** um token de API, **quando** criado, **então** tem um perfil, uma validade opcional e é exibido uma única vez.

**Casos de borda**
- 5 tentativas de login erradas em 10 min → conta bloqueada por 15 min e evento de auditoria.
- Remover o último Admin → bloqueado.

### US-11.2 — Log de auditoria (M)
**Como** Administrador de TI (P4), **quero** um registro imutável de todas as ações, **para** investigar incidentes ("quem parou o canal às 3h?").

**Critérios de aceite**
- **Dado** qualquer ação de escrita (criar, editar, iniciar, parar, break, revelar chave, login), **quando** acontecer, **então** fica registrada com usuário/token, IP, data e hora, ação, objeto e os valores antes e depois (segredos mascarados).
- **Dado** a tela de auditoria, **quando** eu filtrar e exportar, **então** recebo um CSV.
- **Dado** a política de retenção (padrão 1 ano), **quando** os registros passarem do prazo, **então** são removidos automaticamente.

---

## ÉPICO 12 — Transcoder (IP → IP)

### US-12.1 — Transcodificar um stream recebido (M)
**Como** Engenheiro de Transmissão (P1), **quero** receber um stream (SRT/UDP) e recodificá-lo em outro codec ou bitrate, **para** adaptar o feed de um parceiro à rede de distribuição ou à OTT.

**Critérios de aceite**
- **Dado** um canal `TRANSCODER`, **quando** configurado, **então** tem as mesmas opções de codificação, áudio, TS, SCTE e saídas do encoder.
- **Dado** um stream de entrada com SCTE-35, **quando** transcodificado, **então** os SCTE-35 são preservados com PTS reajustado, e os pontos de corte são condicionados (IDR).
- **Dado** um stream com CC 608/708 em SEI, **quando** transcodificado, **então** o CC é preservado.

**Casos de borda**
- Entrada com áudio que o sistema não decodifica (ex.: Dolby E) → só pass-through disponível para aquela faixa.
- Entrada entrelaçada com saída progressiva → aplica desentrelaçamento (configurável: adaptativo ou nenhum).

---

## Rastreabilidade com o PRD

| Cenário âncora (PRD §3) | Histórias |
|---|---|
| 1. Externa do Sergipano | US-3.2, US-4.1, US-4.2, US-5.1, US-5.2, US-9.1 |
| 2. Contribuição para fora | US-2.1–2.4, US-3.1, US-6.1, US-8.1 |
| 3. Multiprogramação ISDB-T | US-2.1–2.5, US-7.1 |
| 4. OTT | US-5.1, US-5.2, US-6.1, US-7.1 |
| 5. IRD de retorno | US-4.1, US-8.2, US-9.2 |
