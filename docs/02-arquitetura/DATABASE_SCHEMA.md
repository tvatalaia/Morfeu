# DATABASE_SCHEMA — Morfeu

> **Status:** Rascunho v0.1 — aguardando aprovação (Gate da Fase 2)
> Banco: **SQLite 3 em modo WAL** (ADR-003), acessado pela `morfeu-api` via `sqlx`. Os workers **não** acessam o banco.

---

## 1. Convenções

| Item | Regra |
|---|---|
| Chave primária | `id TEXT` com UUID v7 (ordenável pelo tempo) |
| Datas e horas | `TEXT` em ISO-8601 UTC com milissegundos (`2026-12-06T15:04:05.123Z`) |
| Booleanos | `INTEGER` 0/1 com `CHECK (col IN (0,1))` |
| Enumerações | `TEXT` com `CHECK (col IN (...))` |
| Configuração aninhada | `TEXT` com JSON validado pela aplicação contra um esquema versionado (`config_schema_version`) |
| Exclusão | **Lógica** (`deleted_at`) nas entidades de configuração; **física** nos registros de série temporal, segundo a política de retenção |
| Concorrência otimista | Coluna `version INTEGER` incrementada a cada atualização; a API exige `If-Match` (US-10.2) |
| Chaves estrangeiras | `PRAGMA foreign_keys = ON` em toda conexão |
| Migrations | Arquivos numerados em `crates/morfeu-api/migrations/`, aplicados na inicialização; nunca editados depois de publicados |

**PRAGMAs na abertura:** `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`.

---

## 2. Diagrama entidade-relacionamento

```mermaid
erDiagram
    USER ||--o{ SESSION : "abre"
    USER ||--o{ API_TOKEN : "cria"
    USER ||--o{ AUDIT_LOG : "executa"
    API_TOKEN ||--o{ AUDIT_LOG : "executa"

    CHANNEL ||--o| CHANNEL_INPUT : "tem"
    CHANNEL ||--o{ CHANNEL_OUTPUT : "tem"
    CHANNEL ||--o{ NETWORK_BINDING : "reserva"
    CHANNEL_INPUT ||--o| NETWORK_BINDING : "usa"
    CHANNEL_OUTPUT ||--o| NETWORK_BINDING : "usa"
    CHANNEL_INPUT }o--o| SDI_PORT : "captura de"
    CHANNEL_OUTPUT }o--o| SDI_PORT : "entrega em"
    CHANNEL }o--o| SLATE : "usa"
    CHANNEL }o--o| PRESET : "criado a partir de"
    CHANNEL ||--o{ SECRET : "possui"
    CHANNEL_OUTPUT ||--o{ SECRET : "possui"
    CHANNEL_INPUT ||--o{ SECRET : "possui"

    MPTS_MUX ||--o{ MPTS_MEMBER : "agrupa"
    CHANNEL ||--o{ MPTS_MEMBER : "participa"
    MPTS_MUX ||--o{ CHANNEL_OUTPUT : "envia por"

    CHANNEL ||--o{ ALARM_EVENT : "gera"
    ALARM_DEFINITION ||--o{ ALARM_EVENT : "classifica"
    ALARM_EVENT ||--o{ NOTIFICATION_OUTBOX : "dispara"
    NOTIFICATION_TARGET ||--o{ NOTIFICATION_OUTBOX : "recebe"
    CHANNEL ||--o{ CHANNEL_EVENT : "registra"
    CHANNEL ||--o{ METRIC_MINUTE : "mede"

    USER {
        text id PK
        text username UK
        text display_name
        text email
        text role
        text password_hash
        int must_change_password
        int failed_logins
        text locked_until
        text created_at
        text deleted_at
    }
    CHANNEL {
        text id PK
        text name UK
        text type
        text desired_state
        int protected
        int autostart
        text config
        int config_schema_version
        int version
        text deleted_at
    }
    CHANNEL_OUTPUT {
        text id PK
        text channel_id FK
        text mpts_mux_id FK
        text kind
        text config
        int enabled
    }
    NETWORK_BINDING {
        text id PK
        text owner_kind
        text owner_id
        text proto
        text bind_addr
        int port
        text dest_addr
    }
    AUDIT_LOG {
        int seq PK
        text at
        text actor_type
        text actor_id
        text action
        text object_type
        text object_id
        text before
        text after
        text prev_hash
        text hash
    }
```

