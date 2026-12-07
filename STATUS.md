# STATUS — Morfeu

> Fonte única da verdade do projeto. Em um novo contexto, leia este arquivo e a pasta `/docs` antes de qualquer ação.

**Última atualização:** 2026-12-06 (Fase 4 — Lote B completo em emulação)
**Fase atual:** 4 — Desenvolvimento · **Lote A** (marco M1, prova de conceito)
**Situação:** Lote A: 💻 T1.1–T1.5 concluídas · ⏸️ T1.6–T1.10 aguardando o servidor. **Lote B completo em emulação** (M2 a M5); ⏸️ **aguardando a validação do Lote B** com a demonstração em `docs/04-qa/DEMO_LOTE_B.md`. T4.9, T4.10 e T5.14 aguardam o servidor.

---

## Decisões já tomadas (pelo usuário)

| Data | Decisão |
|---|---|
| 2026-12-06 | Usos do MVP: contribuição, distribuição IP/TS, OTT/ABR, decoder/IRD, e entrada e saída SRT |
| 2026-12-06 | Hardware: servidor Linux x86 + Blackmagic DeckLink + GPU NVIDIA (NVENC) |
| 2026-12-06 | Escala do MVP: até 4 canais HD por servidor |
| 2026-12-06 | Recursos no MVP: SCTE-35, closed caption, criptografia BISS/AES, monitoramento e alarmes |
| 2026-12-06 | Referências: Ericsson AVP 4000 e Ateme Kyrion CM5000e |
| 2026-12-06 | Nome do sistema: **Morfeu** (substitui o nome provisório anterior) |
| 2026-12-06 | **Fase 3 aprovada**: plano de 142 tarefas em 5 lotes, padrões de código e commits, setup do repositório |
| 2026-12-06 | **Fase 2 aprovada**: GStreamer + Rust + SQLite + systemd (ADR-001 a 004); risco do 1080i no NVENC aceito para verificação na PoC (ADR-005) |
| 2026-12-06 | **Fase 1 aprovada** com as recomendações: anti-escopo mantido, ordem de adoção em 5 etapas, hardware de referência, premissas no lugar das perguntas da Engenharia (PRD §10) |

## Pendências

- [ ] **Servidor de referência** com DeckLink e GPU para as tarefas T1.6 a T1.10 (fecham o Lote A)
- [ ] Criar o repositório privado `tvatalaia/Morfeu` no GitHub e avisar; o histórico Git local está pronto para envio
- [ ] Aprovar o ADR-006 (parâmetros fixos do mux TS), nascido da PoC — **já aplicado provisoriamente** na validação da taxa do TS (T2.5)

## Lote A — prova de conceito (M1)

| Tarefa | Situação | Resultado (detalhes em `docs/04-qa/POC_REPORT.md`) |
|---|---|---|
| T1.1 Verificador TR 101 290 | ✅ | `scripts/tr101290.py`, conferido contra o TSDuck |
| T1.2 TS CBR 10 min | ✅ | 0 erros P1/P2, 5,000 Mbit/s, PCR sem jitter > 1 ms |
| T1.3 Troca para slate | ✅ | 392 ms com espera de 300 ms, 0 erros |
| T1.4 Latência SRT | ✅ | 135 ms com SRT a 120 ms; AES-256 sem custo |
| T1.5 BISS-1 | ✅ | TSDuck decifra para o original byte a byte |
| T1.6 a T1.10 | ⏸️ | Aguardam o servidor |

Achados: A1 (crash do `mpegtsmux` com PCR curto → ADR-006), A2 (x264 em 4:4:4), A3 (TS para durante a espera do slate), A4 (marcação BISS de pacotes curtos), A5 (enchimento no PID de vídeo), A6 (`timeoverlay` ausente).

## Marco M2 — Domínio (Lote B)

