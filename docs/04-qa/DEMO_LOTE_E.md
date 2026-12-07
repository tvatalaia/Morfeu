# Demonstração do Lote E (emulação) — painel, alarmes, MPTS e pacote instalável

> Registrada em 2026-12-07, no ambiente de desenvolvimento (Ubuntu 24.04, 2 núcleos, sem GPU nem DeckLink).
> Quatro partes, todas reproduzíveis:
>
> 1. `scripts/demo-lote-e.sh`: alarmes, notificações, Prometheus, presets, exportação, MPTS e transcoder.
> 2. `scripts/test-backup-restore.sh`: cópia de segurança e restauração (também roda na CI).
> 3. Pacote `.deb` instalado num Ubuntu 24.04 limpo (debootstrap), com nginx e TLS.
> 4. O mesmo pacote no contêiner de emulação (`deploy/emulacao/`), usado pelo painel do começo ao fim.

## 1. Alarmes, notificações, presets, MPTS e transcoder

| Passo | Requisito |
|---|---|
| 1. Webhook com segredo de assinatura e trap SNMP v2c; os segredos voltam mascarados | US-9.2, T12.4, T12.5 |
| 2. Regra do `CC_AUSENTE` alterada pela API: 3 s para abrir, 2 s para fechar | T12.2, T12.3 |
| 4. Legenda some por 1 s: nada abre (persistência) | T12.2 |
| 5. Legenda some de verdade: alarme abre, operador marca como visto, a legenda volta e o alarme fecha; histórico com duração e quem viu | T12.2, T12.3 |
| 6. O receptor do webhook recusa duas vezes: novas tentativas em 10 s e 60 s com a mesma entrega, assinatura HMAC conferida; o `snmptrapd` recebe abertura e fechamento | T12.4, T12.5 |
| 7. `/metrics` liberado para o IP do Prometheus | T12.8 |
| 8. Preset a partir do canal; canal novo só com nome, entrada e destino | T14.1, T14.2 |
| 9. Exportação sem segredos; a importação simulada diz o que cria e o que ignora | T14.3 |
| 10. MPTS: o servidor propõe o remapeamento; PAT com os dois serviços, PIDs deslocados, taxa constante com nulos | T14.4 |
| 11. Transcoder: recebe o TS de um canal por UDP e entrega em outra resolução | T14.6 |

Saída registrada:

```
1. Destinos de notificação: webhook assinado (o receptor falha 2 vezes de propósito) e trap SNMP v2c
    Plantão técnico | segredo: {'last4': '2026', 'set': True}
    NMS | community: {'last4': 'a-ro', 'set': True}
2. Regra do CC_AUSENTE: abre depois de 3 s sem legenda e só fecha com 2 s de legenda de volta
    CC_AUSENTE major 3000 ms / 2000 ms
3. Canal 'Programa' no ar, com legenda e saída para o MPTS
4. A legenda some por 1 s e volta: nada abre (persistência)
   alarmes abertos do canal: []
5. A legenda some de verdade: CC_AUSENTE abre, vai para o painel, o webhook e o NMS
   major CC_AUSENTE — Sinal no ar sem closed caption há mais de 1 s
   o operador marca como visto:
   visto por John
   histórico: abriu 16:46:34, fechou 16:46:39, durou 5 s, visto por John
6. Webhook do CC_AUSENTE: falha, nova tentativa em 10 s, falha, nova em 60 s, entregue
   tentativa 1: alarm.opened | entrega ad038558 | assinatura confere | receptor respondeu 500
   tentativa 2: alarm.opened | entrega ad038558 | assinatura confere | receptor respondeu 500
   tentativa 3: alarm.opened | entrega ad038558 | assinatura confere | aceita
   traps do CC_AUSENTE recebidos pelo snmptrapd:
     morfeuAlarmOpened   código CC_AUSENTE, severidade 2
     morfeuAlarmCleared  código CC_AUSENTE, severidade 2
7. Prometheus: /metrics para o IP liberado (o X-Real-IP é o que o nginx manda)
   morfeu_alarms_active{severity="critical"} 0
   morfeu_alarms_active{severity="major"} 1
   morfeu_alarms_active{severity="minor"} 0
   morfeu_alarms_active{severity="warning"} 0
   morfeu_alarms_active{severity="info"} 0
8. Preset a partir do canal e um canal novo com ele (só nome, entrada e destino)
   Notícias: 640 x 360 1200 kbit/s (do preset)
9. Exportar e importar: a simulação mostra o que entra, sem gravar
   exportados: 2 canais, 1 presets; segredos no arquivo: False
   no arquivo, o canal 'Notícias' vira 'Notícias 2' (para a simulação ter o que criar):
   skip    preset   SD para retorno
   create  channel  Notícias 2
   skip    channel  Programa
10. MPTS com os dois canais: os PIDs repetem, o servidor propõe o remapeamento
   MPTS_REMAP_REQUIRED: [('Programa', 'service_id', 1, 'PIDs +0'), ('Notícias', 'service_id', 2, 'PIDs +256')]
   PAT: serviços [('service_id 1', 'PMT 256'), ('service_id 2', 'PMT 512')]
   PIDs com dados: [256, 257, 258, 512, 513, 514]
   taxa: 5004 kbit/s (configurado 5000, completa com nulos: 4105 pacotes)
   painel: running, 5001 kbit/s, membros recebendo: [True, True]
11. Transcoder: recebe o Retorno do Programa (640x360) por UDP e entrega em 480x270 a 600 kbit/s
   (para o MPTS e o canal Notícias antes: este ambiente tem 2 núcleos e o servidor recusa o que não cabe)
   iniciar: starting
   h264,480,270
   aac
OK: fim da demonstração
```