---

## 3. Tabelas

### 3.1 Usuários e acesso

#### `user`
| Coluna | Tipo | Regras |
|---|---|---|
| `id` | TEXT | PK |
| `username` | TEXT | NOT NULL; único entre ativos (índice parcial) |
| `display_name` | TEXT | NOT NULL |
| `email` | TEXT | NULL (opcional; dado pessoal — ver `SECURITY_AND_COMPLIANCE.md`) |
| `role` | TEXT | `CHECK (role IN ('admin','engineering','operator','viewer'))` |
| `password_hash` | TEXT | Argon2id no formato PHC |
| `must_change_password` | INTEGER | 0/1, padrão 1 |
| `failed_logins` | INTEGER | padrão 0 |
| `first_failed_at` | TEXT | Início da janela de 10 min das falhas |
| `locked_until` | TEXT | NULL |
| `last_login_at` | TEXT | NULL |
| `version` | INTEGER | Concorrência otimista (`If-Match`) |
| `created_at`, `updated_at` | TEXT | NOT NULL |
| `deleted_at` | TEXT | NULL |

Índices: `UNIQUE (username) WHERE deleted_at IS NULL`.

#### `session`
| Coluna | Tipo | Regras |
|---|---|---|
| `id` | TEXT | PK — **hash SHA-256** do token do cookie (o token em si nunca é gravado) |
| `user_id` | TEXT | FK → `user.id` ON DELETE CASCADE |
| `csrf_token` | TEXT | Token CSRF da sessão |
| `created_at`, `last_seen_at`, `expires_at` | TEXT | NOT NULL |
| `ip`, `user_agent` | TEXT | Para auditoria |

Índices: `(user_id)`, `(expires_at)`.

#### `api_token`
| Coluna | Tipo | Regras |
|---|---|---|
| `id` | TEXT | PK |
| `name` | TEXT | NOT NULL (ex.: "Íris produção") |
| `prefix` | TEXT | Primeiros 8 caracteres, exibidos na lista; único |
| `secret_hash` | TEXT | SHA-256 do segredo |
| `role` | TEXT | Mesmo domínio de `user.role`, mais `'integration'` |
| `permissions` | TEXT | JSON com as permissões explícitas (perfil `integration`) |
| `created_by` | TEXT | FK → `user.id` |
| `expires_at`, `last_used_at`, `revoked_at` | TEXT | NULL |
| `created_at` | TEXT | NOT NULL |

Índices: `UNIQUE (prefix)`.

### 3.2 Hardware e rede

#### `sdi_port`
Preenchida pela detecção de hardware a cada inicialização.

| Coluna | Tipo | Regras |
|---|---|---|
| `id` | TEXT | PK — ex.: `decklink:0:2` (placa:porta) |
| `device_index`, `port_index` | INTEGER | NOT NULL |
| `model` | TEXT | Ex.: "DeckLink 8K Pro" |
| `direction` | TEXT | `CHECK (direction IN ('input','output','unset'))` — definida pelo uso |
| `present` | INTEGER | 0/1 — 0 quando a placa sumiu (alarme `HARDWARE_AUSENTE`) |
| `last_seen_at` | TEXT | NOT NULL |

#### `network_interface`
| Coluna | Tipo | Regras |
|---|---|---|
| `name` | TEXT | PK (ex.: `enp65s0f0`) |
| `role` | TEXT | `CHECK (role IN ('management','media','unused'))` |
| `updated_at` | TEXT | NOT NULL |

Regra de aplicação: sempre pelo menos uma interface `management` (US-1.2).

> **Fase 6 (migration 0007):** criada como desenhada. Interface sem linha = `unused`. Enquanto a tabela está vazia (servidor recém-instalado), qualquer interface vale nas saídas; depois do primeiro papel definido, entradas e saídas UDP/RTP só em `media`.

#### `network_binding` → implementada como `resource_claim` (migration 0002)

> **Como ficou no M5:** a tabela se chama `resource_claim (channel_id, field, key, active)` e cobre também as portas SDI. A `key` é exata (`sdi:decklink:0:1`, `listen:*:9001`, `mcast:239.1.1.1:5000`) com índice único entre as ativas. As regras de **sobreposição** ("todos os IPs" × IP específico, SRT × UDP na mesma porta) ficam em `morfeu-core::conflicts`, que roda antes e devolve a mensagem com o canal dono; o índice é a rede de segurança.

