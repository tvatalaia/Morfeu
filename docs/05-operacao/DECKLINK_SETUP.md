# Placas Blackmagic DeckLink no servidor do Morfeu

Registro da instalação das placas DeckLink no servidor de produção (`chronos`,
192.168.23.39, Ubuntu 26.10) em 30/12/2026, e o roteiro para repetir em outro servidor.

## 1. O que foi instalado

| Placa | Endereço PCI | Nó no Linux | Número no GStreamer | Direção no Morfeu |
|---|---|---|---|---|
| DeckLink Mini Monitor | `0000:1f:00.0` | `/dev/blackmagic/dv0` | `decklink:0:0` | Saída SDI |
| DeckLink Mini Recorder | `0000:24:00.0` | `/dev/blackmagic/io0` | `decklink:1:0` (persistent-id 2595873822) | Entrada SDI |

- Driver: **Desktop Video 16.5** (`desktopvideo_16.5a1_amd64.deb`), compilado pelo DKMS
  para os kernels `7.3.0-23-generic` e `7.3.0-27-generic`.
- Firmware: a Mini Monitor já estava em dia; a Mini Recorder foi atualizada.
- GStreamer 1.28 (plugin `decklink`, do pacote `gstreamer1.0-plugins-bad`).
- Morfeu **0.1.0+102** ou mais novo (as correções da seção 4 são necessárias).

## 2. Passo a passo no servidor

1. **Confirmar que o Linux vê as placas** (antes de qualquer driver):
   ```bash
   lspci | grep -i blackmagic
   ```
   Deve listar uma linha por placa. Sem linha, a placa não está encaixada direito.

2. **Instalar as ferramentas do DKMS**, inclusive para um kernel novo que esteja esperando
   reinício:
   ```bash
   sudo apt install dkms linux-headers-$(uname -r) linux-headers-generic
   ```

3. **Baixar o Desktop Video para Linux** em blackmagicdesign.com/support (família
   DeckLink), copiar para o servidor e extrair:
   ```bash
   tar xf Blackmagic_Desktop_Video_Linux_16.5.tar.gz
   cd Blackmagic_Desktop_Video_Linux_16.5/deb/x86_64
   sudo apt install ./desktopvideo_*_amd64.deb
   ```
   Rode o `apt install` **dentro da pasta `deb/x86_64`**. Fora dela, o `apt` responde
   "Unsupported file". A instalação compila os módulos `blackmagic` e `blackmagic_io`, os
   carrega e liga o serviço `DesktopVideoHelper`.

4. **Atualizar o firmware** quando o instalador avisar "Software Update Required":
   ```bash
   sudo BlackmagicFirmwareUpdater status
   sudo BlackmagicFirmwareUpdater update 0
   sudo BlackmagicFirmwareUpdater update 1
   ```
   A placa marcada `PLEASE_UPDATE` é a que precisa. No servidor foi a Mini Recorder.

5. **Conferir o driver para o kernel novo** antes de reiniciar:
   ```bash
   dkms status | grep -i blackmagic
   ```
   Devem aparecer `blackmagic` e `blackmagic-io` para os dois kernels, o atual e o novo,
   ou seja, quatro linhas. Se faltar o novo:
   ```bash
   sudo apt install linux-headers-<versão-nova>-generic
   sudo dkms autoinstall -k <versão-nova>-generic
   ```

6. **Desligar e ligar o servidor** (não só reiniciar): o firmware novo só vale depois de
   cortar a energia da placa.
   ```bash
   sudo shutdown -h now
   ```
   Os canais saem do ar durante esse tempo e voltam sozinhos quando o servidor sobe
   (canais com "volta ao ar sozinho").

7. **Conferir depois de ligar:**
   ```bash
   sudo BlackmagicFirmwareUpdater status      # todas com OK
   ls -l /dev/blackmagic/                     # dv0, io0 (crw-rw-rw-)
   ```

## 3. Passo a passo no painel do Morfeu

1. **Sistema → Portas SDI → Detectar placas.** Deve aparecer "2 portas encontradas":
   Mini Recorder como **Entrada** e Mini Monitor como **Saída**. O Morfeu também detecta
   sozinho ao ligar.
2. **Diagnóstico → Placas DeckLink → Executar.** Resultado esperado:
   ```
   Placa Blackmagic em 0000:24:00.0: driver do kernel blackmagic-io
   Placa Blackmagic em 0000:1f:00.0: driver do kernel blackmagic_driver
   Driver Desktop Video carregado: sim (blackmagic_io)
   Dispositivos /dev/blackmagic: dv0, io0
   Portas que o Morfeu enxerga (GStreamer):
     decklink:0:0  DeckLink Mini Monitor  (saída)
     decklink:1:0  DeckLink Mini Recorder  (entrada)
   ```
