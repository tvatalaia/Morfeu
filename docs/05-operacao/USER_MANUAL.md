# Manual do usuário — Morfeu

> Fase 6. Para quem opera e configura os canais pelo painel. Problemas e alarmes:
> `RUNBOOK.md`.

## 1. Entrar

Abra `https://<endereço do Morfeu>/` no navegador da rede de gestão e entre com seu
usuário. No primeiro acesso, o sistema pede para trocar a senha temporária (12 caracteres
ou mais). Depois de 5 senhas erradas, a conta fica bloqueada por 15 minutos.

O menu fica à esquerda. Cada pessoa vê só o que o perfil dela permite:

| Perfil | Pode |
|---|---|
| **Somente leitura** | Ver mosaico, canais, alarmes e saúde do servidor |
| **Operador** | O anterior, mais iniciar, parar e reiniciar canais não protegidos, marcar alarmes como vistos e inserir break |
| **Engenharia** | O anterior, mais criar e alterar canais, presets, MPTS, regras e destinos de alarme; parar canais protegidos |
| **Administrador** | Tudo, mais usuários, tokens, auditoria e papéis da rede |

A faixa do topo mostra se o painel está recebendo o estado ao vivo e quantos alarmes
estão abertos.

## 2. Mosaico

Menu **Mosaico**: um quadro por canal, com miniatura atualizada a cada segundo, medidores
de áudio, taxa de saída e o estado escrito ("No ar", "Sem entrada", "Parado", "Falha").
A cor acompanha o estado, mas o texto sempre diz o que está acontecendo.

- Clique num canal para abrir o detalhe.
- **Alerta sonoro em alarme crítico** (canto superior direito): marque para ouvir dois bipes
  quando abrir um alarme crítico. Vale só para este navegador e fica guardado para a
  próxima vez.

## 3. Detalhe do canal

| Parte | O que mostra |
|---|---|
| **Sinal** | Entrada, formato recebido, taxa, quadros por segundo, áudio e legenda; para SRT, RTT, banda, perdas, retransmissões e as **quedas da conexão na última hora** (em âmbar acima de 5) |
| **Saídas** | Cada destino com taxa e estado; SRT com as estatísticas da conexão |
| **Condições de alarme agora** | O que está fora do normal neste momento |
| **Eventos** | Histórico do canal: conexões, quedas, reinícios, breaks, alarmes |

Botões no topo:
- **Iniciar** e **Parar**: parar um canal no ar pede para **digitar o nome do canal**, para
  ninguém tirar o canal errado do ar. Canal **protegido** só a Engenharia para.
- **Reiniciar**: reinicia o processo do canal (alguns segundos de corte).
- **Editar**: abre o editor (Engenharia).
- **Aplicar agora**: aparece quando uma mudança de codificação foi gravada com o canal no ar;
  aplica com um reinício rápido e, se o canal não voltar, desfaz sozinho.
- **Salvar como preset**: guarda a configuração para criar outros canais iguais.

### Break comercial

Em canais com SCTE-35 ligado, a parte **Break comercial** permite:
1. informar a **Duração (segundos)**;
2. clicar **Iniciar break**: o sinal de corte vai no TS e no HLS;
3. o equipamento à frente volta sozinho ao fim; para voltar antes, **Voltar ao programa**.

## 4. Alarmes

Menu **Alarmes**:
- **Abertos**: o que está acontecendo agora, com severidade escrita (Crítico, Maior, Menor,
  Aviso). **Marcar como visto** avisa a equipe que alguém já está cuidando; o alarme só
  fecha quando a causa acaba.
- **Histórico**: alarmes passados, com filtro por severidade, código e data.
- **Regras** (Engenharia): severidade, limite e tempos de cada tipo de alarme.
- **Notificações** (Engenharia): para onde os alarmes vão fora do painel (webhook, SNMP).
  Use **Testar** depois de cadastrar.

## 5. Criar ou alterar um canal (Engenharia)

Mosaico → **Novo canal**, ou no canal → **Editar**. O editor tem cinco abas:

| Aba | O que se define |
|---|---|
| **Geral e entrada** | Nome, protegido, iniciar com o servidor, entrada (SDI, SRT, UDP, RTP) |
| **Vídeo** | Codec, resolução, quadros, taxa, GOP |
| **Áudio** | Faixas: par SDI, codec (AAC-LC padrão), taxa, idioma, PID |
| **Vídeo: Uso do processador (sem GPU)** | Normal, Economia ou Mínimo. Só vale quando o canal codifica no processador (servidor sem GPU, ou canal entrelaçado no automático); quanto mais leve, menos processador e um pouco menos de qualidade na mesma taxa. Entra ao reiniciar o canal. Compare antes e depois no **Diagnóstico → Processos do Morfeu** |
| **TS, SCTE e legenda** | PIDs, Service ID, taxa do multiplex, SCTE-35, closed caption e o **perfil ISDB-Tb** (para alimentar o mux Hitachi): component tags, PID do PCR e legenda ABNT |
| **Saídas** | Destinos: UDP, RTP, SRT, HLS (Íris), SDI |

**Perfil ISDB-Tb (mux Hitachi).** Ligue este perfil nos canais que alimentam o mux da emissora.
Use os PIDs, o Service ID e as component tags que estão na tabela do mux: o Morfeu se adapta à
tabela, e a tabela nunca é alterada (ADR-007). Para levar a legenda, preencha "PID da legenda ABNT"
(278 no HD, 530 no 1SEG) e "Component tag da legenda" (48 no HD, 135 no 1SEG), e ligue
"Repassar closed caption 608/708". A legenda ABNT sai do closed caption que chega no SDI.

Sinal que não tem legenda: marque **Este sinal não tem legenda (não alarmar legenda
ausente)** na mesma aba. Com o canal no ar, vale na hora e fecha o alarme aberto, sem
reiniciar o canal (não aparece "aplicar").

Enquanto você digita, o painel confere cada valor com as regras do servidor. Um valor fora
da faixa (por exemplo, 200000 kbit/s numa saída HD) fica marcado em vermelho com a
explicação, e o botão **Criar canal** / **Salvar alterações** só libera quando tudo estiver
certo. A aba com problema mostra quantos erros tem.

Saídas UDP e RTP pedem a **Interface de rede**. Depois que o Administrador define os papéis
em **Sistema → Rede**, a lista mostra só as interfaces de **mídia** (com aviso se estiver sem
link).

**Canal no ar:** saídas novas, alteradas ou removidas entram **a quente**, sem cortar o
sinal. Mudanças de vídeo, áudio ou TS ficam gravadas e você aplica depois, no detalhe do
canal, com **Aplicar agora**.

## 6. Presets e MPTS

- Menu **Presets**: configurações prontas. No editor de canal novo, escolha o preset e só
  ajuste nome, entrada e saídas. **Exportar configuração** e **Importar configuração**
  levam tudo de um servidor para outro (segredos não vão junto).
- Menu **MPTS** (Engenharia): junta vários canais num transport stream só (ex.:
  multiprogramação ISDB-T), com PIDs e Service ID de cada programa.
  - **Tabelas:** TSID, Network ID e versões da PAT e da SDT.
  - **Cada canal:** Service ID, nome do serviço (vai na SDT), tipo (TV ou Dados/1SEG) e
    versão da PMT. Em **Deslocar os PIDs automaticamente**, o Morfeu resolve os conflitos
    sozinho. Em **Tabela de PIDs**, você marca o que sai e escolhe o PID de saída e a
    component tag de cada componente (até 40); o que fica desmarcado não sai.
  - **Importar backup do mux:** com os canais escolhidos, carregue o XML do backup da
    Hitachi. Ele preenche tudo pela tabela e lista o que o canal não tem (PCR próprio,
    áudios a mais, legenda, Ginga).
  - **Como vai sair** mostra a tabela final enquanto você edita; um conflito (PID repetido,
    PCR fora da tabela) aparece em vermelho antes de salvar.
  - **Editar tabelas** muda um MPTS que já existe. No ar, ele reinicia com a tabela nova
    (alguns segundos sem sinal).
