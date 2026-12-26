# API_SPEC — Morfeu

> **Status:** Rascunho v0.1 — aguardando aprovação (Gate da Fase 2)
> Contrato formal: [`openapi.yaml`](./openapi.yaml) (OpenAPI 3.1). Este documento explica as convenções e lista todos os endpoints; o OpenAPI detalha os esquemas.

---

## 1. Convenções gerais

| Item | Regra |
|---|---|
| Estilo | REST sobre HTTPS, JSON (`application/json; charset=utf-8`) |
| Base | `https://<servidor>/api/v1` |
| Versionamento | Na URL (`/v1`). Mudanças incompatíveis só em `/v2`; campos novos podem surgir em `/v1` e os clientes devem ignorar campos desconhecidos |
| Nomes | `snake_case` nos campos; recursos no plural; ações como sub-recurso `POST /channels/{id}/actions/start` |
| Datas | ISO-8601 UTC (`2026-12-06T15:04:05.123Z`) |
| IDs | UUID v7 em texto |
| Tempo real | WebSocket em `/api/v1/ws` (§6) |
| Documentação interativa | `/api/docs` (somente na rede de gestão, exige login) |

---

## 2. Autenticação

| Cliente | Mecanismo |
|---|---|
| Interface web | Cookie de sessão `morfeu_session` (`HttpOnly`, `Secure`, `SameSite=Strict`), renovado a cada uso, expira após 12 h sem atividade. Toda requisição que altera estado exige também o cabeçalho `X-Morfeu-CSRF` com o valor recebido no login |
| Sistemas (Íris, Chronos, scripts) | `Authorization: Bearer mf_<prefixo>_<segredo>`. O token é exibido uma única vez, na criação |

Respostas de autenticação: **401** quando não há credencial válida, **403** quando a credencial não tem permissão para a ação.

---

## 3. Erros padronizados

Formato **Problem Details (RFC 9457)**, `Content-Type: application/problem+json`:

```json
{
  "type": "https://morfeu.local/errors/validation",
  "title": "Dados inválidos",
  "status": 422,
  "code": "VALIDATION_FAILED",
  "detail": "2 campos inválidos",
  "errors": [
    {"field": "video.bitrate_kbps", "code": "OUT_OF_RANGE", "message": "Para H.264 HD, use de 1000 a 80000", "min": 1000, "max": 80000},
    {"field": "ts.video_pid", "code": "DUPLICATE_PID", "message": "PID 257 já usado por audio[0]"}
  ],
  "request_id": "01J..."
}
```