3. **Usar as placas nos canais:**
   - **SDI → rede** (câmera, switcher para SRT/UDP): canal **Encoder**, entrada na porta da
     Mini Recorder (`decklink:1:0`).
   - **Rede → SDI** (SRT/UDP para o switcher ou monitor): canal **Decoder**, saída SDI na
     porta da Mini Monitor (`decklink:0:0`). Ver a seção 5.

## 4. Problemas encontrados e correções no Morfeu

| Sintoma | Causa | Correção (versão) |
|---|---|---|
| Placas não apareciam no painel | Em produção o Morfeu não procurava placas; a busca só existia na emulação | Detecção real com o GStreamer, botão "Detectar placas" e Diagnóstico "Placas DeckLink" (0.1.0+99) |
| Canal com entrada SDI não subiria | O áudio embutido do SDI não estava ligado em produção | `decklinkaudiosrc` com 8 ou 16 canais; cada faixa usa os pares escolhidos (0.1.0+99) |
| Diagnóstico via as placas, Portas SDI vazia | O GStreamer 1.28 entrega o número da placa como `guint`; o Morfeu lia `gint` e descartava as duas | Leitura dos dois formatos (0.1.0+100) |
| Isolamento do serviço bloquearia as placas | `dv0` e `io0` são dispositivos "misc" (major 10), fora do `DeviceAllow=char-blackmagic` | `DeviceAllow=char-misc` na API e em cada canal (0.1.0+100) |
| Ordem das placas pode mudar | O número da placa segue a ordem de detecção | O Morfeu abre cada placa pelo `persistent-id` (migração 0013) (0.1.0+100) |
| Canal novo recusado: "decklink:0:0 só tem saída SDI" | O formulário começava com a porta padrão `decklink:0:0` (a Mini Monitor) enquanto a lista mostrava a Recorder | O canal novo entra com a primeira porta que recebe sinal (0.1.0+102) |
| "Saídas (1 erro)" sem mensagem visível ao pôr SDI no PGM | O PGM é **Transcoder**, e só o **Decoder** tem saída SDI; a mensagem desse erro não aparecia na tela; a saída nova vinha com a porta inexistente `decklink:0:1` | Ver a seção 5 (0.1.0+103) |

A instalação do Desktop Video também fez o Ubuntu reiniciar sozinho o serviço do canal
(`systemctl restart morfeu-worker@…`, do `needrestart`). Isso derruba o canal por alguns
segundos. Acontece em atualizações de pacotes do sistema; ainda não foi bloqueado.

## 5. SRT → SDI: como configurar

A saída SDI existe só no canal **Decoder (rede → SDI)**. O Encoder (SDI → rede) e o
Transcoder (rede → rede), como o PGM, não têm saída SDI. O tipo do canal não muda depois
de criado.

Para levar o sinal que chega por SRT até a Mini Monitor:

1. **Mosaico → Novo canal**, **Tipo: Decoder (rede → SDI)**.
2. **Entrada:** o mesmo SRT do PGM, se a origem aceitar mais de uma conexão. Se não
   aceitar, acrescente ao PGM uma saída UDP local (ex.: `127.0.0.1:5010`) e use essa UDP
   como entrada do Decoder.
3. **Saídas → SDI → Adicionar saída:** a porta vem como `decklink:0:0 · DeckLink Mini
   Monitor`. Escolha o formato do SDI, por exemplo 1080i 59,94.
4. Salve e ponha no ar. O sinal sai no conector SDI da Mini Monitor.

No PGM, remova a saída SDI que ficou no rascunho (**Remover saída**) antes de salvar as
outras alterações.

## 6. Quando algo falhar

| Teste | Comando | O que esperar |
|---|---|---|
| Placa no barramento | `lspci \| grep -i blackmagic` | Uma linha por placa |
| Driver carregado | `lsmod \| grep blackmagic` | `blackmagic` e `blackmagic_io` |
| Nós dos dispositivos | `ls -l /dev/blackmagic/` | `dv0`, `io0`… |
| Firmware | `sudo BlackmagicFirmwareUpdater status` | `OK` em todas |
| O que o GStreamer vê | `gst-device-monitor-1.0 Video/Source Video/Sink` | As placas, com `device-number` e `persistent-id` (pacote `gstreamer1.0-plugins-base-apps`) |
| O que o Morfeu vê | `sudo -u morfeu /usr/lib/morfeu/morfeu-worker decklink` | JSON com as portas e a direção de cada uma |
| Captura da Recorder | `GST_DEBUG=decklink*:4 timeout 8 gst-launch-1.0 decklinkvideosrc persistent-id=2595873822 ! fakesink` | Termina em "Terminated", sem "Failed to acquire input" |

"Device N has no input" no teste de captura logo depois de atualizar o firmware: desligue e
ligue o servidor (passo 6 da seção 2).