Desenho original (referência):

Tabela central para **impedir conflitos** de porta e destino (US-2.3, US-3.1).

| Coluna | Tipo | Regras |
|---|---|---|
| `id` | TEXT | PK |
| `channel_id` | TEXT | FK → `channel.id` ON DELETE CASCADE |
| `owner_kind` | TEXT | `CHECK (owner_kind IN ('input','output'))` |
| `owner_id` | TEXT | ID da entrada ou saída |
| `proto` | TEXT | `CHECK (proto IN ('srt','udp','rtp'))` |
| `mode` | TEXT | `CHECK (mode IN ('listen','send','receive'))` |
| `bind_addr` | TEXT | Endereço local (`0.0.0.0` ou IP da interface) |
| `port` | INTEGER | `CHECK (port BETWEEN 1024 AND 65535)` |
| `dest_addr` | TEXT | Para envio (unicast ou multicast) |
| `is_multicast` | INTEGER | 0/1, calculado pela aplicação (faixa 224.0.0.0/4) |
| `active` | INTEGER | 0/1 — 0 quando o dono foi excluído logicamente |

Índices de unicidade:
- `UNIQUE (proto, port) WHERE mode = 'listen' AND active = 1` — duas escutas na mesma porta são proibidas.
- `UNIQUE (dest_addr, port) WHERE mode = 'send' AND active = 1 AND is_multicast = 1` — dois canais no mesmo grupo multicast e porta são proibidos.
- Recepção multicast **não** é exclusiva: dois decoders podem receber o mesmo grupo. Recepção unicast ocupa a porta local e é registrada como `listen`.
- SRT roda sobre UDP: uma escuta SRT e uma recepção UDP unicast na mesma porta também conflitam (regra em `morfeu-core::conflicts`).

### 3.3 Canais

#### `channel`
| Coluna | Tipo | Regras |
|---|---|---|
| `id` | TEXT | PK |
| `name` | TEXT | NOT NULL; único entre ativos |
| `type` | TEXT | `CHECK (type IN ('encoder','decoder','transcoder'))` |
| `desired_state` | TEXT | `CHECK (desired_state IN ('stopped','running'))` — estado pedido; o estado real fica em memória |
| `protected` | INTEGER | 0/1 (US-10.2) |
| `autostart` | INTEGER | 0/1 (US-10.3) |
| `slate_id` | TEXT | FK → `slate.id` NULL |
| `preset_id` | TEXT | FK → `preset.id` NULL (só referência de origem) |
| `config` | TEXT | JSON: vídeo, áudio, TS, SCTE, CC, comportamento de perda de entrada |
| `config_schema_version` | INTEGER | NOT NULL |
| `version` | INTEGER | NOT NULL, padrão 1 |
| `created_by`, `updated_by` | TEXT | FK → `user.id` |
| `created_at`, `updated_at` | TEXT | NOT NULL |
| `deleted_at` | TEXT | NULL |

Índices: `UNIQUE (name) WHERE deleted_at IS NULL`; `(desired_state, autostart) WHERE deleted_at IS NULL` (usado no boot, US-10.3).

Exemplo de `config` (encoder):
```json
{
  "video": {"codec": "h264", "encoder": "auto", "profile": "high", "level": "4.0",
            "width": 1920, "height": 1080, "scan": "interlaced", "fps": "30000/1001",
            "rate_control": "cbr", "bitrate_kbps": 12000, "gop_frames": 30,
            "b_frames": 0, "latency_mode": "low"},
  "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 192, "lang": "por", "pid": 258}],
  "ts": {"tsid": 1, "onid": 1, "service_id": 1, "service_name": "TV Atalaia",
         "provider": "Sistema Atalaia", "pmt_pid": 256, "pcr_pid": 257,
         "video_pid": 257, "scte35_pid": 500, "mux_rate_kbps": 14000},
  "scte": {"from_scte104": true, "auto_return": true, "manual": true},
  "captions": {"passthrough_608_708": true, "webvtt": true, "absence_alarm_s": 30},
  "input_loss": {"freeze_ms": 2000, "then": "slate"}
}
```

#### `channel_input` → coluna `channel.input` (JSON) na migration 0002