| HTTP | `code` | Quando |
|---|---|---|
| 400 | `BAD_REQUEST` | JSON malformado, parâmetro de consulta inválido |
| 401 | `UNAUTHENTICATED` | Sem sessão ou token válido |
| 401 | `PASSWORD_CHANGE_REQUIRED` | Primeiro acesso: só a troca de senha é permitida |
| 403 | `FORBIDDEN` | Perfil sem permissão |
| 403 | `CSRF_INVALID` | Cabeçalho `X-Morfeu-CSRF` ausente ou diferente do recebido no login |
| 403 | `CHANNEL_PROTECTED` | Operador tentando parar canal protegido |
| 404 | `NOT_FOUND` | Recurso inexistente ou excluído |
| 409 | `CONFLICT_BINDING` | Porta ou destino de rede já usado (inclui `conflicting_channel`) |
| 409 | `CONFLICT_SDI_PORT` | Porta SDI já usada |
| 409 | `INVALID_STATE` | Ação incompatível com o estado (ex.: excluir canal no ar) |
| 409 | `SETUP_ALREADY_DONE` | Assistente já concluído |
| 409 | `SETUP_REQUIRED` | Qualquer rota (exceto `/setup`) antes de concluir o assistente |
| 409 | `LAST_ADMIN` | Excluir ou rebaixar o último administrador |
| 409 | `CONFIG_REJECTED` | `actions/apply`: a nova configuração não entrou no ar; a anterior foi restaurada (inclui `status`) |
| 409 | `SLATE_IN_USE` | Excluir slate usado por algum canal |
| 409 | `SCTE_DISABLED` · `NO_ACTIVE_BREAK` · `SPLICE_REJECTED` | Breaks SCTE-35 (seção 5.6) |
| 409 | `OUTPUT_REJECTED` | Saída alterada com o canal no ar que o worker não conseguiu montar (inclui `worker_code`); nada é gravado |
| 409 | `MPTS_REMAP_REQUIRED` | Canais do MPTS com PIDs ou Service IDs repetidos: inclui `proposal[]` (`channel_id`, `channel`, `service_id`, `original_service_id`, `pid_offset`); reenviar com `accept_remap: true` |
| 409 | `MPTS_NO_PORTS` | Acabaram as portas internas de alimentação do MPTS (47000 em diante) |
| 409 | `CHANNEL_IN_MPTS` · `OUTPUT_IN_MPTS` | Remover canal ou saída interna que alimenta um MPTS (tire o canal do MPTS antes) |
| 409 | `IN_USE` | Preset modelo ou slate em uso |
| 503 | `WORKER_UNAVAILABLE` | O worker do canal não respondeu a uma alteração a quente; nada é gravado |
| 412 | `VERSION_MISMATCH` | `If-Match` diferente da versão atual (inclui `current_version`, `updated_by`, `updated_at`) |
| 413 | `PAYLOAD_TOO_LARGE` | Corpo acima do limite (JSON: 2 MB; slate: 10 MB) |
| 415 | `UNSUPPORTED_MEDIA_TYPE` | Formato de arquivo não aceito |
| 422 | `VALIDATION_FAILED` | Regras de negócio (lista em `errors`) |
| 422 | `SCHEMA_TOO_NEW` | `POST /config/import` com `schema_version` maior que o deste servidor (em `errors[0].code`) |
| 422 | `CAPACITY_EXCEEDED` | Sem capacidade de GPU ou CPU ao iniciar (em `errors[0].code`; inclui `resource`, `used`, `needed`, `limit`). No cadastro, vira só `capacity_warning` |
| 422 | `CONFIRMATION_REQUIRED` | Parar canal no ar sem `confirm_name` igual ao nome (em `errors[0].code`) |
| 423 | `ACCOUNT_LOCKED` | Conta bloqueada por tentativas (inclui `locked_until`) |
| 428 | `PRECONDITION_REQUIRED` | Faltou `If-Match` numa alteração |
| 429 | `RATE_LIMITED` | Limite de requisições (cabeçalho `Retry-After`) |
| 500 | `INTERNAL` | Erro inesperado (sem detalhes internos; usar `request_id` no log) |
| 503 | `WORKER_UNAVAILABLE` | O worker do canal não respondeu em 5 s |

Todo erro traz `request_id`, também devolvido no cabeçalho `X-Request-Id`.

---

## 4. Concorrência, idempotência e paginação

**Concorrência otimista (US-10.2):** recursos editáveis devolvem `ETag: "<version>"`. `PATCH`, `PUT` e `DELETE` exigem `If-Match`. Versão diferente → **412** com quem alterou e quando.

**Idempotência:** `POST` de ações (`actions/*`, `splices`) aceita `Idempotency-Key` (até 64 caracteres). A mesma chave em até 24 h devolve a resposta original sem repetir a ação. Iniciar um canal já no ar devolve **200** com o estado atual (não é erro).

**Paginação por cursor** nas listas que crescem (auditoria, alarmes, eventos):
```
GET /api/v1/audit?limit=50&cursor=eyJzZXEiOjEyMzR9
→ {"items": [...], "next_cursor": "eyJzZXEiOjExODR9"}
```
`limit` padrão 50, máximo 500. `next_cursor` é `null` na última página. Listas pequenas (canais, presets, usuários) não são paginadas.

