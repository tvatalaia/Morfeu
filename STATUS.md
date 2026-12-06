# STATUS — Morfeu

> Fonte única da verdade do projeto. Em um novo contexto, leia este arquivo e a pasta `/docs` antes de qualquer ação.

**Última atualização:** 2026-12-06 (Fase 3)
**Fase atual:** 3 — Planejamento de Execução e Setup
**Situação:** ⏸️ Aguardando aprovação ("APROVADO") da Fase 3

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
| 2026-12-06 | **Fase 2 aprovada**: GStreamer + Rust + SQLite + systemd (ADR-001 a 004); risco do 1080i no NVENC aceito para verificação na PoC (ADR-005) |
| 2026-12-06 | **Fase 1 aprovada** com as recomendações: anti-escopo mantido, ordem de adoção em 5 etapas, hardware de referência, premissas no lugar das perguntas da Engenharia (PRD §10) |

## Pendências para fechar a Fase 3

- [ ] Aprovar o plano de execução (142 tarefas, 5 lotes de validação, ~240 h)
- [ ] Aprovar os padrões de código e de commits
- [ ] Criar o repositório privado `tvatalaia/Morfeu` no GitHub e avisar; o histórico Git local já está pronto para ser enviado
- [ ] Definir quando o servidor de referência estará disponível (tarefas 🖥️ da PoC)

## Progresso por fase

| Fase | Entregáveis | Estado |
|---|---|---|
| 1 — Produto | `docs/01-produto/PRD.md`, `USER_STORIES.md`, `USER_FLOWS.md` | ✅ Aprovada em 2026-12-06 |
| 2 — Arquitetura | `ARCHITECTURE.md`, `DATABASE_SCHEMA.md`, `API_SPEC.md` + `openapi.yaml`, `SECURITY_AND_COMPLIANCE.md`, `ADR/001–005` | ✅ Aprovada em 2026-12-06 |
| 3 — Planejamento | `EXECUTION_PLAN.md`, `CONTRIBUTING.md`, `STYLE_GUIDE.md`, setup do repositório | ✅ Pronta · ⏸️ aguardando aprovação |
| 4 — Desenvolvimento | Milestones do plano de execução | ⬜ Não iniciada |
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

Ubuntu 24.04, GStreamer 1.24.2, Rust estável 1.97, Node 22.

## Próximo passo

Após o "APROVADO": Lote A — marco M1 (PoC). Começa pelas tarefas 💻 (T1.1 a T1.5) enquanto o servidor de referência não chega.