> **Como ficou no M5:** a entrada é um JSON na própria linha do canal; a exclusividade da porta SDI é garantida pela `resource_claim`. Outras colunas novas em `channel`: `applied` (JSON da última especificação que entrou no ar, usado no rollback do `apply`).

| Coluna | Tipo | Regras |
|---|---|---|
| `id` | TEXT | PK |
| `channel_id` | TEXT | FK → `channel.id` ON DELETE CASCADE; **UNIQUE** (uma entrada por canal) |
| `kind` | TEXT | `CHECK (kind IN ('sdi','srt','udp','rtp'))` |
| `sdi_port_id` | TEXT | FK → `sdi_port.id`, obrigatório se `kind='sdi'` |
| `config` | TEXT | JSON (ex.: modo SRT, latência, Stream ID, filtro de IPs, serviço a decodificar) |
| `secret_id` | TEXT | FK → `secret.id` NULL (passphrase SRT, chave BISS de decifração) |

Índice: `UNIQUE (sdi_port_id) WHERE sdi_port_id IS NOT NULL` — uma porta SDI atende um só canal (US-2.1). Como a exclusão do canal é lógica, a aplicação libera a porta (`sdi_port_id = NULL`) na exclusão.

#### `channel_output`
| Coluna | Tipo | Regras |
|---|---|---|
| `id` | TEXT | PK |
| `channel_id` | TEXT | FK → `channel.id` ON DELETE CASCADE; NULL se a saída pertence a um MPTS |
| `mpts_mux_id` | TEXT | FK → `mpts_mux.id` NULL |
| `kind` | TEXT | `CHECK (kind IN ('srt','udp','rtp','hls','sdi'))` |
| `name` | TEXT | NOT NULL |
| `sdi_port_id` | TEXT | FK → `sdi_port.id`, obrigatório se `kind='sdi'` |
| `config` | TEXT | JSON (destino, modo SRT, latência, perfis HLS, BISS ligado e PIDs) |
| `secret_ids` | TEXT | JSON com lista de IDs de `secret` |
| `enabled` | INTEGER | 0/1 |
| `position` | INTEGER | Ordem de exibição |
| `created_at`, `updated_at` | TEXT | NOT NULL |

Restrições: `CHECK ((channel_id IS NULL) <> (mpts_mux_id IS NULL))` (pertence a um canal **ou** a um MPTS); máximo de 6 saídas por canal validado na aplicação (US-2.3); `UNIQUE (sdi_port_id) WHERE sdi_port_id IS NOT NULL`.

#### `mpts_mux` e `mpts_member` (US-2.5)
| `mpts_mux` | Tipo | Regras |
|---|---|---|
| `id` | TEXT | PK |
| `name` | TEXT | Único entre ativos |
| `tsid`, `onid` | INTEGER | NOT NULL |
| `mux_rate_kbps` | INTEGER | NOT NULL |
| `version` | INTEGER | Concorrência otimista |
| `deleted_at` | TEXT | NULL |

| `mpts_member` | Tipo | Regras |
|---|---|---|
| `mpts_mux_id` | TEXT | FK, PK composta |
| `channel_id` | TEXT | FK, PK composta; `UNIQUE (channel_id)` — um canal em no máximo um MPTS |
| `pid_offset` | INTEGER | Remapeamento automático de PIDs |

> **Como ficou no M14 (migration 0005):** `mpts_mux` ganhou `output` (JSON do destino UDP), `desired_state` (`running`/`stopped`, para voltar ao ar depois de reiniciar) e `created_by`/`created_at`/`updated_at`; o nome é único entre os ativos. `mpts_member` ganhou `position` (ordem dos serviços), `service_id` (pode diferir do canal, pelo remapeamento), `port` (`UNIQUE`; `127.0.0.1:<porta>`, de 47000 em diante, onde o canal entrega o TS) e `output_id` (a saída UDP interna criada no canal). Excluir o MPTS apaga os membros (`ON DELETE CASCADE`) e as saídas internas. As saídas de MPTS não ficam em `output.mpts_mux_id`: o MPTS é um processo próprio (`morfeu-worker mpts`), alimentado pelas saídas internas dos canais.

#### `preset`
| Coluna | Tipo | Regras |
|---|---|---|
| `id` | TEXT | PK |
| `name` | TEXT | Único entre ativos |
| `channel_type` | TEXT | Mesmo domínio de `channel.type` |
| `is_template` | INTEGER | 0/1 — sem destinos específicos (US-10.1) |
| `body` | TEXT | JSON com `config` e saídas, **sem segredos** |
| `config_schema_version` | INTEGER | NOT NULL |
| `created_by`, `created_at`, `updated_at`, `deleted_at` | TEXT | — |