**Filtros:** parâmetros explícitos por recurso (`?channel_id=`, `?from=`, `?to=`, `?severity=`).

---

## 5. Catálogo de endpoints

Perfis: **A** Admin · **E** Engenharia · **O** Operador · **V** Somente-leitura · **I** Integração (token). Um token de integração com `channel.read` lê também o que é leitura operacional (saúde, capacidade, presets, MPTS, slates, histórico e regras de alarme); escrita só com a permissão própria. Conferido rota a rota por `scripts/qa/rbac_matrix.py` (Fase 5).

### 5.1 Configuração inicial e autenticação

| Método e caminho | Descrição | Perfis | US |
|---|---|---|---|
| `GET /setup` | Estado do assistente (`completed`); enquanto não concluído, também `hardware` (DeckLink com modelo e portas; GPU com modelo, memória, driver e NVENC) | público até concluir | 1.1 |
| `POST /setup` | Conclui o assistente (cria Admin, NICs, fuso) | público até concluir | 1.1 |
| `POST /auth/login` | Login `{username, password}`; devolve cookie, `csrf_token`, usuário e permissões efetivas | público | 11.1 |
| `POST /auth/logout` | Encerra a sessão | todos | — |
| `GET /auth/me` | Usuário atual, permissões efetivas e o `csrf_token` da sessão (o painel recarregado recupera o token por aqui) | todos | — |
| `POST /auth/password` | Troca a própria senha `{current_password, new_password}`; encerra as outras sessões | todos | 11.1 |

### 5.2 Usuários e tokens

| Método e caminho | Descrição | Perfis | US |
|---|---|---|---|
| `GET /users` · `POST /users` | Listar · criar (resposta traz `temporary_password`, exibida uma vez; troca obrigatória no 1º acesso) | A | 11.1 |
| `GET /users/{id}` · `PATCH /users/{id}` · `DELETE /users/{id}` | Detalhar · alterar · excluir | A | 11.1 |
| `POST /users/{id}/actions/unlock` | Desbloquear conta | A | 11.1 |
| `POST /users/{id}/actions/reset-password` | Gera senha temporária (exibida uma vez) | A | 11.1 |
| `GET /tokens` · `POST /tokens` · `DELETE /tokens/{id}` | Tokens de API. Criação: `{name, role, permissions?, expires_at?}` → `{id, prefix, token}`; o `token` aparece só nesta resposta. O perfil `integration` exige `permissions` explícitas, limitadas a `channel.read`, `channel.start_stop` e `channel.splice` | A | 11.1 |

### 5.3 Sistema

| Método e caminho | Descrição | Perfis | US |
|---|---|---|---|
| `GET /system/hardware` | DeckLinks, portas SDI, GPUs, NICs | A E O V · I com `channel.read` | 1.1 |
| `GET /system/health` | Leitura a cada 5 s: `cpu_pct`, `cpu_cores`, `load_1m`, `mem_pct`, `mem_total_bytes`, `disk_pct`, `temp_c`, `gpus[]` (`util_pct`, `encoder_pct`, `mem_used_mib`, `mem_total_mib`, `temp_c`) e `net{iface: {rx_mbps, tx_mbps}}`. Campo `null` quando o servidor não tem o sensor | A E O V | 9.3 |
| `GET /system/health/history?metric=&scope=&from=&to=` | Série de 1 min (`points[]` com `minute`, `avg`, `min`, `max`; padrão: últimas 24 h). `scope` = `system` ou o id de um canal; `available` lista as métricas gravadas (`cpu_pct`, `mem_pct`, `disk_pct`, `temp_c`, `gpu_util_pct`, `gpu_enc_pct`, `gpu_mem_pct` e, por canal, `out_bitrate_kbps`, `fps`, `cc_errors`…). Retenção: 7 dias | A E O V | 9.3 |
| `GET /system/capacity` | Capacidade usada e livre (sessões NVENC, CPU estimada) | A E O V | 9.3 |
| `GET /system/network` · `PATCH /system/network` | Interfaces com IP, velocidade, link e papel (`management`, `media`, `unused`). `PATCH {"interfaces":[{"name","role"}]}`; 409 `LAST_MANAGEMENT_INTERFACE` se ficar sem gestão. Com papéis definidos, entradas e saídas UDP/RTP só em interface de mídia (422 `NOT_MEDIA_INTERFACE`); mídia sem link abre `REDE_SEM_LINK` | A E (leitura) · A (escrita) | 1.2 |
| `GET /settings` · `PATCH /settings` | Política de senha, retenção, fuso, NTP. **Não implementado no MVP**: os valores ficam na tabela `setting` e mudam pelo banco (Fase 6: tela de configurações) | A | — |