- **Programa 1seg (PIP):** no editor do canal, aba **1seg (PIP)**, marque **Gerar o
  programa 1seg (PIP) desta entrada**. Ele já vem como a tabela da Hitachi: 320×180,
  vídeo 289 kbit/s, HE-AAC v2 32 kbit/s, Service ID do principal com o tipo 1seg (8224 →
  8248), PMT 8136 (0x1FC8), vídeo 641 (0x0281), PCR 512 (0x0200), áudio 643 (0x0283) e,
  se o principal tem legenda ABNT, legenda 530 (0x0212). A legenda é a mesma do principal
  (do sinal ou a automática). Reinicie o canal para aplicar. Para levar o 1seg:
  - numa saída SRT, UDP ou RTP do canal, escolha **Programa → 1seg (PIP)**;
  - no **MPTS**, o canal aparece duas vezes na lista: marque o nome do canal e
    **— 1seg (PIP)**. O 1seg entra com tipo de serviço Dados (1SEG).
- Menu **Re-mux BTS** (Engenharia): leva o sinal do mux da emissora para uma retransmissora
  em outro canal. Informe a **Entrada** (IP e porta do BTS que o mux envia), a **Saída** (IP e
  porta do destino, com ou sem RTP) e, em **Novo canal**, só o que muda: canal físico (a
  frequência aparece ao lado), código de área, canal virtual e nomes. Campo vazio fica como
  vem do mux. No ar, o cartão mostra a entrada e a saída em Mb/s e a tabela **Do mux / Para a
  retransmissora**, lida do próprio sinal. Sem mais nada, só a NIT muda.
  - **Transmissão → Mudar modulação e camadas** remonta o sinal numa transmissão nova: modo,
    guarda, recepção parcial e, por camada, segmentos, modulação, código, entrelaçamento e de
    qual camada da entrada vem o conteúdo. Cada camada mostra quanto leva (Mbit/s) e, se o que
    chega não cabe, avisa em vermelho (no ar, o salvamento é recusado). **Copiar a transmissão
    que está chegando** parte da configuração atual do mux. No ar, o cartão mostra por camada
    o que chega, quanto leva, o que sai e o que foi descartado.
  - **Saída → SRT até o Morfeu Edge** manda o sinal pela internet ou VPN até a
    retransmissora, recuperando as perdas do enlace. Informe a **Conexão** (normalmente a
    emissora chama), o **IP da retransmissora**, a **Porta SRT**, a **Latência** (1000 a
    2000 ms em internet) e a **Senha (AES)**, iguais às do Edge. Em **Status do Edge**, o
    endereço `http://<IP do Edge>:8090/status`: o cartão passa a mostrar a tabela
    **Enlace** (SRT da emissora: conexão, RTT, perdidos, recuperados, não recuperados; e a
    retransmissora: o que entrega ao transmissor e quantos pacotes faltaram). Alarmes:
    `REMUX_SEM_ENTRADA`, `REMUX_SRT_DESCONECTADO`, `REMUX_PERDA_NAO_RECUPERADA` e
    `REMUX_RETRANSMISSORA_SEM_RESPOSTA`. A instalação do Edge na retransmissora está em
    `/usr/share/doc/morfeu-edge/README.md` (pacote `morfeu-edge`).
  - O transmissor Teletronix das retransmissoras recebe só ASI: use um conversor
  IP→ASI no site até a etapa ASI do Morfeu.
- No editor do canal, aba **TS, SCTE e legenda**, **Importar da tabela do mux** preenche o
  canal pelo serviço escolhido do backup (perfil ISDB-Tb, para alimentar a Hitachi direto).

## 7. Sistema

Menu **Sistema**:
- uso de CPU, memória, disco, temperatura, GPU e rede, com gráficos das últimas 24 horas;
- capacidade: quantos núcleos os canais no ar usam do total reservado para vídeo;
- **Rede** (Engenharia e Administrador): cada interface com endereço IP, velocidade, link e
  papel. O Administrador escolhe **Gestão**, **Mídia** ou **Sem uso** e clica
  **Salvar papéis**. Não dá para ficar sem nenhuma de gestão;
- **Portas SDI**: cada porta da DeckLink, livre ou em uso por qual canal.

## 8. Administração (Administrador)

- **Usuários**: criar (o sistema mostra uma senha temporária uma vez), mudar perfil,
  **Desbloquear**, **Nova senha** e **Remover**.
- **Tokens**: chaves para integrações (Íris, Chronos, automação), com perfil e permissões.
  O token aparece uma vez só; guarde na integração. **Revogar** corta na hora.
- **Auditoria**: quem fez o quê e quando, com o antes e o depois. Senhas e chaves nunca
  aparecem.

## 9. Primeira configuração do servidor

