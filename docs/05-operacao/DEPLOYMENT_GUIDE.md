# Guia de instalação — Morfeu

> Fase 6. Para a TI e a Engenharia. Instalação num servidor novo, atualização, volta de
> versão e remoção. Em caso de problema com o sistema já no ar, use o `RUNBOOK.md`.

## 1. O que precisa estar pronto

| Item | Detalhe |
|---|---|
| Servidor | Ubuntu Server 24.04 LTS, 16 núcleos ou mais, 32 GB de RAM, disco de dados com pelo menos 200 GB livres para o HLS |
| Placa SDI | Blackmagic DeckLink (Quad 2, 8K Pro ou Duo 2) com o **Desktop Video** instalado |
| GPU | NVIDIA profissional (RTX A2000/A4000, L4) com o driver proprietário (`nvidia-driver-550` ou mais novo) |
| Rede | Duas interfaces: **gestão** (painel, SSH) e **mídia** (vídeo; multicast liberado no switch com IGMP snooping) |
| Referência | Black burst ou tri-level chegando na DeckLink, se as saídas SDI forem para o switcher |
| Hora certa | NTP funcionando (`timedatectl` mostra "System clock synchronized: yes"); alarmes e auditoria dependem dela |
| Da TI | Certificado da CA interna (`.crt` e `.key`), as faixas de IP de gestão e de mídia, o e-mail da engenharia |

Sem GPU o Morfeu funciona, mas codifica na CPU (menos canais). Sem DeckLink, só canais
por rede (SRT, UDP, HLS).

## 2. Instalação

### 2.1 Drivers

```bash
sudo ubuntu-drivers install            # driver NVIDIA recomendado
sudo apt install ./desktopvideo_*.deb  # Blackmagic, baixado do site do fabricante
sudo reboot
nvidia-smi                             # deve listar a GPU
BlackmagicFirmwareUpdater status       # deve listar a DeckLink sem pedir atualização
```

Se o `BlackmagicFirmwareUpdater` pedir atualização de firmware, atualize e reinicie antes
de seguir.

DeckLink, passo a passo (o driver é compilado pelo DKMS para o kernel em uso):

```bash
sudo apt install dkms linux-headers-$(uname -r) linux-headers-generic
tar xf Blackmagic_Desktop_Video_Linux_*.tar.gz
sudo apt install ./Blackmagic_Desktop_Video_Linux_*/deb/x86_64/desktopvideo_*_amd64.deb
sudo BlackmagicFirmwareUpdater status   # atualizar com: sudo BlackmagicFirmwareUpdater update <n>
sudo reboot
ls /dev/blackmagic/                     # io0, io1… (uma por placa)
```

Depois, no painel: **Sistema → Portas SDI → Detectar placas** (ou reinicie o Morfeu) e
confira em **Diagnóstico → Placas DeckLink**. Placas só de entrada (Mini Recorder) e só de
saída (Mini Monitor) aparecem com a direção certa. O registro completo da instalação no servidor, com os problemas e o que verificar, está em `DECKLINK_SETUP.md`.

### 2.2 Pacote

```bash
sudo apt install ./morfeu_<versão>_amd64.deb
```

O pacote:
- cria o usuário de serviço `morfeu` (sem login) e as pastas em `/var/lib/morfeu`;
- cria a **chave mestra** dos segredos em `/etc/morfeu/master.key`;
- gera um certificado autoassinado, liga o site no nginx e sobe a API;
- liga a cópia de segurança diária do banco (`morfeu-backup.timer`).

> **Guarde a chave mestra fora do servidor agora** (cofre de senhas da TI):
> `sudo cat /etc/morfeu/master.key | base64`. Sem ela, as chaves BISS e as senhas SRT
> de uma cópia de segurança não abrem em outro servidor.

### 2.3 Assistente de primeira configuração

Abra `https://<ip-de-gestão>/` num navegador da rede de gestão. O navegador avisa do
certificado autoassinado até o item 2.4.

1. **Etapa 1 — hardware:** confira a DeckLink (modelo e número de portas) e a GPU
   (modelo, memória, driver, NVENC). Se faltar algo, volte ao item 2.1 antes de seguir.
2. **Etapa 2 — administrador:** crie a conta do administrador (senha de 12 caracteres
   ou mais). O painel abre em seguida.

### 2.4 Certificado da CA interna

```bash
sudo morfeuctl tls-instalar /caminho/morfeu.crt /caminho/morfeu.key
```

Recarregue o painel: o aviso do navegador some.

### 2.5 Papéis das interfaces de rede