Observações:

- O alarme `major` aberto no passo 7 é o `DISCO_CHEIO` do próprio ambiente de desenvolvimento (disco em 95%); ele também vai para o webhook, por isso o receptor do roteiro conta as tentativas por entrega.
- A legenda de teste é desligada e religada por um comando ao worker que só existe em emulação (`emulate_captions`). A demonstração achou uma corrida no roteiro: o comando era enviado e o socket fechado sem esperar a resposta, e às vezes o worker não chegava a ler. Os roteiros dos Lotes D e E agora esperam a resposta.
- A severidade 2 no trap é `major` na MIB (`critical` = 1).

## 2. Cópia de segurança e restauração

```
1. Dois canais: ['Atalaia HD', 'Atalaia Notícias']
2. Cópia com a API no ar (três vezes: ficam só as 2 mais novas, aqui e na pasta de rede)
   cópia: /tmp/morfeu-backup.vY52/backup/morfeu-20261207-134827.db.gz (12K)
   cópia de rede: /tmp/morfeu-backup.vY52/rede
3. Apaga o canal Atalaia HD
   DELETE: 204
   canais: ['Atalaia Notícias']
4. Para a API e restaura a cópia
   banco atual guardado em /tmp/morfeu-backup.vY52/db/morfeu.db.antes-restauracao-20261207-134829
   banco restaurado de /tmp/morfeu-backup.vY52/backup/morfeu-20261207-134827.db.gz
   atenção: os segredos (chaves BISS, passphrases) só abrem com a mesma chave mestra
5. A API volta com os dois canais e a chave BISS ainda abre
   canais: ['Atalaia HD', 'Atalaia Notícias']
   chave BISS gravada: {'last4': '89ab', 'set': True}
   pôr no ar: 200
   estado: on_air
6. Um arquivo que não é banco do Morfeu é recusado
   morfeuctl: o arquivo não é um banco íntegro: Error: in prepare, file is not a database (26)
OK: cópia e restauração conferidas
```

## 3. Pacote `.deb` num Ubuntu 24.04 limpo

Base criada com `debootstrap --variant=minbase noble` (sem nada do projeto) e o pacote instalado com `apt-get install ./morfeu_0.1.0+2925a8b_amd64.deb`, que puxou 353 dependências (GStreamer, nginx, sqlite3, snmp). Sem systemd no chroot, a API e o nginx foram iniciados à mão, com o mesmo usuário e o mesmo arquivo de ambiente da unidade.

