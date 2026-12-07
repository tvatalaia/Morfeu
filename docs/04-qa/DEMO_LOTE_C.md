# Demonstração do Lote C (emulação) — o cenário da externa

> Roteiro reproduzível: `scripts/demo-lote-c.sh`. A API sobe em modo emulação; um "kit de externa" de teste (`gst-launch-1.0`) manda TS H.264/AAC por SRT cifrado. A saída SDI é emulada (consumidor no ritmo do relógio) e o HLS é gravado em disco como no servidor.
> Execução registrada em 2026-12-07, no ambiente de desenvolvimento (2 núcleos, sem GPU nem DeckLink). Perfis HLS pequenos porque, na emulação, tudo é codificado em CPU.

## O que a demonstração mostra

| Passo | Requisito |
|---|---|
| 1. Ponta SRT aberta para a internet sem passphrase é recusada | T6.7 |
| 2–3. Canal decoder no ar sem o kit: SDI e HLS saem com o slate | US-4.1, T7.5 |
| 4. Kit com Stream ID errado é recusado, com alarme | US-3.2, T6.4, T6.6 |
| 5. Kit certo: no ar em menos de 3 s, com formato, origem, taxa e RTT | US-3.2, T6.2, T6.5 |
| 6. URL do HLS publicada pela API; master com 2 perfis; cortes alinhados | US-5.1, US-5.2, T8.4, T8.5, T8.8 |
| 7. O link cai: slate na saída; o kit volta e o canal volta sozinho | US-3.2, T7.5 |
| 8. Saída entra e sai com o canal no ar, sem reiniciar o worker | US-2.3, T8.1, T8.3 |
| 9. Log de eventos: recusas, conexões, formato, alarmes | T6.6 |
| 10. Ao parar, as playlists ganham `ENDLIST` | T8.5 |

## Saída registrada

```
1. Uma ponta SRT aberta para a internet sem passphrase é recusada:
    input.srt.passphrase REQUIRED — Ponta SRT alcançável pela internet exige passphrase (ou restrinja a origens da rede interna)
2. Com passphrase: canal decoder 'Externa' (SRT listener → SDI 720p50 + HLS em 2 perfis)
   id 01a24ea9-d6d6-7243-a16b-f700aef802bc | passphrase gravada: {'last4': '2026', 'set': True}
3. No ar sem o kit: SDI e HLS saem com o slate, à espera da externa
   estado: no_input | qps na saída: 49.9
4. Um kit com o Stream ID errado é recusado (e o alarme aparece)
   alarmes: [('SRT_FALHA_AUTENTICACAO', 'entrada SRT: conexão de 127.0.0.1 recusada (Stream ID diferente do configurado)')]
5. O kit certo conecta: canal NO AR com formato, origem e estatísticas SRT
   entrou no ar em 1.4 s
   formato: 320x180p29.97 | origem: 127.0.0.1 | chegada: 789 kbit/s | RTT: 0.06 ms | erros CC: 0
6. HLS para a Íris (URL publicada pela API, playlist master com 2 perfis)
   /hls/01a24ea9-d6d6-7243-a16b-f700aef802bc/01a24ea9-d6d6-7243-a16b-f6ff769d102e/master.m3u8
   #EXT-X-STREAM-INF:BANDWIDTH=1130800,RESOLUTION=640x360,CODECS="avc1.4d4028,mp4a.40.2"
   #EXT-X-STREAM-INF:BANDWIDTH=470800,RESOLUTION=320x180,CODECS="avc1.4d4028,mp4a.40.2"
   segmentos r0: 4 | r1: 4 | cortes alinhados: True
7. O link da externa cai: SEM ENTRADA com slate, e volta sozinho quando o kit reconecta
   estado: no_input | qps na saída: 49.9
   estado: on_air
8. Uma saída HLS de monitoração entra a quente (sem reiniciar o canal) e sai
   URL: /hls/01a24ea9-d6d6-7243-a16b-f700aef802bc/01a24eaa-322b-7379-b9c5-11f1f6e1111e/master.m3u8
   saídas: ['Switcher', 'Íris', 'Monitor'] | reinício necessário: False
   remoção: HTTP 204
   mesmo worker (pid 32738): True
9. Log de eventos do canal (últimos 20)
   04:01:28 srt_peer_rejected      {'ip': '127.0.0.1', 'reason': 'Stream ID diferente do configurado', 'stream_id': 'intruso'}
   04:01:28 alarm_raised           {'code': 'SRT_FALHA_AUTENTICACAO', 'message': 'entrada SRT: conexão de 127.0.0.1 recusada (Stream ID diferente do configurado)', 'value': 1.0}
   04:01:31 srt_peer_connected     {'ip': '127.0.0.1'}
   04:01:31 input_format_changed   {'format': '320x180p29.97'}
   04:01:32 alarm_cleared          {'code': 'SRT_FALHA_AUTENTICACAO', 'message': ''}
   04:01:42 srt_peer_rejected      {'ip': '127.0.0.1', 'reason': 'já existe um caller conectado', 'stream_id': 'externa1'}
   04:01:43 srt_peer_rejected      {'ip': '127.0.0.1', 'reason': 'já existe um caller conectado, mas sem dados; reabrindo a escuta', 'stream_id': 'externa1'}
   04:01:44 srt_disconnected       {'ip': '127.0.0.1'}
   04:01:45 srt_peer_connected     {'ip': '127.0.0.1'}
10. Ao parar, as playlists HLS ganham ENDLIST:
   /r0/index.m3u8
   /r1/index.m3u8
```

## O que ainda falta para o Lote C no servidor

- T6.8: kit de externa real pela internet (4G/5G) por 30 min.
- T7.6 e T7.7: saída na DeckLink com áudio embutido, genlock e `REF_AUSENTE`.
- T7.4 (parte): pass-through de Dolby (SMPTE 337) até a saída SDI. A decodificação de AAC, MP2 e AC-3 já está pronta.