No painel, menu **Sistema → Rede** (só o Administrador muda):
1. marque a interface do painel como **Gestão**;
2. marque as interfaces de vídeo como **Mídia**;
3. clique em **Salvar papéis**.

Daí em diante, entradas e saídas UDP/RTP só aceitam interfaces de mídia, e uma de mídia
sem link abre o alarme `REDE_SEM_LINK`. O sistema não deixa ficar sem nenhuma de gestão.

### 2.6 Firewall

Revise com a TI as faixas em `/etc/morfeu/nftables.nft`:

| Conjunto | O que é | Padrão |
|---|---|---|
| `admin_v4` | Quem acessa o painel (80/443) e o SSH (22) | Redes privadas |
| `media_v4` | Quem pode mandar TS por UDP/RTP | Redes privadas |
| `srt_ports` | Portas SRT em modo listener, abertas para qualquer origem | 9000–9099 |
| `ts_in_ports` | Portas UDP/RTP de recepção | 5000–5999 |

Depois:

```bash
sudo morfeuctl firewall mostrar   # confere
sudo morfeuctl firewall aplicar   # aplica e deixa ativo no boot
```

Confira de outra máquina, **antes de fechar a sessão SSH atual**, que o painel e o SSH
continuam acessíveis pela rede de gestão.

### 2.7 Notificações e monitoramento

- **Painel → Alarmes → aba Notificações → Novo destino:** cadastre o webhook da automação
  ou o trap SNMP do NMS e use **Testar**. A MIB fica em `/usr/share/snmp/mibs/MORFEU-MIB.txt`.
- **Prometheus da TI:** coloque o IP dele em `MORFEU_METRICS_ALLOW` no
  `/etc/morfeu/morfeu.env` (ou use um token de perfil Somente-leitura) e reinicie a API.
  Detalhes no `OBSERVABILITY.md`.

### 2.8 Cópia de segurança fora do servidor

No `/etc/morfeu/morfeu.env`:

```bash
MORFEU_BACKUP_KEEP=14                         # quantas cópias locais manter
MORFEU_BACKUP_COPY_DIR=/mnt/backup/morfeu     # pasta montada de outro servidor (NFS/SMB)
```

`sudo morfeuctl backup` faz uma cópia na hora; `sudo morfeuctl estado` mostra a última.

### 2.8a Legenda automática (opcional)

O Calíope gera closed caption a partir do áudio, no próprio servidor. Precisa de internet
só na instalação (baixa o motor e o modelo):

```bash
sudo morfeuctl legenda instalar           # modelo automático: medium sem GPU, large-v3-turbo com GPU
sudo morfeuctl legenda instalar small     # servidor mais fraco
sudo morfeuctl legenda estado
```

Depois, no painel: **Canais → Editar → TS, SCTE e legenda → Legenda automática** e
reinicie o canal. Ao chegar a placa NVIDIA (com o driver), rode de novo
`sudo morfeuctl legenda instalar`: ele instala as bibliotecas CUDA e baixa o modelo grande.
O ambiente fica em `/opt/morfeu/caliope` e os modelos em `/var/lib/morfeu/caliope/modelos`.

### 2.9 Conferência final

```bash
sudo morfeuctl estado
```

Deve mostrar a API e o nginx ativos, o certificado válido, a última cópia de segurança e
o firewall aplicado.

## 3. Atualização

### 3.1 Automática pelo GitHub

Cada push na `main` com a CI toda verde publica sozinho uma versão no GitHub Releases
(pacote `.deb` e `.sha256`, job `publicar` do `.github/workflows/ci.yml`); o
`scripts/publish-release.sh` faz o mesmo à mão. O `morfeu-update.timer` confere a cada
5 minutos e, se a versão publicada for mais nova, baixa, confere o SHA-256 e instala.

1. No GitHub, crie um token **fine-grained** só para o repositório do Morfeu, com a
   permissão **Contents: Read-only** (e nada mais).
2. No servidor: `sudo morfeuctl atualizacao token` (cole o token; ele fica em
   `/etc/morfeu/update.env`, só root lê). Ele já confere na hora.
3. `sudo morfeuctl atualizacao estado` mostra a última conferência; `sudo morfeuctl estado`
   mostra a versão instalada. `sudo morfeuctl atualizar` confere e instala agora.
4. Para parar de instalar sozinho: `sudo morfeuctl atualizacao desligar`.