### 5.4 Canais

| Método e caminho | Descrição | Perfis | US |
|---|---|---|---|
| `GET /channels` | Lista com estado ao vivo resumido | A E O V I | 9.1, 5.2 |
| `POST /channels` | Cria (opcional `preset_id`) | A E | 2.1 |
| `POST /channels/validate[?channel_id=]` | Valida sem salvar (regras, conflitos, capacidade). O editor chama enquanto a pessoa digita; com `channel_id`, as portas do próprio canal não são conflito e os segredos mascarados valem os salvos | A E | 2.1 |
| `GET /channels/{id}` | Configuração completa (segredos mascarados) | A E O V I | — |
| `PATCH /channels/{id}` | Altera; resposta indica `restart_required` | A E | 10.2 |
| `DELETE /channels/{id}` | Exclusão lógica; exige estado parado e não estar em MPTS | A E | 10.2 |
| `GET /channels/{id}/status` | Estado ao vivo (`state`, `reason`, `since`, `metrics`, `pid` em emulação, `restarts`) | A E O V I | 9.1 |
| `GET /channels/{id}/thumbnail.jpg` | Miniatura do preview | A E O V I | 9.1 |
| `POST /channels/{id}/actions/start` | Inicia | A E O · I com permissão | 10.2 |
| `POST /channels/{id}/actions/stop` | Para; corpo `{"confirm_name": "..."}` se estiver no ar | A E O (não protegido) | 10.2 |
| `POST /channels/{id}/actions/restart` | Reinicia o pipeline | A E O | 10.3 |
| `POST /channels/{id}/actions/apply` | Aplica alteração que exige reinício (com rollback automático) | A E | 10.2 |
| `GET /channels/{id}/events?type=&from=&to=&limit=&cursor=` | Log de eventos, mais recentes primeiro (`srt_peer_connected`, `srt_peer_rejected`, `srt_disconnected`, `input_format_changed`, `alarm_raised`, `alarm_cleared`, `hls_disk_purge`…); cursor = `id` | A E O V | 3.1, 6.1 |
| `POST /channels/{id}/secrets/{secret_field}/actions/reveal` | Revela uma chave (auditado, com `Cache-Control: no-store`). `secret_field`: `input.srt.passphrase`, `input.biss.key`, `input.biss.id`, `output:{oid}.srt.passphrase`, `output:{oid}.biss.key` ou `output:{oid}.biss.id`. Resposta `{"field", "value"}`; o evento de auditoria nunca guarda o valor | A E | 8.1 |

### 5.5 Entradas e saídas

| Método e caminho | Descrição | Perfis | US |
|---|---|---|---|
| `PUT /channels/{id}/input` | **Não implementado**: a entrada muda por `PATCH /channels/{id}` (campo `input`, exige aplicar) | A E | 2.1, 3.2 |
| `GET /channels/{id}/outputs` · `POST /channels/{id}/outputs` | Listar (com `status` e `url`) · adicionar (a quente, se no ar). Com o canal no ar, a alteração vai primeiro ao worker; só se ele aceitar o banco é gravado | A E (O V I leitura) | 2.3, 5.2 |
| `PATCH /channels/{id}/outputs/{oid}` · `DELETE /channels/{id}/outputs/{oid}` | Alterar (mescla JSON, RFC 7396) · remover, a quente. Exigem `If-Match` com a versão do **canal** | A E | 2.3 |
| `POST /channels/{id}/outputs/{oid}/actions/enable` · `.../disable` | Liga e desliga sem remover (canal protegido exige `channel.stop_protected`) | A E O | 2.3 |

