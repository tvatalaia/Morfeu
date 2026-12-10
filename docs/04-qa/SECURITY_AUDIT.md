# Auditoria de segurança — Morfeu (Fase 5)

> **Data:** 2026-12-07 · **Escopo:** API, painel web, worker, pacote `.deb` (nginx, systemd,
> nftables) e dependências · **Base:** `SECURITY_AND_COMPLIANCE.md`, OWASP Top 10 (2021) e
> ASVS 4.0 nível 2 nos itens que se aplicam a um sistema interno de broadcast.
> **Feita por:** revisão do código e testes ativos contra a API em emulação. Não substitui
> um teste de intrusão por terceiros antes de expor qualquer porta à internet.

## 1. Resumo

| Severidade | Achados | Corrigidos | Aceitos (com justificativa) |
|---|---|---|---|
| Alta | 1 | 1 | 0 |
| Média | 2 | 2 | 0 |
| Baixa | 6 | 5 | 1 |
| Informativa | 7 | 2 | 5 |

Nenhum achado permite ler ou mudar o que o perfil não permite: a matriz de permissões
passou rota a rota. Os dois mais sérios estavam numa biblioteca (leitura de JSON) e no
webhook (DNS rebinding).

## 2. Como foi testado

| Ferramenta | O que faz | Resultado |
|---|---|---|
| `scripts/qa/rbac_matrix.py` | Chama todas as rotas da API com cada perfil (Admin, Engenharia, Operador, Somente-leitura, token de integração), sem sessão e sem o cabeçalho CSRF, e confere contra a tabela do `API_SPEC.md` | 413 chamadas; nenhum acesso indevido (seção 4) |
| `scripts/qa/security_probe.py` | 31 verificações ativas: sessão, força bruta, enumeração de usuários, vazamento de segredo (respostas, exportação, preset, eventos, auditoria, log), configuração do worker, caminho com `../`, JSON gigante e aninhado, upload disfarçado, aspas em filtros, SSRF (emulação e produção), WebSocket de outro site, cadeia da auditoria | 31 de 31 depois das correções |
| `scripts/qa/rustsec_check.py` + base RustSec (2026-12-07) | Confere as 330 bibliotecas Rust travadas no `Cargo.lock` | 7 avisos antes, 2 informativos depois (seção 5) |
| `npm audit` | Bibliotecas do painel | 0 vulnerabilidades |
| Testes automatizados de segurança | `auth.rs`, `rbac_and_tokens.rs`, `audit.rs`, `users.rs`, `vault.rs`, `secret.rs`, `packaging.rs` | Todos passando |
| `systemd-analyze security`, `lintian`, `shellcheck`, `nft -c` | Pacote | 1,6 ("OK") na API; sem erros |

## 3. Achados