> **Como ficou no M14 (migration 0005):** mais `version` (concorrência otimista); nome único entre os ativos. Os modelos (`is_template = 1`) vêm semeados e não se alteram nem se excluem (409 `IN_USE`).

#### `slate`
| Coluna | Tipo | Regras |
|---|---|---|
| `id` | TEXT | PK |
| `name` | TEXT | NOT NULL |
| `image_path`, `audio_path` | TEXT | Caminho em `/var/lib/morfeu/slates/` |
| `image_sha256` | TEXT | Integridade |
| `created_at`, `deleted_at` | TEXT | — |

#### `secret`
Guarda chaves BISS e passphrases SRT **cifradas** (ver `SECURITY_AND_COMPLIANCE.md` §4).

> **Como ficou no M5:** chave única `(channel_id, field)`, com `field` estável (`input.srt.passphrase`, `output:<id>.biss.key`). A cifra usa `channel_id|field` como dado associado (AAD): copiada para outro canal, não abre.

| Coluna | Tipo | Regras |
|---|---|---|
| `id` | TEXT | PK |
| `kind` | TEXT | `CHECK (kind IN ('srt_passphrase','biss1_key','bisse_key','webhook_secret','snmp_v3'))` |
| `ciphertext` | BLOB | AES-256-GCM |
| `nonce` | BLOB | 12 bytes, único por cifragem |
| `key_version` | INTEGER | Versão da chave mestra (permite rotação) |
| `last4` | TEXT | Últimos 4 caracteres, para exibir mascarado (US-8.1) |
| `created_at`, `updated_at` | TEXT | — |

### 3.4 Alarmes, eventos e notificações

#### `alarm_definition`
Semeada pela migration com os tipos do produto; o usuário só altera limites e severidade (US-9.2).

| Coluna | Tipo | Regras |
|---|---|---|
| `code` | TEXT | PK (ex.: `ENTRADA_PERDIDA`, `SRT_PERDA_ALTA`, `CC_AUSENTE`) |
| `severity` | TEXT | `CHECK (severity IN ('critical','major','minor','warning','info'))` |
| `threshold` | REAL | NULL quando não se aplica |
| `persistence_ms` | INTEGER | Tempo mínimo para abrir |
| `clear_persistence_ms` | INTEGER | Histerese para fechar |
| `enabled` | INTEGER | 0/1 |

> **Como ficou no M12 (migration 0004):** mais `scope` (`channel`/`system`), `description` e `updated_at`/`updated_by`; cerca de 25 tipos semeados. Em `ALARME_INTERMITENTE`, `threshold` é o número de aberturas, `persistence_ms` a janela e `clear_persistence_ms` a calma para fechar.

> **Fase 5 (migration 0006):** dois tipos novos, ambos `major` e por canal: `AUDIO_SILENCIO` (faixa abaixo de −60 dBFS com a entrada presente; abre em 10 s, fecha em 2 s) e `SAIDA_FALHOU` (uma saída parou com erro e o canal seguiu no ar; `output_id` diz qual; fecha quando a nova tentativa, a cada 30 s, dá certo). Nenhuma coluna mudou.

#### `alarm_event`
| Coluna | Tipo | Regras |
|---|---|---|
| `id` | TEXT | PK |
| `code` | TEXT | FK → `alarm_definition.code` |
| `channel_id` | TEXT | FK → `channel.id` NULL (NULL = alarme do sistema) |
| `output_id` | TEXT | NULL |
| `severity` | TEXT | Copiada no momento da abertura |
| `opened_at` | TEXT | NOT NULL |
| `cleared_at` | TEXT | NULL enquanto ativo |
| `value` | REAL | Valor que disparou |
| `detail` | TEXT | JSON |
| `acked_by`, `acked_at` | TEXT | NULL |

Índices: `(channel_id, opened_at DESC)`; `(cleared_at) WHERE cleared_at IS NULL` (alarmes ativos); `UNIQUE (code, channel_id, output_id) WHERE cleared_at IS NULL` (um alarme ativo por tipo e objeto).