### 5.6 SCTE-35 (US-6.2)

| Método e caminho | Descrição | Perfis |
|---|---|---|
| `POST /channels/{id}/splices` | Corpo `{"type": "out", "duration_ms": 120000, "event_id": 123, "preroll_ms": 4000, "auto_return": true}` ou `{"type": "in"}`. Resposta 201 `{"type", "channel_id", "break": {"event_id", "pts", "starts_in_ms", "duration_ms", "auto_return", "since"}, "created": true}`. Com break em andamento, um novo `out` devolve **200** com o break atual e `"created": false` (idempotente). Aceita `Idempotency-Key`. `preroll_ms` (0 a 10 000, padrão 4000) e `auto_return` (padrão do canal) são opcionais | A E O · I com permissão |
| `GET /channels/{id}/splices/current` | Break em andamento (`{"break": {...}}` ou `{"break": null}`) | A E O V I |

Códigos próprios: 409 `SCTE_DISABLED` (canal sem `ts.scte35_pid` ou sem `scte.manual`), 409 `NO_ACTIVE_BREAK` (`in` sem break), 409 `SPLICE_REJECTED` (o worker recusou), 409 `INVALID_STATE` (canal fora do ar), 503 se o worker não responder, 429 acima de 10 por minuto. Os eventos `scte35_out` e `scte35_in` entram no log de eventos do canal.

### 5.7 MPTS, presets e slates