| Tarefa | Situação | Onde |
|---|---|---|
| T2.1 Tipos de configuração do canal | ✅ | `morfeu-proto::config` |
| T2.2 Entradas, saídas e segredo mascarado | ✅ | `morfeu-proto::{io, secret}` |
| T2.3 Mensagens IPC e enquadramento por linha | ✅ | `morfeu-proto::ipc` |
| T2.4 Validação de faixas com erro por campo | ✅ | `morfeu-core::validation` |
| T2.5 PIDs e taxa do TS (folga de 10%, ADR-006) | ✅ | `morfeu-core::validation` |
| T2.6 Validação de áudio | ✅ | `morfeu-core::validation` |
| T2.7 Conflitos de rede e de porta SDI | ✅ | `morfeu-core::conflicts` |
| T2.8 Estimador de capacidade (custos provisórios) | ✅ | `morfeu-core::capacity` |
| T2.9 Máquina de estados e watchdog | ✅ | `morfeu-core::state` |

Testes: 25 no `morfeu-proto` e 85 no `morfeu-core` (51 de validação, 12 de conflitos, 9 de capacidade, 13 de estados).

Decisões tomadas na implementação:
- Recepção multicast é compartilhável; SRT e UDP unicast na mesma porta conflitam (doc do banco atualizado).
- Novo campo `scte.manual` para aceitar breaks manuais e pela API (OpenAPI atualizado).
- Pass-through de áudio entra no cálculo do mux como 640 kbit/s (pior caso AC-3 5.1).
- Custos de capacidade **provisórios**: com eles, 4 canais 1080i com HLS de 3 perfis cabem em 24 núcleos e não cabem em 16. Recalibrar no T1.10.

## Marco M3 — API base, acesso e auditoria (Lote B)

| Tarefa | Situação | Onde |
|---|---|---|
| T3.1 SQLite (WAL), PRAGMAs e migration 0001 | ✅ | `db.rs`, `migrations/0001_acesso_e_auditoria.sql` |
| T3.2 Erros RFC 9457, `request_id`, logs estruturados | ✅ | `error.rs`, `request_id.rs` |
| T3.3 Argon2id (64 MiB, t=3) e política de senha | ✅ | `password.rs` |
| T3.4 Login, logout, cookie seguro, CSRF | ✅ | `routes/auth.rs`, `principal.rs` |
| T3.5 Bloqueio (5 falhas/10 min → 15 min) e mensagem genérica | ✅ | `routes/auth.rs` |
| T3.6 Perfis e matriz de permissões | ✅ | `rbac.rs` (testada linha a linha contra o documento de segurança) |
| T3.7 Tokens de API | ✅ | `routes/tokens.rs` |
| T3.8 Auditoria com cadeia de hashes | ✅ | `audit.rs` (travas no banco + verificação) |
| T3.9 Assistente de configuração inicial | ✅ | `routes/setup.rs` |
| T3.10 Usuários, desbloqueio, reset de senha | ✅ | `routes/users.rs` |
| T3.11 Limite de requisições | ✅ | `ratelimit.rs` |
| T3.12 Auditoria paginada e CSV | ✅ | `routes/audit.rs` |

Testes: 12 unitários + 38 de integração na API (sobem a API inteira com banco em memória e relógio de teste). Teste manual com o servidor real, banco em arquivo e curl: setup, login, criação de usuário, token da Íris, auditoria íntegra.

Decisões tomadas na implementação:
- Novos códigos de erro: `SETUP_REQUIRED`, `CSRF_INVALID`, `LAST_ADMIN` (API e OpenAPI atualizados).
- Usuários criados pelo Admin recebem **senha temporária** gerada pelo sistema, exibida uma vez.
- Mudar o perfil de um usuário derruba as sessões dele; trocar a própria senha derruba as outras sessões.
- Consultas SQL com `bind` (sem as macros verificadas na compilação até o `sqlx-cli` entrar na CI) — registrado no guia de estilo.
- Exportação CSV protegida contra injeção de fórmulas de planilha.

## Marco M4 — Worker encoder (Lote B)

