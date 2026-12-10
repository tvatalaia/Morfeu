# Observabilidade — Morfeu

> Fase 6. O que o Morfeu mede, onde cada coisa aparece e como ligar no monitoramento da
> emissora (NMS, Prometheus, automação). O que fazer com cada alarme está no `RUNBOOK.md`.

## 1. Onde olhar

| Quero ver | Onde |
|---|---|
| Todos os canais de uma vez | Painel → **Mosaico** (cor e estado por canal, miniatura a cada segundo, medidores de áudio 5×/s) |
| Um canal em detalhe | Clique no canal: sinal, saídas com estatísticas SRT, condições de alarme agora e eventos |
| Alarmes abertos e passados | Painel → **Alarmes** (abas Abertos e Histórico) |
| Saúde do servidor | Painel → **Sistema** (CPU, memória, disco, temperatura, GPU, rede e 24 h por minuto) |
| Quem mudou o quê | Painel → **Auditoria** (só Administrador) |
| Log técnico | `journalctl -u morfeu-api -f` no servidor |

## 2. Alarmes

Cada alarme tem **persistência** (quanto tempo a condição precisa durar para abrir) e
**calma** (quanto tempo normal para fechar), o que evita alarme piscando. Limites e
severidades mudam em **Alarmes → aba Regras** (Engenharia e Administrador).

| Código | Severidade | Abre quando |
|---|---|---|
| `ENTRADA_PERDIDA` | Crítico | Canal sem sinal de entrada por 1 s (fecha com 2 s de sinal) |
| `CANAL_FALHOU` | Crítico | O canal caiu 5 vezes em 10 min e o sistema parou de tentar |
| `BISS_CHAVE_INVALIDA` | Crítico | A chave BISS não decifra o sinal recebido |
| `HARDWARE_AUSENTE` | Crítico | Placa DeckLink ou GPU sumiu |
| `CANAL_REINICIADO` | Maior | O processo do canal caiu e voltou sozinho |
| `ENTRADA_INSTAVEL` | Maior | Entrada caindo e voltando seguidamente |
| `SAIDA_FALHOU` | Maior | Uma saída parou com erro; o canal e as outras saídas seguem; nova tentativa a cada 30 s |
| `SRT_DESCONECTADO` | Maior | Entrada ou saída SRT sem conexão |
| `SRT_FALHA_AUTENTICACAO` | Maior | Conexões SRT recusadas por senha ou Stream ID |
| `CODEC_NAO_SUPORTADO` | Maior | Decoder recebeu um codec que não decodifica |
| `AUDIO_SILENCIO` | Maior | Faixa de áudio abaixo de −60 dBFS por 10 s com a entrada presente |
| `CC_AUSENTE` | Maior | Sinal no ar sem closed caption pelo tempo configurado no canal |
| `FORMATO_INCOMPATIVEL` | Maior | Formato da entrada SDI diferente do configurado |
| `REF_AUSENTE` | Maior | Saída SDI sem referência de sincronismo |
| `DISCO_HLS_CHEIO` / `DISCO_CHEIO` | Maior | Disco de dados acima de 90 % |
| `TEMPERATURA_ALTA` | Maior | CPU ou GPU acima de 85 °C por 30 s |
| `REDE_SEM_LINK` | Maior | Interface de **mídia** sem link por 2 s (ou sumiu) |
| `SRT_PERDA_ALTA` | Menor | Perda de pacotes SRT acima do limite |
| `TS_ERROS_CC` | Menor | Erros de continuidade no TS recebido |
| `SCTE104_INVALIDO` | Menor | Mensagem SCTE-104 malformada vinda do playout |
| `PASSTHROUGH_SEM_DOLBY` | Menor | Par configurado para Dolby sem Dolby no sinal |
| `CPU_ALTA`, `MEMORIA_ALTA`, `GPU_CODIFICADOR_ALTO` | Aviso | Acima de 90 % por 1 min |
| `NOTIFICACAO_FALHOU` | Aviso | Um destino de notificação não recebeu depois das novas tentativas |
| `ALARME_INTERMITENTE` | Aviso | Um alarme abriu e fechou 5 vezes em 10 min |

`FORMATO_INCOMPATIVEL`, `REF_AUSENTE` e `PASSTHROUGH_SEM_DOLBY` dependem da DeckLink real
e são validados na janela do servidor (`JANELA_SERVIDOR.md`).