Antes de instalar, o `morfeu-update` faz um **backup da versão que está no ar** em
`/var/lib/morfeu/backup/atualizacoes/<data>-<versão>/` (banco, cópia consistente com a
API no ar, e `/etc/morfeu`) e guarda os 3 últimos pacotes em `/var/lib/morfeu/update/`.
Sem backup, não instala. Os 10 backups mais novos ficam; `sudo morfeuctl versoes` lista.

Instalar reinicia **só a API**. Os canais são unidades próprias do systemd
(`morfeu-worker@<id>`, ADR-004) e **seguem no ar**; a API nova se reconecta a eles em
segundos (o Mosaico mostra o canal "No ar" o tempo todo). O canal passa a usar o worker
novo quando for parado e iniciado de novo no painel. O histórico fica em
`journalctl -u morfeu-update`; o menu **Melhorias** do painel mostra a versão instalada, as
melhorias e o resultado da última conferência.

### 3.2 Manual

```bash
sudo apt install ./morfeu_<versão-nova>_amd64.deb
```

Faça antes `sudo morfeuctl backup` (o automático faz o dele sozinho). A API reinicia e os
canais seguem no ar. O banco é migrado sozinho na partida. Confira depois com
`sudo morfeuctl estado` (versão e quantos canais estão no systemd).

### 3.3 Canais no systemd

```bash
systemctl list-units 'morfeu-worker@*'       # canais no ar
systemctl status morfeu-worker@<id>          # um canal (o id aparece na URL do canal)
journalctl -u morfeu-worker@<id> -f          # log do canal
```

Se um canal cair, o próprio systemd o religa em 2 s (até 5 vezes em 10 min; erro de
configuração não repete), mesmo com a API parada. A API liga e desliga essas unidades pelo
polkit (`/usr/share/polkit-1/rules.d/50-morfeu.rules`, só `morfeu-worker@*`). Se o systemd
recusar (polkit ausente, por exemplo), o canal entra no ar como processo da API, o painel
registra o evento `supervision_fallback`, e esse canal cai junto quando a API reinicia.

## 4. Voltar uma versão

```bash
sudo morfeuctl versoes          # backups feitos antes de cada atualização
sudo morfeuctl reverter         # volta para a versão de antes da última atualização
sudo morfeuctl reverter 0.1.0+88.gf57167f   # ou para uma versão que já esteve no ar
```

O `reverter` pede confirmação (digite `SIM`; `-y` pula) e:

1. usa o pacote guardado da versão ou o baixa do GitHub, conferindo o SHA-256;
2. marca a versão atual para a atualização automática **pular** (`MORFEU_UPDATE_SKIP` no
   `update.env`); a próxima versão publicada instala normalmente;
3. para a API, guarda o banco atual em `morfeu.db.antes-da-reversao-<data>` e volta o banco
   do backup de antes da atualização (as migrações só andam para frente; o que mudou
   depois da atualização se perde);
4. instala o pacote anterior e sobe a API. Os canais seguem no ar.

## 5. Remoção

```bash
sudo apt remove morfeu     # tira o programa; banco, HLS, chave e certificado ficam
sudo apt purge morfeu      # tira também /etc/morfeu e /var/lib/morfeu (sem volta)
```

## 6. Onde fica cada coisa

| Caminho | Conteúdo |
|---|---|
| `/etc/morfeu/morfeu.env` | Configuração (porta, pastas, emulação, IPs do `/metrics`, cópias) |
| `/etc/morfeu/master.key` | Chave mestra dos segredos |
| `/etc/morfeu/tls/` | Certificado e chave do painel |
| `/etc/morfeu/nftables.nft` | Regras do firewall |
| `/var/lib/morfeu/db/morfeu.db` | Banco (canais, usuários, alarmes, auditoria) |
| `/var/lib/morfeu/backup/` | Cópias diárias do banco |
| `/var/lib/morfeu/backup/atualizacoes/` | Backup de antes de cada atualização (banco e `/etc/morfeu`) |
| `/usr/share/morfeu/versoes.json` | Versões e melhorias mostradas no menu Melhorias |
| `/var/lib/morfeu/hls/` | Segmentos HLS servidos pelo nginx em `/hls/` |
| `/run/morfeu/channels/` | Configuração de cada canal no ar (fica quando a API para; some no reinício do servidor) |
| `journalctl -u morfeu-api` | Log da API |
| `journalctl -u morfeu-worker@<id>` | Log de um canal |

## 7. Modo emulação (treinamento)

Para treinar a operação ou testar integrações sem o hardware, use o contêiner em
`deploy/emulacao/` (instruções no `LEIA-ME.md` da pasta) ou, num servidor de teste,
`sudo morfeuctl emulacao ligar`. Nada vai para o ar em emulação.