| Método e caminho | Descrição | Perfis | US |
|---|---|---|---|
| `GET/POST /muxes` · `GET/PATCH/DELETE /muxes/{id}` | MPTS. Criação: `{name, tsid?, onid?, pat_version?, sdt_version?, mux_rate_kbps, output: {address, port, interface?}, members: [{channel_id, service_id?, pid_offset?, routes?, service_name?, service_type?, pmt_version?}], accept_remap?}`. `routes` é a **tabela de PIDs** (ADR-008): até 40 `{in_pid, out_pid, component_tag?}`; só os listados saem. Com `service_name`, o MPTS gera a SDT. Cada membro ganha uma saída UDP interna em 127.0.0.1 (porta a partir de 47000). A resposta traz `members[]` (com `routes`, `service_name`, `service_type`, `pmt_version`), `pat_version`, `sdt_version` e `status` (`state`: `running`, `restarting` ou `stopped`; `stats.out_kbps`; `stats.members[]` com `in_kbps` e `receiving`; `restarts`; `last_error`). `PATCH` aceita `name`, `mux_rate_kbps`, `output`, `tsid`, `onid`, `pat_version`, `sdt_version` e `members` (as tabelas dos mesmos canais, na mesma ordem; trocar canais = excluir e criar). No ar, o processo reinicia | A E (O V leitura) | 2.5 |
| `GET/POST /remuxes` · `GET/PATCH/DELETE /remuxes/{id}` | Re-mux de BTS para retransmissora (ADR-009, H1). Criação: `{name, input: {address, port, interface?}, output: {address, port, interface?, ttl?}, output_rtp?, patch: {channel?, area_code?, remote_control_key?, ts_name?, network_name?}}`. Campo ausente no `patch` = fica como vem do mux. `channel` de 7 a 13 ou 14 a 51 (vira a frequência da NIT). A resposta traz `frequency_hz` e `status` (`state`; `stats` com `in_mbps`, `out_mbps`, `receiving`, `not_bts`, `input_rtp`, `packets`, `nit_sections`, `nit_overflow`, `nit_dropped`, `parity`, `nit_in` e `nit_out`: o de/para da NIT lido do sinal). `PATCH` com `If-Match`; no ar, o processo reinicia. **H2:** `layout` (`{mode, guard, partial, layers: [{segments, modulation, code_rate, interleaving, source?}]}`) remonta o BTS na transmissão nova; `null` volta a só trocar a NIT; a resposta traz `layout` e `capacity_mbps`; `stats` ganha `tmcc_in`, `input_layers`, `layers` (`in_mbps`, `capacity_mbps`, `out_mbps`, `dropped`) e `rebuilt`. Com o re-mux no ar, `layout` que não leva o que chega dá 422 `DOES_NOT_FIT`. **H3:** `output_srt` (`{mode: caller|listener, address?, port, latency_ms?, passphrase?: {value} | {set: true}, key_length?}`) troca a saída UDP (então `output` pode faltar) e `null` volta ao UDP; a senha vai para o cofre e volta só como `{set, last4}`; `edge_status_url` (`http://…/status` do Morfeu Edge, `null` apaga). A resposta traz `output_srt`, `edge_status_url` e `edge` (`reachable`, `checked_at`, `error`, `stats`: o `GET /status` do Edge); `stats.srt` mostra o SRT visto da emissora | A E (O V leitura) | ADR-009 |
| `POST /remuxes/{id}/actions/start` · `.../stop` | Controle do re-mux (processo `morfeu-worker remux`, filho da API) | A E O | ADR-009 |
| `POST /muxes/preview` | Tabela final sem gravar: `{mux_id?, members}` → `{ok, services[] (PMT, PCR e cada componente com PID de entrada, de saída ou null e tag), channels[] (PIDs de cada canal, sempre)}`; conflito vem com `ok: false`, `field` e `message` | A E O V | ADR-008 |
| `POST /muxes/import-backup` | `{xml}` com o backup do mux Hitachi / Linear (`TableGenerator`) → `{network_name, network_id, pat_version, sdt_version, services[]}` com PMT, PCR, tipo e componentes (`pid`, `stream_type`, `component_tag`, `kind`: video, audio, caption, ginga, other). XML inválido: 422 no campo `xml` | A E O V | ADR-008 |
| `POST /muxes/{id}/actions/start` · `.../stop` | Controle do MPTS (processo `morfeu-worker mpts`, filho da API) | A E O | 2.5 |
| `GET/POST /presets` · `GET/PATCH/DELETE /presets/{id}` | Presets: `{id, name, type, is_template, body: {config, outputs, protected, autostart}, version}`. Os modelos (`is_template`) vêm com o sistema e não se alteram; segredos nunca vão para o preset | A E (O V leitura) | 10.1 |
| `POST /channels/{id}/actions/save-as-preset` | Cria preset a partir do canal `{name}` (sem segredos e sem entrada) | A E | 10.1 |
| `GET /slates` · `POST /slates` (multipart: `name`, `file`) · `DELETE /slates/{id}` | Imagens de segurança: PNG ou JPEG até 10 MB, conferidas pelo conteúdo e regravadas em PNG pelo servidor | A E | 10.4 |

### 5.8 Alarmes e notificações

