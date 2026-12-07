# Demonstração do Lote D (emulação) — o programa com intervalo comercial

> Roteiro reproduzível: `scripts/demo-lote-d.sh`. A API sobe em modo emulação; o canal encoder "Programa" usa a fonte de teste com uma legenda de teste em roll-up ("MORFEU hh:mm:ss" a cada 2 s), no lugar da legenda que viria da DeckLink.
> Execução registrada em 2026-12-07, no ambiente de desenvolvimento (2 núcleos, sem GPU nem DeckLink), com o plugin `fdkaac` do pacote instalado e o TSDuck 3.45 para decifrar.

## O que a demonstração mostra

| Passo | Requisito |
|---|---|
| 1. Canal com SCTE-35, legenda (repasse + WebVTT), duas faixas de áudio, saída BISS-1 e HLS; a chave aparece mascarada | US-6.1, US-7.1, US-8.1, T11.5 |
| 2. No ar com a legenda presente e sem alarmes | T10.3 |
| 3. Todo pacote de áudio e vídeo da saída sai cifrado; o TSDuck decifra com a chave | T11.1, T11.2 |
| 4. Faixa 1 em AAC-LC e faixa 2 em HE-AAC v2, conferidas pelo ffprobe | T4.12 |
| 5. A legenda chega ao TS como SEI A/53 (lida pelo ffmpeg) | T10.1 |
| 6. A chave BISS é revelada por quem pode, com registro na auditoria (sem o valor) | T11.5 |
| 7. Break de 6 s: a mesma `Idempotency-Key` devolve a mesma resposta; duplo clique sem chave devolve o break atual (200); `CUE-OUT`/`CUE-IN` no HLS; a volta automática encerra o break | US-6.2, T9.3 a T9.6 |
| 8. Playlist master com o grupo de legendas e `.vtt` com `X-TIMESTAMP-MAP` | T10.2 |
| 9. A legenda some: `CC_AUSENTE` em 5 s; volta e o alarme fecha | T10.3 |
| 10. Log de eventos: saída e volta do break, alarme de legenda | T9.7 |
| 11. Ao parar, vídeo e legendas ganham `ENDLIST` | T8.5, T10.2 |

O passo 9 desliga a legenda de teste com um comando direto ao worker (`emulate_captions`), que só existe em modo emulação, como o `emulate_input` dos testes de queda de sinal.

## Saída registrada

```
1. Canal 'Programa': SCTE-35 no PID 500, legenda repassada + WebVTT, áudio AAC-LC e HE-AAC v2,
   saída UDP cifrada em BISS-1 e HLS para a Íris
   chave BISS gravada: {'last4': '89ab', 'set': True}
2. No ar: legenda presente e nenhum alarme
   estado: on_air | legenda: True | alarmes: []
3. O TS cifrado: sem a chave, ninguém vê; com a chave, o TSDuck decifra
   pacotes de áudio e vídeo cifrados: 6033 de 6033
4. Áudio no TS decifrado (perfis lidos pelo ffprobe):
   aac,LC,48000,2
   aac,HE-AACv2,48000,2
5. Legenda no TS (SEI A/53 lido pelo ffmpeg):
   <font face="Monospace">{\an7}MORFEU 11:41:45
   MORFEU 11:41:47</font>
6. Revelar a chave BISS: só administrador e engenharia, e fica na auditoria
   valor: 0123456789ab
   auditoria: secret.reveal {"channel":"Programa","field":"output:<id-da-saída>.biss.key"}
7. Break comercial de 6 s pela API: a automação repete o pedido e o operador dá duplo clique
   automação          : HTTP 201 | evento 42 | PTS 324877449 | criado agora: True
   automação de novo  : HTTP 201 | evento 42 | PTS 324877449 | criado agora: True
   duplo clique (sem chave): HTTP 200 | evento 42 | PTS 324877449 | criado agora: False
   break em andamento: True
   playlist do HLS em volta do corte:
     seg00004.ts
     #EXT-X-CUE-OUT:DURATION=6
     #EXTINF:2.002000093460083,
     seg00005.ts
     --
     seg00006.ts
     #EXT-X-CUE-IN
     #EXTINF:2.002000093460083,
     seg00007.ts
   depois da volta automática, break em andamento: False
8. Legendas WebVTT para a Íris
   #EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="subs",NAME="Português",LANGUAGE="por",DEFAULT=YES,AUTOSELECT=YES,URI="subs/index.m3u8"
   #EXT-X-STREAM-INF:BANDWIDTH=1020800,RESOLUTION=640x360,CODECS="avc1.4d4028,mp4a.40.2",SUBTITLES="subs"
     WEBVTT
     X-TIMESTAMP-MAP=MPEGTS:325057993,LOCAL:00:00:00.000
     
     00:00:00.000 --> 00:00:00.333
     MORFEU 11:41:49
     MORFEU 11:41:51
     
     00:00:00.333 --> 00:00:02.002
9. A legenda some do sinal ao vivo: CC_AUSENTE em 5 s; volta e o alarme fecha
   legenda: False | alarmes: [('CC_AUSENTE', 'Sinal no ar sem closed caption há mais de 5 s')]
   legenda: True | alarmes: []
10. Log de eventos do canal
   11:41:50 scte35_out     {'auto_return': True, 'duration_ms': 6000, 'event_id': 42, 'pts': 324877449, 'starts_in_ms': 999}
   11:41:57 scte35_in      {'auto_return': True, 'event_id': 42}
   11:42:04 alarm_raised   {'code': 'CC_AUSENTE', 'message': 'Sinal no ar sem closed caption há mais de 5 s', 'value': 5.0}
   11:42:07 alarm_cleared  {'code': 'CC_AUSENTE', 'message': ''}
11. Ao parar, vídeo e legendas ganham ENDLIST:
   /r0/index.m3u8
   /subs/index.m3u8
```

## Dois defeitos achados pela demonstração (corrigidos, com teste)

- **Break preso na API:** depois da volta automática do worker, `GET /splices/current` ainda mostrava o break. A API agora fecha o break ao receber o evento `scte35_in` (teste `break_scte35_pela_api_idempotente_com_volta_e_registro`).
- **Workers órfãos:** a API em emulação só tratava o Ctrl+C. Com `kill` (SIGTERM, como o systemd e o Docker fazem), ela saía e os workers seguiam no ar mandando TS. Agora o SIGTERM também encerra tudo (teste `sigterm_na_api_em_emulacao_para_os_workers`). O roteiro do Lote C sofria do mesmo defeito ao terminar.

## O que ainda falta para o Lote D no servidor

- T9.8: SCTE-104 real vindo do playout pela DeckLink.
- T10.5: legenda real da emissora entrando pela VANC (`output-cc`) e saindo no decoder (`cc-line` 9).
- T11.6: interoperabilidade BISS-1 e BISS-E com o IRD comercial da emissora.