| # | Sev. | Achado | Situação |
|---|---|---|---|
| S1 | **Alta** | `serde_json` 1.0.154 com RUSTSEC-2026-0650: um JSON muito aninhado estoura a pilha. A API lê JSON de qualquer usuário autenticado (e o login, de qualquer um) | **Corrigido**: 1.0.157. `security_probe`: 100 mil chaves abertas dão 400 e a API segue de pé |
| S2 | Média | Webhook resolvia o nome, conferia o IP e depois deixava o cliente HTTP resolver de novo: um DNS que muda a resposta entre as duas (DNS rebinding) levaria a notificação para dentro do servidor | **Corrigido**: a conexão usa exatamente os endereços conferidos (`resolve_to_addrs`) |
| S3 | Média | `libsqlite3-sys` 0.30.1 (SQLite 3.46) com RUSTSEC-2026-0459: banco e `-wal` montados por terceiros podem devolver memória não inicializada | **Corrigido**: `sqlx` 0.9.1 e `libsqlite3-sys` 0.40 (SQLite 3.54). A exposição já era baixa (só abrimos o nosso banco; o `morfeuctl restaurar` descarta o `-wal`) |
| S4 | Baixa | WebSocket sem conferência de `Origin`. O cookie `SameSite=Strict` já impedia o sequestro entre sites | **Corrigido**: origem diferente do `Host` recebe 403 (`websocket_so_aceita_a_propria_origem`) |
| S5 | Baixa | Webhook para IPv6 literal (`http://[::1]/`) falhava na resolução: bloqueava por acaso, e um destino IPv6 legítimo não funcionaria | **Corrigido**: colchetes tirados antes de resolver; o bloqueio vem da regra |
| S6 | Baixa | Corpo acima de 2 MB devolvia 400 em vez de 413 | **Corrigido** |
| S7 | Baixa | Corpo inválido é rejeitado (422 do leitor de JSON) antes da checagem de permissão em 16 rotas de escrita: quem não tem permissão descobre o formato esperado. Nada é executado nem gravado | **Aceito**: o formato está no `openapi.yaml`, que não é segredo |
| S8 | Baixa | Segredos (passphrase, chave BISS) recebidos de uma saída adicionada a quente não chegavam ao worker, e a saída era recusada | **Corrigido** (funcional, ver `TEST_REPORT.md` D2) |
| S9 | Info | Token de integração com `channel.read` lê também saúde, capacidade, presets, MPTS, slates e histórico/regras de alarme; a tabela do `API_SPEC.md` não dizia | **Documentado** no `API_SPEC.md`: é leitura operacional, sem segredos |
| S10 | Info | `/settings` e `PUT /channels/{id}/input` estavam no `API_SPEC.md` mas não existem (404) | **Documentado** como não implementados |
| S11 | Info | A configuração de cada worker (`/run/morfeu/channels/<id>/config.json`) tem os segredos em claro, 0600 numa pasta 0700, em tmpfs | **Aceito**: o worker precisa deles; some no reinício |
| S12 | Info | O banco é criado com o `umask` do processo; em produção a unidade usa `UMask=0027` (0640) e a pasta `db/` é 0750 | **Aceito** |
| S13 | Info | `chrono` e `paste` sem manutenção (RUSTSEC-2026-0543, RUSTSEC-2024-0436), trazidos pelo GStreamer (`gstreamer`, `gst-plugin-version-helper`), só em tempo de compilação ou macro | **Aceito**; acompanhar as versões novas do gstreamer-rs |
| S14 | Info | Login leva ~3 s no binário de depuração deste ambiente (Argon2id 64 MiB, 3 iterações). No binário de produção fica abaixo de 0,3 s; o limite de 10 logins por minuto por IP segura o custo | **Aceito**; medir no servidor (T1.6) |
| S15 | Baixa | O limite de 5 conexões WebSocket por usuário do `API_SPEC.md` não existia: o teste de carga abriu 20 com o mesmo usuário | **Corrigido** com limite de 20 (cada aba usa uma; uma sala de controle pode usar a mesma conta em várias telas); a 21ª recebe 429 (`websocket_limita_conexoes_por_usuario`) |
| S16 | Info | O limite de 300 requisições por minuto valia também para as leituras do painel e travava o multiview com 5 ou mais canais (miniatura a cada 1 s). Agora conta só escritas e tudo que vem de token; no nginx, `/api` passou de 10 para 30 por segundo por IP e as miniaturas ganharam zona própria (60 por segundo) | **Aceito**: uma sessão autenticada pode fazer muitas leituras; o nginx limita por IP (`limite_de_requisicoes_vale_para_escritas_e_tokens_mas_nao_para_leitura_do_painel`) |

## 4. Matriz de permissões (S7, S9, S10)

`rbac_matrix.py` cria um usuário de cada perfil e um token de integração com `channel.read`
e chama 60 rotas com cada um, sem sessão e sem CSRF (413 chamadas). Resultado:

- **Nenhum acesso indevido**: toda escrita fora do perfil dá 403; toda rota sem sessão dá 401;
  toda escrita com sessão de cookie sem o cabeçalho CSRF dá 403.
- Diferenças com a tabela do `API_SPEC.md`, todas de documentação: leitura operacional pelo
  token de integração (S9), leitura das regras de alarme por todos os perfis e as duas rotas
  não implementadas (S10). A tabela foi corrigida.

## 5. Dependências

| Biblioteca | Aviso | Antes | Depois |
|---|---|---|---|
| `serde_json` | RUSTSEC-2026-0649, -0650 e um aviso sem número | 1.0.154 | **1.0.157** |
| `libsqlite3-sys` (via `sqlx`) | RUSTSEC-2026-0459 | 0.30.1 | **0.40.0** (`sqlx` 0.8 → 0.9.1; três consultas montadas em tempo de execução passaram a declarar `AssertSqlSafe`, conferidas: só juntam trechos fixos, valores por bind) |
| `rsa` (via `sqlx-mysql`, não compilado) | RUSTSEC-2023-0071 | presente no lock | saiu com o `sqlx` 0.9 |
| `chrono`, `paste` | sem manutenção | — | aceitos (S13) |
| Painel (`npm audit`) | — | 0 | 0 |