| Método e caminho | Descrição | Perfis | US |
|---|---|---|---|
| `GET /alarms/active` | Alarmes abertos `{items, unacknowledged}`. Cada alarme: `id`, `code`, `severity`, `channel_id`, `channel_name`, `output_id`, `opened_at`, `cleared_at`, `duration_s`, `value`, `message`, `acked_by`, `acked_at` | A E O V I | 9.2 |
| `GET /alarms/history?channel_id=&code=&severity=&from=&to=&limit=&cursor=` | Histórico, mais recentes primeiro (`next_cursor`) | A E O V | 9.2 |
| `POST /alarms/{id}/actions/ack` | Reconhecer (idempotente; auditado) | A E O | 9.2 |
| `GET /alarm-definitions` (leitura: A E O V · I com `channel.read`) · `PATCH /alarm-definitions/{code}` (A E) | Regras: `severity`, `threshold` (`null` = sem limite), `persistence_ms` (quanto a condição dura antes de abrir), `clear_persistence_ms` (quanto tempo normal antes de fechar), `enabled`; `scope` e `description` só leitura. Em `ALARME_INTERMITENTE`, `threshold` é o número de aberturas e `persistence_ms` a janela. Vale na hora, sem reiniciar | A E | 9.2 |
| `GET/POST /notification-targets` · `PATCH/DELETE /notification-targets/{id}` | Destinos: `{kind: "webhook" \| "snmp_v2c" \| "snmp_v3", name, config, secret?, min_severity?, enabled?}`. `config` do webhook: `url` (HTTPS de preferência; endereços internos do próprio servidor recusados); do SNMP: `host`, `port` (162), e no v3 `user`, `auth_protocol` (`SHA`, `SHA-256`, `SHA-512`), `priv_protocol` (`AES`, `AES-256`), `engine_id`. `secret`: texto (assinatura do webhook, mínimo 16; community do v2c) ou `{auth, priv}` no v3 (mínimo 8 cada). A resposta mostra só `secret: {set, last4}` e `last_delivery` (`ok`, `at`, `error`) | A | 9.2 |
| `POST /notification-targets/{id}/actions/test` | Envia agora uma notificação `TESTE` e devolve `{ok, detail \| error, delivery_id}` | A | 9.2 |

Entrega: fila no banco (`notification_outbox`); novas tentativas em 10 s, 60 s e 300 s; depois disso desiste e abre o alarme `NOTIFICACAO_FALHOU` do servidor (com `output_id` = id do destino). Traps SNMP saem pelo `snmptrap` com a credencial num arquivo 0600, nunca na linha de comando; a MIB fica em `/usr/share/snmp/mibs/MORFEU-MIB.txt` (raiz `1.3.6.1.4.1.8072.9999.9999.2026` até a emissora registrar um PEN próprio; trocar em `snmp.enterprise_oid`).

### 5.9 Auditoria e configuração

| Método e caminho | Descrição | Perfis | US |
|---|---|---|---|
| `GET /audit?actor_id=&action=&object_id=&from=&to=` | Consulta (paginada) | A | 11.2 |
| `GET /audit/export.csv?from=&to=` | Exportação CSV | A | 11.2 |
| `GET /audit/verify` | Verifica a cadeia de hashes | A | 11.2 |
| `GET /config/export` | Exporta canais, presets e MPTS em JSON com `schema_version`, sem segredos | A E | 10.1 |
| `POST /config/import?dry_run=true` | Importa o JSON da exportação. Resposta `{dry_run, created, items[]}`, cada item com `type` (`channel`, `preset`, `mux`), `name`, `action` (`create`, `skip` se o nome já existe, `error`, `manual` para os MPTS, que se recriam à mão) e `messages`. Os segredos ficam em branco: preencha depois. Sem `dry_run`, grava numa transação só | A | 10.1 |

### 5.10 Operação (fora de `/api/v1`)

| Caminho | Descrição | Acesso |
|---|---|---|
| `GET /healthz` | O processo da API responde | Sem autenticação, só rede de gestão |
| `GET /readyz` | Banco acessível e workers consultáveis | Sem autenticação, só rede de gestão |
| `GET /metrics` | Métricas Prometheus | Token com perfil `viewer` ou lista de IPs |

---

## 6. WebSocket `/api/v1/ws`

Autenticação pela sessão (cookie) ou por `?token=` só para tokens de integração. Mensagens JSON com `type`.