> **Como ficou no M12:** o índice único usa `IFNULL(channel_id, '')` e `IFNULL(output_id, '')` (no SQLite, NULLs não colidem); há também `(opened_at DESC)` para o histórico. Os alarmes abertos sobrevivem a um reinício da API: ela os relê e dá 20 s para o worker confirmar antes de fechá-los.

#### `channel_event`
Log de eventos operacionais (SCTE, troca de formato, conexões SRT, reinícios).

> **Como ficou no M6 (migration 0003):** `id` autoincremento é também o cursor da paginação; índices `(channel_id, id DESC)` e `(channel_id, type, id DESC)`. Até o M12, os alarmes do worker são registrados aqui (`alarm_raised`/`alarm_cleared`) e os abertos ficam em memória, no estado ao vivo; o `alarm_event` com reconhecimento chega no M12. Recusas repetidas do mesmo caller viram 1 registro a cada 10 s.

| Coluna | Tipo | Regras |
|---|---|---|
| `id` | INTEGER | PK autoincremento |
| `channel_id` | TEXT | FK |
| `at` | TEXT | NOT NULL |
| `type` | TEXT | Ex.: `scte35_out`, `scte35_in`, `input_format_changed`, `srt_peer_connected` |
| `data` | TEXT | JSON |

Índice: `(channel_id, at DESC)`.

#### `notification_target`
| Coluna | Tipo | Regras |
|---|---|---|
| `id` | TEXT | PK |
| `kind` | TEXT | `CHECK (kind IN ('snmp_v2c','snmp_v3','webhook'))` |
| `name` | TEXT | NOT NULL |
| `config` | TEXT | JSON (host, porta, community ou usuário v3, URL) |
| `secret_id` | TEXT | FK → `secret.id` (community, credenciais v3, segredo de assinatura do webhook) |
| `min_severity` | TEXT | Severidade mínima enviada |
| `enabled` | INTEGER | 0/1 |

> **Como ficou no M12:** o segredo fica cifrado (AES-256-GCM, chave mestra) nas colunas próprias `secret_ciphertext`, `secret_nonce` e `secret_last4`, porque a tabela `secret` é ligada a canais; mais `version`, `created_at`/`updated_at` e nome único.

#### `notification_outbox`
| Coluna | Tipo | Regras |
|---|---|---|
| `id` | INTEGER | PK autoincremento |
| `target_id` | TEXT | FK |
| `alarm_event_id` | TEXT | FK |
| `transition` | TEXT | `CHECK (transition IN ('open','clear'))` |
| `payload` | TEXT | JSON |
| `attempts` | INTEGER | padrão 0, máximo 4 (1 + 3 novas tentativas) |
| `next_attempt_at` | TEXT | NOT NULL |
| `sent_at`, `last_error` | TEXT | NULL |

Índice: `(next_attempt_at) WHERE sent_at IS NULL`.

> **Como ficou no M12:** mais `delivery_id` (único; vai no cabeçalho `X-Morfeu-Delivery` e no trap), `gave_up_at` (desistiu após 4 tentativas e abriu `NOTIFICACAO_FALHOU`) e `created_at`; `transition` aceita também `test`; o índice de pendentes exclui as desistidas.

### 3.5 Métricas

#### `metric_minute`
| Coluna | Tipo | Regras |
|---|---|---|
| `scope` | TEXT | `'system'` ou ID do canal |
| `metric` | TEXT | Ex.: `out_bitrate_kbps`, `gpu_enc_pct`, `srt_loss_pct` |
| `minute` | TEXT | Início do minuto (UTC) |
| `avg`, `min`, `max` | REAL | Agregados do minuto |

PK: `(scope, metric, minute)`. Tabela `WITHOUT ROWID`. Índice `(minute)` para a retenção. Métricas do sistema: `cpu_pct`, `load_1m`, `mem_pct`, `disk_pct`, `temp_c`, `gpu_util_pct`, `gpu_enc_pct`, `gpu_mem_pct`, `net_rx_mbps`, `net_tx_mbps` (soma das interfaces); por canal: `input_present`, `input_bitrate_kbps`, `fps`, `cc_errors`, `dropped_frames`, `input_srt_rtt_ms`, `input_srt_loss_pct`, `out_bitrate_kbps`.

### 3.6 Auditoria

#### `audit_log`
Registro **somente de inclusão**, com encadeamento de hash para detectar alteração (US-11.2).