Para repetir: `git clone https://github.com/rustsec/advisory-db /tmp/advisory-db` e
`scripts/qa/rustsec_check.py /tmp/advisory-db Cargo.lock`. Recomendação: rodar na CI toda
semana (Fase 6).

## 6. OWASP Top 10 (2021) — situação

| Item | Controles | Conferido por |
|---|---|---|
| A01 Controle de acesso | RBAC por rota, objeto protegido só para Engenharia/Admin, último Admin protegido, `If-Match` | `rbac_matrix.py`, `perfis_somente_leitura_e_operador`, `canal_protegido_so_engenharia_para` |
| A02 Criptografia | AES-256-GCM com AAD por canal para segredos; Argon2id; TLS 1.2/1.3 sem cifras fracas; HSTS | `vault.rs` (5 testes), `parametros_de_producao_sao_os_documentados`, `packaging.rs` |
| A03 Injeção | SQL só com bind; GStreamer montado por elementos, sem linha de comando; `snmptrap` sem shell e sem segredo na linha de comando; CSV com fórmulas neutralizadas | revisão do código; `csv_escapa_aspas_virgulas_e_formulas`; `security_probe` (aspas no filtro) |
| A04 Projeto inseguro | Processos isolados por canal; limites de capacidade; confirmação por nome para tirar do ar | `TEST_REPORT.md` |
| A05 Configuração | Cabeçalhos de segurança, `server_tokens off`, unidade systemd endurecida, firewall do pacote | `packaging.rs`, `DEMO_LOTE_E` |
| A06 Componentes vulneráveis | RustSec e npm | seção 5 |
| A07 Autenticação | Bloqueio 5/10 min, limite por IP, mesma resposta para usuário inexistente, sessão 12 h/7 d, troca no 1º acesso | `auth.rs` (12 testes), `security_probe` |
| A08 Integridade | Auditoria encadeada por hash e imutável; pacote assinado pelo apt local | `audit.rs` |
| A09 Registro | Auditoria de toda escrita com IP real (o nginx passou a mandar `X-Real-IP` no Lote E), logs sem segredos | `security_probe` (log), `acoes_sao_registradas_com_ator_e_ip` |
| A10 SSRF | Webhook: só http/https, sem redirecionamento, sem loopback/link-local/multicast em produção, endereço fixado (S2) | `ssrf_bloqueia_locais`, `security_probe` (8 destinos) |

## 7. Recomendações para a Fase 6

1. ~~Rodar `rbac_matrix.py`, `security_probe.py` e a conferência RustSec na CI.~~ **Feito na
   Fase 6:** `.github/workflows/seguranca.yml`, toda segunda e em PR que mexa nos scripts.
   Os desvios aceitos (S7, S9, S10, S13) estão anotados nos scripts; a CI falha só com
   problema novo.
2. Teste de intrusão externo antes de abrir o SRT listener para a internet.
3. Rotação da chave mestra (re-cifrar os segredos) como comando do `morfeuctl`.
4. Revisar a lista de redes do `nftables.nft` com a TI antes de aplicar.

## 8. Fase 6 — o que mudou na superfície de ataque

| Mudança | Avaliação |
|---|---|
| `GET /setup` mostra o hardware (modelo das placas, memória da GPU, versão do driver) sem login | Só enquanto o assistente não foi concluído; depois, só `completed`. Nesse intervalo o servidor ainda não tem usuários, e o nginx atende só a rede de gestão (`admin_v4`). Aceito |
| `GET/PATCH /system/network` | Leitura: Engenharia e Administrador; escrita: só Administrador, com CSRF, auditada (`system.network.update`) e sem deixar o servidor sem interface de gestão. Na matriz de permissões (406 verificações, sem desvio) |
| `POST /channels/validate` chamado enquanto se digita | Conta no limite de 300 escritas por minuto do usuário; o editor espera 400 ms sem digitação antes de chamar. Com `channel_id`, exige `channel.write` e o canal existir |

