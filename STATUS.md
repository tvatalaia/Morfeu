# STATUS — Morfeu

> Fonte única da verdade do projeto. Em um novo contexto, leia este arquivo e a pasta `/docs` antes de qualquer ação.

**Última atualização:** 2026-12-06 (Fase 4 — Lote A + M2)
**Fase atual:** 4 — Desenvolvimento · **Lote A** (marco M1, prova de conceito)
**Situação:** Lote A: 💻 T1.1–T1.5 concluídas · ⏸️ T1.6–T1.10 aguardando o servidor. **M2 (Lote B) concluído** em emulação, adiantado a pedido do usuário.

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

## Progresso por fase

| Fase | Entregáveis | Estado |
|---|---|---|
| 1 — Produto | `docs/01-produto/PRD.md`, `USER_STORIES.md`, `USER_FLOWS.md` | ✅ Aprovada em 2026-12-06 |
| 2 — Arquitetura | `ARCHITECTURE.md`, `DATABASE_SCHEMA.md`, `API_SPEC.md` + `openapi.yaml`, `SECURITY_AND_COMPLIANCE.md`, `ADR/001–005` | ✅ Aprovada em 2026-12-06 |
| 3 — Planejamento | `EXECUTION_PLAN.md`, `CONTRIBUTING.md`, `STYLE_GUIDE.md`, setup do repositório | ✅ Aprovada em 2026-12-06 |
| 4 — Desenvolvimento | Milestones do plano de execução | 🔄 Lote A: 5 de 10 tarefas · Lote B: M2 concluído (9 de 45 tarefas) |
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

Sem depender do servidor: **M3** (API base: banco SQLite, login, perfis de acesso, auditoria). Com o servidor: T1.6 a T1.10 para fechar o Lote A.
