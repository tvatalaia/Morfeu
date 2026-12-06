# STATUS — Morfeu

> Fonte única da verdade do projeto. Em um novo contexto, leia este arquivo e a pasta `/docs` antes de qualquer ação.

**Última atualização:** 2026-12-06 (Fase 4 — Lote A)
**Fase atual:** 4 — Desenvolvimento · **Lote A** (marco M1, prova de conceito)
**Situação:** 💻 Tarefas em emulação concluídas (T1.1–T1.5) · ⏸️ Tarefas no servidor (T1.6–T1.10) aguardando o hardware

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
- [ ] Aprovar o ADR-006 (parâmetros fixos do mux TS), nascido da PoC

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

## Progresso por fase

| Fase | Entregáveis | Estado |
|---|---|---|
| 1 — Produto | `docs/01-produto/PRD.md`, `USER_STORIES.md`, `USER_FLOWS.md` | ✅ Aprovada em 2026-12-06 |
| 2 — Arquitetura | `ARCHITECTURE.md`, `DATABASE_SCHEMA.md`, `API_SPEC.md` + `openapi.yaml`, `SECURITY_AND_COMPLIANCE.md`, `ADR/001–005` | ✅ Aprovada em 2026-12-06 |
| 3 — Planejamento | `EXECUTION_PLAN.md`, `CONTRIBUTING.md`, `STYLE_GUIDE.md`, setup do repositório | ✅ Aprovada em 2026-12-06 |
| 4 — Desenvolvimento | Milestones do plano de execução | 🔄 Lote A em andamento (5 de 10 tarefas) |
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

Com o servidor disponível: T1.6 a T1.10 e fechamento do Lote A (validação com você). Enquanto isso, se você autorizar, posso adiantar o marco M2 (tipos, validação e regras de domínio), que roda todo em emulação e não depende dos resultados pendentes da PoC.