No **Mosaico**, cada operador pode ligar **Alerta sonoro em alarme crítico**: dois bipes
quando abre um alarme crítico novo. A escolha vale para aquele navegador.

## 3. Notificações para fora

Em **Alarmes → aba Notificações → Novo destino** (Engenharia e Administrador). Cada destino
escolhe a severidade mínima. Abertura e fechamento de alarme geram uma notificação cada.
Se o destino não responder, o Morfeu tenta de novo 3 vezes e, se não der, abre
`NOTIFICACAO_FALHOU`.

### 3.1 Webhook

`POST` em JSON para a URL cadastrada, com os cabeçalhos:

| Cabeçalho | Conteúdo |
|---|---|
| `X-Morfeu-Delivery` | Identificador da entrega (o mesmo nas novas tentativas: descarte repetidos) |
| `X-Morfeu-Signature` | `sha256=<hex>`: HMAC-SHA256 do corpo com o segredo cadastrado |

Confira a assinatura antes de confiar no corpo. Só `http` e `https`, sem redirecionamento,
e nunca para endereços internos do próprio servidor (proteção contra SSRF).

### 3.2 SNMP

Trap v2c (community) ou v3 (usuário com autenticação e privacidade). A MIB está em
`/usr/share/snmp/mibs/MORFEU-MIB.txt`. A raiz usa um número de teste
(`1.3.6.1.4.1.8072.9999.9999.2026`) até a TI registrar o número da empresa na IANA; quando
vier, troque na MIB e em `snmp.enterprise_oid`.

## 4. Prometheus

`GET https://<servidor>/metrics`, no formato do Prometheus. Acesso por um destes:
- IP do Prometheus em `MORFEU_METRICS_ALLOW` (vírgulas separam vários) no
  `/etc/morfeu/morfeu.env`, depois `sudo systemctl restart morfeu-api`;
- token de API de perfil Somente-leitura (Painel → **Tokens**), no cabeçalho
  `Authorization: Bearer <token>`.

| Métrica | O que mede |
|---|---|
| `morfeu_channel_state` | Estado de cada canal (rótulo `state`) |
| `morfeu_channel_input_present`, `morfeu_channel_input_bitrate_kbps` | Entrada presente e taxa |
| `morfeu_channel_fps`, `morfeu_channel_dropped_frames_total` | Quadros por segundo e perdidos |
| `morfeu_channel_audio_peak_dbfs` | Pico de áudio por faixa |
| `morfeu_channel_captions_present` | Closed caption presente |
| `morfeu_channel_cc_errors_total` | Erros de continuidade no TS recebido |
| `morfeu_channel_input_srt_rtt_ms`, `morfeu_channel_input_srt_loss_percent` | SRT da entrada |
| `morfeu_output_bitrate_kbps`, `morfeu_output_srt_rtt_ms`, `morfeu_output_srt_loss_percent` | Por saída |
| `morfeu_channel_restarts_total` | Reinícios automáticos |
| `morfeu_alarms_active` | Alarmes abertos por severidade |
| `morfeu_notifications_pending` | Notificações na fila |
| `morfeu_system_cpu_percent`, `_memory_percent`, `_disk_percent`, `_temperature_celsius`, `_load` | Servidor |
| `morfeu_gpu_utilization_percent`, `_encoder_percent`, `_memory_used_mib`, `_temperature_celsius` | GPU |
| `morfeu_network_receive_mbps`, `morfeu_network_transmit_mbps` | Por interface |
| `morfeu_build_info` | Versão instalada |

Sugestão de regras no Prometheus: canal com `morfeu_channel_input_present == 0` por 10 s;
`morfeu_alarms_active{severity="critical"} > 0`; disco acima de 85 %.

## 5. Quanto tempo cada coisa fica guardada

| Dado | Prazo | Onde muda |
|---|---|---|
| Métricas por minuto (gráficos de 24 h) | 7 dias | `retention.metric_days` |
| Eventos dos canais | 90 dias | `retention.channel_event_days` |
| Alarmes fechados | 365 dias | `retention.alarm_days` |
| Auditoria | 365 dias (cadeia de hashes conferida) | `retention.audit_days` |
| Notificações entregues | 30 dias | `retention.outbox_days` |
| Itens excluídos (canais, usuários anonimizados) | 30 dias | `retention.deleted_days` |
| Cópias do banco | 14 cópias | `MORFEU_BACKUP_KEEP` |

Os prazos `retention.*` ficam na tabela `setting` do banco; a tela de configurações ainda
não existe (ver `API_SPEC.md`).