Tópicos: `channels.status` (todos os canais), `channels.events` (eventos de todos os canais), `channel:<id>` (estado e eventos de um canal), `alarms` (abertura e fechamento de alarmes de canal e do servidor), `config` (alterações de configuração). Eventos chegam como `{"type": "channel.event", "channel_id", "at", "kind", "data"}`.

**URLs das saídas (US-5.2):** as saídas HLS trazem `url` = `<MORFEU_HLS_PUBLIC_BASE>/<canal>/<saída>/master.m3u8`; as SRT listener trazem `srt://<MORFEU_PUBLIC_HOST>:<porta>[?streamid=…]` quando o host público está configurado. Aparecem em `GET /channels/{id}` e em `GET /channels/{id}/outputs`.

**Estado ao vivo (Lote C):** `status.alarms` lista os alarmes abertos pelo worker (`code`, `output_id`, `message`, `since`); `metrics` traz `input_format`, `input_bitrate_kbps`, `input_peer`, `input_srt` (RTT, banda, perda, retransmitidos, descartados), `cc_errors` e, por saída, `state` (`connected`, `connecting`, `reconnecting`, `idle`, `sending`, `disabled`, `error`), `srt` e `peer`.

**Cliente → servidor**
```json
{"type": "subscribe", "topics": ["channels.status", "alarms", "channel:01J...:meters"]}
```

**Servidor → cliente**

| `type` | Conteúdo | Frequência |
|---|---|---|
| `channel.status` | `channel_id`, `state`, `outputs[].state`, `bitrate_kbps`, `fps` | 1 por segundo por canal |
| `channel.meters` | Níveis de áudio por faixa (dBFS) | 5 por segundo, só para quem assinou o canal |
| `channel.srt_stats` | RTT, perdas, retransmissões por saída ou entrada SRT | 1 por segundo |
| `channel.audio` | `channel_id`, `audio_peak_dbfs[]` (pico por faixa, só para os medidores; não grava nada) | 5 por segundo por canal no ar (tópicos `channels.status` e `channel:<id>`) |
| `alarm.opened` · `alarm.cleared` | O alarme como em `GET /alarms/active` (tópico `alarms`) | Por evento |
| `channel.event` | SCTE, troca de formato, conexão SRT | Por evento |
| `config.changed` | `object_type`, `object_id`, `version`, `updated_by` | Por evento |

O servidor envia `ping` a cada 15 s; sem `pong` em 30 s, a conexão fecha. Ao reconectar, o cliente pede de novo o estado completo por REST.

---

## 7. Limites de requisição

| Escopo | Limite | Onde |
|---|---|---|
| `POST /auth/login` por IP | 10 por minuto | API |
| Login por usuário | 5 falhas em 10 min → bloqueio de 15 min (423) | API |
| Escritas por sessão; toda requisição por token | 300 por minuto (leituras do painel com sessão não contam) | API |
| `/api` por IP | 30 por segundo, rajada de 60; miniaturas do multiview 60 por segundo, rajada de 120 | nginx |
| `POST /channels/{id}/splices` por canal | 10 por minuto | API |
| Upload de slate | 10 MB | nginx e API |
| Conexões WebSocket por usuário | 20 (cada aba usa uma; a 21ª recebe 429) | API |

Acima do limite: **429** com `Retry-After`.

---

## 8. Webhook de notificação (Morfeu → sistema externo)

```http
POST <url configurada>
Content-Type: application/json
X-Morfeu-Signature: sha256=<HMAC-SHA256 do corpo com o segredo do destino>
X-Morfeu-Delivery: <id único da entrega>
```
```json
{
  "event": "alarm.opened",
  "alarm": {"id": "01J...", "code": "ENTRADA_PERDIDA", "severity": "critical",
            "opened_at": "2026-12-06T15:04:05.123Z", "value": null},
  "channel": {"id": "01J...", "name": "Externa 1"},
  "server": "morfeu-01"
}
```
O receptor deve responder 2xx em até 5 s. Caso contrário, há até 3 novas tentativas (10 s, 60 s, 300 s).
