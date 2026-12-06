# STYLE_GUIDE — Morfeu

> Padrões de código. O fluxo de trabalho (branches, commits, PRs) está no [`CONTRIBUTING.md`](../../CONTRIBUTING.md).

## 1. Idioma

| Onde | Idioma |
|---|---|
| Documentação, comentários, mensagens de commit, mensagens para o usuário, nomes de testes | **Português** |
| Identificadores de código (variáveis, funções, tipos, módulos, rotas, campos JSON) | **Inglês**, para combinar com as bibliotecas e com o padrão de mercado |
| Códigos de alarme e de erro | Os códigos de alarme seguem o PRD (`ENTRADA_PERDIDA`); os códigos de erro da API seguem o `API_SPEC.md` (`VALIDATION_FAILED`) |

## 2. Estrutura do repositório

```
Morfeu/
├── Cargo.toml              # workspace, lints e dependências compartilhadas
├── rust-toolchain.toml     # versão do Rust fixada
├── crates/
│   ├── morfeu-proto/       # tipos de configuração e mensagens IPC (sem lógica)
│   ├── morfeu-core/        # regras de negócio puras, sem E/S
│   ├── morfeu-worker/      # binário do plano de mídia
│   │   ├── src/pipeline/   #   montagem de pipelines por tipo de canal
│   │   ├── src/ipc/        #   servidor do socket de controle
│   │   └── tests/          #   testes de pipeline em emulação
│   ├── morfeu-api/         # binário do plano de controle
│   │   ├── src/routes/     #   um módulo por recurso da API
│   │   ├── src/services/   #   casos de uso (canais, alarmes, auditoria)
│   │   ├── src/db/         #   acesso ao banco
│   │   ├── migrations/     #   migrations SQL numeradas
│   │   └── tests/          #   testes de integração HTTP
│   └── gst-morfeu/         # elementos GStreamer próprios
├── web/                    # interface React
│   └── src/
│       ├── api/            #   cliente gerado do OpenAPI
│       ├── features/       #   uma pasta por área (channels, alarms, users...)
│       └── components/     #   componentes reutilizáveis
├── deploy/dev/             # Docker Compose de desenvolvimento
├── packaging/              # .deb, systemd, nginx, polkit
├── poc/                    # código da prova de conceito (não vai para produção)
├── tests/fixtures/         # sinais e TS de referência
├── docs/                   # documentação por fase
└── STATUS.md
```

**Regra de dependência entre crates:** `proto` ← `core` ← (`api`, `worker`). `api` e `worker` **nunca** dependem um do outro; conversam só pelo protocolo IPC definido em `proto`. `gst-morfeu` só é usado pelo `worker`.

## 3. Rust

### 3.1 Ferramentas

| Ferramenta | Configuração | Regra |
|---|---|---|
| `rustfmt` | `rustfmt.toml` (largura 100) | Obrigatório; a CI falha sem formatação |
| `clippy` | Lints no `Cargo.toml` do workspace e `clippy.toml` | `clippy::all` proíbe; `pedantic` avisa e a CI trata aviso como erro |
| `cargo deny` / `cargo audit` | Fase 6 | Licenças e vulnerabilidades |

### 3.2 Regras

1. **Sem `unwrap()`** fora dos testes (lint `unwrap_used = deny`). Use `?` com contexto (`anyhow::Context`) nos binários e erros tipados (`thiserror`) nas bibliotecas.
2. **`expect()`** só para invariantes impossíveis, com mensagem que explique por quê.
3. **`unsafe` proibido** no workspace (`unsafe_code = deny`). A única exceção prevista é a ligação com a libdvbcsa (T11.1): fica num módulo isolado, com `#[allow(unsafe_code)]` local, comentário `// SAFETY:` em cada bloco e revisão obrigatória.
4. **Sem `println!` em código de biblioteca.** Logs com `tracing` e campos estruturados: `tracing::info!(channel_id = %id, "canal no ar")`.
5. **Nunca registrar segredos.** Tipos que carregam segredo implementam `Debug` manualmente, mostrando `****`.
6. **Pipelines GStreamer são montados pela API** (`ElementFactory::make`), nunca com `gst::parse::launch` sobre texto vindo de configuração.
7. **Funções públicas documentadas** com `///`, incluindo seções `# Errors` e `# Panics` quando couber.
8. **Assíncrono só na API.** O worker usa as threads do próprio GStreamer e um loop simples; não misturar `tokio` dentro do caminho de mídia.
9. **Tempo:** sempre UTC internamente (`time::OffsetDateTime`); o fuso local só na apresentação.
10. **Números mágicos** de broadcast (PIDs reservados, limites de bitrate) ficam em constantes nomeadas com a norma de referência no comentário.