Num servidor recém-instalado, o painel abre o assistente:
1. **Etapa 1:** mostra a placa DeckLink (modelo e portas) e a GPU (modelo, memória, driver,
   NVENC). Se faltar algo, chame a engenharia antes de **Continuar**.
2. **Etapa 2:** cria o primeiro Administrador.

Detalhes no `DEPLOYMENT_GUIDE.md`.

## Melhorias

Menu **Melhorias** (último item do menu): a versão instalada no servidor, o que mudou em
cada versão e o resultado da última conferência da atualização automática, com a pasta
do backup feito antes de instalar. As versões mais antigas ficam em **Versões
anteriores**. A atualização não derruba os canais: só o Morfeu reinicia e os canais
seguem no ar.

## Diagnóstico

Menu **Diagnóstico** (só para quem ajusta o sistema): verificações do servidor sem abrir
o terminal, agrupadas em GPU, Servidor, Canais e Rede. Clique em **Executar** numa delas
ou em **Executar todas**; a saída aparece logo abaixo, como no terminal.

- **Placas DeckLink:** se as placas Blackmagic estão no servidor, se o driver Desktop Video
  está carregado e quais portas o Morfeu enxerga (entrada ou saída).
- **Codificador de cada canal:** diz se cada canal no ar codifica na GPU (NVENC) ou no
  processador, e por quê (por exemplo, canal entrelaçado no automático).
- **Placa NVIDIA e driver** (se há placa, se o driver está carregado e se o Morfeu enxerga
  /dev/nvidia*), **Placa de vídeo**, **Uso da GPU por 5 segundos** (coluna `enc` acima de 0 = codificação
  na GPU) e **Sessões de codificação na GPU**.
- **Processos do Morfeu**, **Carga**, **Memória**, **Disco**, **Kernel e reinício
  pendente**, **Canais no systemd** e **Interfaces de rede**.

Nada aqui muda o servidor: são só leituras, de uma lista fixa (o painel não aceita comando
digitado), com tempo máximo, e cada execução fica na **Auditoria**.

## Portas SDI (placas DeckLink)

Em **Sistema → Portas SDI** ficam as portas das placas DeckLink, com o modelo, a direção
(**Entrada** para a Mini Recorder, **Saída** para a Mini Monitor) e o canal que usa cada
uma. Depois de instalar placa ou driver, clique em **Detectar placas** (sem reiniciar o
Morfeu). Se nenhuma aparecer, veja **Diagnóstico → Placas DeckLink**.

No editor do canal, a lista da entrada SDI só mostra portas que recebem sinal e a da
saída SDI só as que geram sinal. O áudio do canal com entrada SDI vem embutido no próprio
SDI; cada faixa usa os pares escolhidos (par 1 = canais 1 e 2).

## Legenda automática (Calíope)

Gera o closed caption pelo áudio do canal (faixa 1), no próprio servidor. Serve para o
sinal que chega sem legenda e como reserva da legenda da estenotipia.

1. **Instalação (uma vez, no servidor):** `sudo morfeuctl legenda instalar`.
2. **Ligar no canal:** Canais → Editar → aba **TS, SCTE e legenda** → **Legenda automática**:
   - *Desligada*;
   - *Só quando o sinal chegar sem legenda*: a legenda da entrada passa direto; quando ela
     some, entra a automática;
   - *Sempre*: troca a legenda do sinal pela automática.
   Salve e reinicie o canal.
3. **Acompanhar:** no detalhe do canal, o quadro **Legenda automática** mostra o estado,
   o modelo, o atraso, a carga (abaixo de 100% do tempo real o servidor acompanha), o
   áudio descartado e as últimas linhas. Se o motor parar, abre o alarme
   *LEGENDA_AUTO_PARADA* e ele tenta voltar sozinho; o canal continua no ar.
4. **Vocabulário:** Sistema → **Legenda automática**. Em *Nomes da emissora*, um por linha
   (apresentadores, bairros, programas). Em *Correções*, `errado => certo`. Vale na hora.
5. **Conferir a instalação:** Diagnóstico → **Calíope (legenda automática)**.

A legenda sai em CEA-608 (rolando, 3 linhas de 32 letras, com acentos), no SEI do vídeo,
na legenda ABNT do perfil ISDB-Tb e no WebVTT do HLS.