| Conferido | Resultado |
|---|---|
| Instalação | Usuário `morfeu` nos grupos `video` e `morfeu-hls`; `www-data` só no `morfeu-hls`; chave mestra 0640 `root:morfeu`; certificado autoassinado; site do nginx ligado e o padrão do Ubuntu desligado; unidades habilitadas |
| Pastas | `/var/lib/morfeu` 0751; `db/` 0750; `backup/` 0700; `hls/` 2750 `morfeu:morfeu-hls`; banco 0640 |
| HTTPS | `/healthz` 200; assistente, login, criação de canal com HLS e início pela API, tudo pelo nginx |
| HLS pelo nginx | Playlist master e variante 200 (`application/vnd.apple.mpegurl`), segmento 200 (95 KB); listar a pasta `/hls/` dá 404 |
| IP do cliente | A auditoria registra o IP real (`X-Real-IP`); antes deste lote o nginx não mandava o cabeçalho e o bloqueio de login por IP veria todo mundo como 127.0.0.1 |
| Cabeçalhos | CSP, `X-Content-Type-Options`, `X-Frame-Options`, `Referrer-Policy`, `Permissions-Policy`, `Cross-Origin-Opener-Policy` e HSTS na página e na API; `server_tokens off` |
| TLS | `morfeuctl tls-instalar` recusa chave que não corresponde ao certificado e instala o par certo |
| Cópia pelo usuário do serviço | `morfeuctl backup` como `morfeu`: arquivo 0600 em `backup/` |
| Remoção (`purge`) | Remove certificado, site e unidades; mantém a chave mestra e os dados, como documentado |
| `lintian` | Sem erros, exceto o e-mail provisório do mantenedor (`.local`) |
| `systemd-analyze security` | `morfeu-api` 1,6 e `morfeu-backup` 1,0 ("OK") |
| `nft -c -f` | Regras do firewall válidas |

Achados corrigidos durante o teste: `http2 on` não existe no nginx 1.24 do Ubuntu 24.04 (voltou para `listen ... ssl http2`); a CSP bloqueava as fontes que o Vite embute em `data:` (`font-src 'self' data:`) e os estilos que o React põe nos medidores (`style-src 'unsafe-inline'`); o `morfeuctl` não recarregava o nginx sem systemd (contêiner).

## 4. Contêiner de emulação e o painel do começo ao fim

Imagem montada com `deploy/emulacao/Dockerfile` sobre a mesma base limpa (o Docker Hub não é acessível daqui; no notebook a base é `ubuntu:24.04`). O contêiner subiu `healthy` e o painel foi usado num navegador, por `https://localhost:8443`:

1. Assistente inicial: criação do administrador.
2. Novo canal pelo editor: nome, vídeo 640×360 progressivo a 1500 kbit/s, TS a 2500 kbit/s, saída HLS com um perfil.
3. Iniciar: o canal entra no ar e a saída HLS aparece como "Enviando".

Na primeira tentativa, com o padrão de 1080i a 12 Mbit/s, o servidor recusou por CPU ("o canal precisa de ~4,2 núcleos… o limite é 1,4"); o painel mostrava só "1 campo inválido". Corrigido: com um problema só, o aviso mostra a mensagem dele.

| Tela | Imagem |
|---|---|
| Mosaico com dois canais no ar, medidor de áudio e tally | `img/lote-e/mosaico.png` |
| Detalhe do canal pelo pacote (HTTPS) | `img/lote-e/detalhe-canal-pacote.png` |
| Editor: erro da API no campo e contagem por aba | `img/lote-e/editor-erro-por-campo.png` |
| Alarmes abertos com reconhecimento | `img/lote-e/alarmes.png` |
| Saúde do servidor e portas SDI | `img/lote-e/sistema.png` |
| Mosaico no celular (390 px) | `img/lote-e/mosaico-celular.png` |

## O que fica para o servidor

- **T12.6** valores reais de GPU e temperatura (aqui não há sensor nem NVIDIA).
- **T15.5** atualização sem derrubar os canais: hoje os workers são filhos da API em produção também; depende da unidade `morfeu-worker@.service` (T5.14).
- **T15.7** aceitação com os 5 cenários do PRD; conferir os nomes de dispositivo do `DeviceAllow` (`/proc/devices`).