### 3.3 Nomes

| Item | Padrão | Exemplo |
|---|---|---|
| Crates e módulos | `snake_case` | `morfeu_core::validation` |
| Tipos e traits | `PascalCase` | `ChannelConfig`, `Supervisor` |
| Funções e variáveis | `snake_case` | `validate_ts_pids` |
| Constantes | `SCREAMING_SNAKE_CASE` | `MAX_OUTPUTS_PER_CHANNEL` |
| Campos JSON da API | `snake_case` (serde padrão) | `bitrate_kbps` |
| Unidades no nome | Sempre que for número físico | `latency_ms`, `bitrate_kbps`, `segment_s` |

### 3.4 Testes

- Nome do teste descreve o comportamento, em português: `fn porta_listener_duplicada_gera_conflito()`.
- Estrutura **Dado / Quando / Então** com linhas em branco separando as partes.
- Cada caso de borda das user stories vira pelo menos um teste.
- Testes que exigem hardware: `#[ignore = "hardware"]`.

## 4. SQL e migrations

- Arquivos `NNNN_descricao.sql` em `crates/morfeu-api/migrations/`, nunca editados depois de entrar no `main`.
- Consultas com `sqlx::query` / `query_as` **sempre com `.bind()`**; proibido montar SQL concatenando texto. As macros verificadas na compilação (`query!`) entram quando o `sqlx-cli` estiver na CI (Fase 6); até lá, os testes de integração cobrem cada consulta.
- Toda escrita que grava auditoria segura o `write_lock` do estado **antes** de abrir a transação (garante a cadeia de hashes e evita disputa de escrita no SQLite).
- Nomes de tabelas no singular e `snake_case` (`channel_output`), como no `DATABASE_SCHEMA.md`.

## 5. TypeScript e React

| Ferramenta | Regra |
|---|---|
| TypeScript | `strict: true`; sem `any` (usar `unknown` e estreitar) |
| Lint | **oxlint** com `--deny-warnings` |
| Formatação | **Prettier** (`.prettierrc.json`, largura 100) |
| Testes | **Vitest** + Testing Library; testar pelo que o usuário vê (papéis e textos), não por classes CSS |

Regras:
1. Componentes funcionais, um por arquivo, nome do arquivo igual ao do componente (`ChannelCard.tsx`).
2. Tipos da API **gerados** do `openapi.yaml`, nunca escritos à mão (T13.1).
3. Estado do servidor com TanStack Query; estado local com `useState`. Sem biblioteca global de estado no MVP.
4. Textos da interface em português do Brasil.
5. Acessibilidade: todo controle com rótulo; cores de estado sempre acompanhadas de texto ou ícone (o operador pode ter daltonismo e o painel fica em monitor de parede).
6. Ações destrutivas (parar canal no ar, excluir) sempre com confirmação, seguindo os User Flows 8 e 9.

## 6. Documentação

- Markdown com diagramas Mermaid; todo diagrama é renderizado sem erro antes de entrar no `main`.
- Uma decisão estrutural = um ADR em `docs/02-arquitetura/ADR/ADR-NNN-titulo.md`, com Contexto, Decisão, Consequências e Alternativas.
- Mudança de endpoint ou campo: atualizar `API_SPEC.md` e `openapi.yaml` no mesmo PR.
- Mudança de tabela: atualizar `DATABASE_SCHEMA.md` no mesmo PR.

## 7. Configuração do editor

O `.editorconfig` define UTF-8, fim de linha LF, 4 espaços em Rust e 2 em TypeScript, YAML, JSON e Markdown. No VS Code, recomenda-se `rust-analyzer`, `Prettier` e `oxc`.