| Coluna | Tipo | Regras |
|---|---|---|
| `seq` | INTEGER | PK autoincremento |
| `at` | TEXT | NOT NULL |
| `actor_type` | TEXT | `CHECK (actor_type IN ('user','token','system','anonymous'))` — `anonymous` = tentativa de login sem autenticação |
| `actor_id` | TEXT | NULL para `system` |
| `actor_name` | TEXT | Cópia do nome no momento da ação |
| `ip` | TEXT | NULL |
| `action` | TEXT | Ex.: `channel.start`, `channel.update`, `secret.reveal`, `auth.login_failed` |
| `object_type`, `object_id` | TEXT | — |
| `before`, `after` | TEXT | JSON, **segredos mascarados** |
| `prev_hash` | TEXT | Hash da linha anterior |
| `hash` | TEXT | SHA-256 de (`prev_hash` + campos desta linha) |

Proteção: trigger `BEFORE UPDATE` que sempre aborta, e trigger `BEFORE DELETE` que aborta a menos que a tabela de controle `audit_retention_guard` (uma linha, coluna `allowed`) esteja liberada. Só a tarefa de retenção libera a trava, dentro da mesma transação da remoção, e registra a remoção como um novo evento de auditoria. A verificação periódica da cadeia de hashes detecta qualquer alteração feita fora da aplicação.

Índices: `(at)`, `(actor_id, at)`, `(object_type, object_id, at)`.

### 3.7 Configurações gerais

#### `setting`
| Coluna | Tipo | Regras |
|---|---|---|
| `key` | TEXT | PK (ex.: `setup.completed`, `password.min_length`, `retention.audit_days`) |
| `value` | TEXT | JSON |
| `updated_at`, `updated_by` | TEXT | — |

---

## 4. Política de retenção

Executada por uma tarefa da API a cada hora.

| Dado | Retenção padrão | Tipo de remoção |
|---|---|---|
| `metric_minute` | 7 dias (o painel mostra 24 h) | Física |
| `channel_event` | 90 dias | Física |
| `alarm_event` (fechados) | 1 ano | Física |
| `notification_outbox` (enviadas ou desistidas) | 30 dias | Física |
| `audit_log` | 1 ano | Física, com registro da remoção (US-11.2) |
| `session` expiradas | Imediato | Física |
| `channel`, `preset`, `mpts_mux`, `slate` excluídos | 30 dias após `deleted_at` | Física, com os filhos em cascata |
| `user` excluído | 30 dias após `deleted_at`, depois anonimizado (nome e e-mail apagados; o ID permanece por causa da auditoria) | Anonimização (LGPD) |

Todos os prazos ficam em `setting` e podem ser ajustados pelo Admin.

---

## 5. Backup e restauração

- **Backup diário** com a API online, pelo comando `VACUUM INTO`, que gera uma cópia consistente sem parar o sistema. Mantém 14 cópias.
- A cópia de backup **não contém a chave mestra**. Guardar a chave separadamente (procedimento no `RUNBOOK.md`, Fase 6).
- Restauração: parar a API, substituir o arquivo, iniciar a API. Os workers no ar não são afetados.

> **Como ficou no M15:** o `morfeu-backup.timer` roda `morfeuctl backup` todo dia às 03:17 (± 10 min): `VACUUM INTO`, `PRAGMA integrity_check` na cópia, `gzip` e arquivo 0600 em `/var/lib/morfeu/backup/`. `MORFEU_BACKUP_KEEP` (14) define quantas ficam; `MORFEU_BACKUP_COPY_DIR` manda uma segunda cópia para uma pasta de rede já montada (se ela não estiver disponível, o timer aparece com erro, mas a cópia local fica feita). `morfeuctl restaurar <arquivo>` confere a integridade e se é um banco do Morfeu, guarda o banco atual ao lado (`.antes-restauracao-<data>`), para a API, troca o arquivo e sobe a API de novo. Testado por `scripts/test-backup-restore.sh` (também na CI).

---

## 6. Evolução prevista

| Release | Mudança |
|---|---|
| 2 (redundância N+1) | Migração para PostgreSQL compartilhado entre os nós, ou replicação da configuração; os tipos e colunas acima já são compatíveis com PostgreSQL |
| 2 (legenda ISDB-Tb) | Novos campos em `channel.config.captions`, sem mudança de tabela |