| Tarefa | Situação | Resultado |
|---|---|---|
| T4.1 Configuração em `/run` e fonte | ✅ emulação | `WorkerConfig` no proto; fonte de teste ou DeckLink |
| T4.2 Vídeo com 4:2:0 forçado | ✅ emulação | High 4:2:0 conferido no SPS; 480i com codificação por campos conferida |
| T4.3 Áudio AAC/MP2 com medidores | ✅ emulação | HE-AAC pendente (A8 → T4.12) |
| T4.4 Mux TS CBR, PCR 35 ms, PIDs | ✅ emulação | 0 erros P1/P2; taxa dentro de 2%; matriz ADR-006 na CI. TSID/SDT pendentes (A7 → T4.11) |
| T4.5 Saídas UDP e RTP | ✅ emulação | Filas com vazamento; saída não suportada fica em erro sem derrubar o canal |
| T4.6 Servidor IPC | ✅ | Ping, estado, métricas por segundo, encerramento limpo |
| T4.7 Congelado e slate | ✅ emulação | Queda detectada em < 1 s, volta em < 0,5 s, TS sem erros; sequência conferida em imagem |
| T4.8 Miniatura | ✅ | JPEG 320×180, 1 por segundo, gravação atômica |
| T4.9 Mudança de formato de entrada | ⏸️ servidor | — |
| T4.10 DeckLink, NVENC e áudio embutido reais | ⏸️ servidor | — |

Testes: 12 de ponta a ponta no worker (sobem o canal, capturam o UDP e conferem o TS byte a byte).

**Correção importante:** a unidade do `pcr-interval` do `mpegtsmux` é tick de 90 kHz, não milissegundo. A PoC errou a unidade; o relatório da PoC e o ADR-006 foram corrigidos. A decisão do ADR-006 (intervalo fixo, sem ajuste pelo usuário) se mantém, agora com 35 ms de verdade (3150 ticks).

## Marco M5 — Controle de canais (Lote B)

| Tarefa | Situação | Resultado |
|---|---|---|
| T5.1 Migration de canais | ✅ | `0002_canais.sql`: canal, saídas, `resource_claim`, segredo, porta SDI, slate |
| T5.2 Cofre AES-256-GCM | ✅ | AAD `canal|campo`; segredo nunca em JSON, log ou auditoria (testado) |
| T5.3 Validar e criar | ✅ | Erros por campo com limites; 409 com o canal dono; aviso de capacidade |
| T5.4 Ler, alterar, excluir com `If-Match` | ✅ | 412 com a versão atual; segredo mantido quando o cliente devolve `{"set": true}` |
| T5.5 Supervisor | ✅ emulação | Processos filhos; systemd fica para o T5.14 |
| T5.6 Iniciar, parar, reiniciar | ✅ | Idempotentes; parar no ar exige o nome do canal |
| T5.7 Estado ao vivo | ✅ | Estado, motivo, métricas, PID e reinícios por canal |
| T5.8 WebSocket | ✅ | Tópicos por canal, todos os canais e configuração |
| T5.9 Watchdog | ✅ | Reinicia o worker morto; desiste no limite; falha de montagem não é repetida |
| T5.10 Retomada no boot | ✅ emulação | Canais no ar voltam; porta SDI ausente → `failed` com `HARDWARE_AUSENTE`. Detecção real da DeckLink → T5.14 |
| T5.11 Aplicar com volta automática | ✅ | Configuração que não sobe é desfeita e a anterior volta ao ar (`CONFIG_REJECTED`) |
| T5.12 Canal protegido | ✅ | Operador recebe `CHANNEL_PROTECTED` |
| T5.13 Slate | ✅ | PNG/JPEG conferido pelo conteúdo, recodificado, até 10 MB; exclusão bloqueada se em uso |
| T5.14 systemd, polkit, portas reais | ⏸️ servidor | — |

Testes: 16 de ponta a ponta com workers reais (incluindo WebSocket em servidor HTTP real) + 5 do cofre.

Decisões e limites registrados:
- `network_binding` virou `resource_claim` (inclui portas SDI); as regras de sobreposição ficam no `morfeu-core`.
- O rollback do `apply` restaura a configuração, mas **não** os segredos alterados no mesmo PATCH.
- A capacidade bloqueia só na hora de iniciar; no cadastro é aviso (US-9.3).
- Reinícios automáticos ainda não geram alarme nem registro de auditoria: entram com os alarmes no M12 (`CANAL_REINICIADO`).

## Progresso por fase

| Fase | Entregáveis | Estado |
|---|---|---|
| 1 — Produto | `docs/01-produto/PRD.md`, `USER_STORIES.md`, `USER_FLOWS.md` | ✅ Aprovada em 2026-12-06 |
| 2 — Arquitetura | `ARCHITECTURE.md`, `DATABASE_SCHEMA.md`, `API_SPEC.md` + `openapi.yaml`, `SECURITY_AND_COMPLIANCE.md`, `ADR/001–005` | ✅ Aprovada em 2026-12-06 |
| 3 — Planejamento | `EXECUTION_PLAN.md`, `CONTRIBUTING.md`, `STYLE_GUIDE.md`, setup do repositório | ✅ Aprovada em 2026-12-06 |
| 4 — Desenvolvimento | Milestones do plano de execução | 🔄 Lote A: 5 de 10 tarefas · Lote B: completo em emulação (42 de 47 tarefas; 5 no servidor) · ⏸️ validação do Lote B |
| 5 — QA | `TEST_REPORT.md`, auditoria de segurança | ⬜ Não iniciada |
| 6 — Operação | CI/CD, `DEPLOYMENT_GUIDE.md`, `OBSERVABILITY.md`, `RUNBOOK.md`, `USER_MANUAL.md` | ⬜ Não iniciada |

## Marco M0 — Setup (Fase 3)

| Tarefa | Situação |
|---|---|
| T0.1 Workspace Cargo com 5 crates, lints e toolchain | ✅ |
| T0.2 Testes de fumaça (IPC, GStreamer 1.24, pipeline sintético, `/healthz`) | ✅ 9 testes Rust |
| T0.3 `morfeu-worker check` | ✅ |
| T0.4 Interface web (Vite, React 19, TypeScript, oxlint, Prettier, Vitest) | ✅ 1 teste, build ok |
| T0.5 Docker Compose de desenvolvimento | ⚠️ Arquivos prontos; **não testado** (sem Docker no ambiente de desenvolvimento) |
| T0.6 `.env.example`, `.editorconfig`, `.gitignore`, `Makefile` | ✅ `make check` verde |
| T0.7 CI mínima (GitHub Actions) | ✅ Arquivo válido; roda quando o repositório existir |
| T0.8 `CONTRIBUTING.md`, `STYLE_GUIDE.md`, `EXECUTION_PLAN.md` | ✅ |

## Verificações feitas

- Fase 2: `openapi.yaml` validado; 16 diagramas Mermaid renderizados sem erro.
- Fase 3: `make check` verde (fmt, clippy sem avisos, 9 testes Rust, lint/tipos/teste/build da web); `morfeu-api` respondeu `/healthz` rodando; diagrama do plano renderizado.
- `morfeu-worker check` no ambiente de desenvolvimento: todos os elementos de emulação presentes; ausentes os de produção esperados (`nvh264enc`, `x264enc`, `fallbackswitch`, `hlssink3`).

## Ambiente de desenvolvimento usado

Ubuntu 24.04, GStreamer 1.24.2, Rust estável 1.97, Node 22, x264, libdvbcsa, TSDuck 3.45 (pacote oficial do GitHub).

## Próximo passo

**Validação do Lote B** (regra dos portões): roteiro em `docs/04-qa/DEMO_LOTE_B.md`, reproduzível com `scripts/demo-lote-b.sh`. Após o "APROVADO": **Lote C** (M6 SRT, M7 decoder, M8 saídas a quente e HLS) — o cenário da externa do Sergipano.
