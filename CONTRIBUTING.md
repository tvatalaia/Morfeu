# Como contribuir com o Morfeu

> Regras práticas do dia a dia. O estilo de código está em [`docs/03-planejamento/STYLE_GUIDE.md`](docs/03-planejamento/STYLE_GUIDE.md).

## 1. Antes de começar

1. Leia o [`STATUS.md`](STATUS.md) e a pasta `docs/`. Eles são a fonte da verdade do projeto.
2. Escolha a próxima tarefa do [`EXECUTION_PLAN.md`](docs/03-planejamento/EXECUTION_PLAN.md) cujas dependências já estejam concluídas.
3. Uma tarefa = um branch = um pull request.

## 2. Preparar o ambiente

### 2.1 Direto no Ubuntu 24.04 (recomendado)

```bash
sudo apt-get install -y build-essential pkg-config \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad \
  gstreamer1.0-plugins-ugly gstreamer1.0-libav gstreamer1.0-tools libsqlite3-dev python3
curl -sSf https://sh.rustup.rs | sh        # Rust (a versão vem do rust-toolchain.toml)
# Node.js 22 LTS para a interface web
cp .env.example .env
make web-install
make check
```

### 2.2 Com Docker

```bash
cp .env.example .env
docker compose -f deploy/dev/docker-compose.yml up --build
# API em http://127.0.0.1:8080/healthz, interface em http://127.0.0.1:5173
```

### 2.3 Conferir os elementos GStreamer

```bash
make worker-check
```
Em emulação, todos os elementos da lista "emulação" precisam estar presentes. Os de "produção" só existem no servidor com DeckLink e GPU.

## 3. Fluxo de trabalho

```
main  ←  feat/T2.4-validacao-faixas  (pull request)
```

| Item | Regra |
|---|---|
| Branch principal | `main`, sempre verde e protegido (sem push direto) |
| Nome do branch | `<tipo>/<id-da-tarefa>-<descricao-curta>` — ex.: `feat/T6.1-saida-srt`, `fix/T5.9-watchdog` |
| Pull request | Um por tarefa; título no formato de commit; descrição com o ID da tarefa, a US atendida e como testar |
| Revisão | Toda mudança passa pela CI. Mudanças em segurança, criptografia ou pipeline de mídia pedem revisão de uma segunda pessoa quando houver |
| Integração | *Squash merge*: um commit por tarefa no `main` |

## 4. Commits — Conventional Commits

Formato:
```
<tipo>(<escopo>): <resumo no imperativo, em português, até 72 caracteres>

<corpo opcional: o porquê da mudança>

Refs: T6.1, US-3.1
```

| Tipo | Uso |
|---|---|
| `feat` | Funcionalidade nova |
| `fix` | Correção de defeito |
| `test` | Só testes |
| `docs` | Só documentação |
| `refactor` | Mudança de código sem mudar comportamento |
| `perf` | Desempenho |
| `build` | Dependências, empacotamento, Docker |
| `ci` | Pipelines de CI/CD |
| `chore` | Manutenção que não se encaixa acima |

**Escopos:** `api`, `worker`, `proto`, `core`, `gst`, `web`, `db`, `deploy`, `docs`.

Exemplos:
```
feat(worker): adicionar saída SRT em modo caller
fix(api): devolver 412 quando a versão do canal mudou
docs(arquitetura): registrar ADR-006 sobre o elemento morfeuvanc
```

Mudança incompatível: `feat(api)!: ...` e um rodapé `BREAKING CHANGE: <explicação>`.

## 5. Antes de abrir o pull request

```bash
make check      # formatação, clippy, testes Rust, lint/tipos/testes/build da web
```

Lista de verificação:
- [ ] Testes do caminho feliz **e** dos casos de erro da tarefa
- [ ] `make check` passando
- [ ] Nenhum segredo, chave ou senha no código, nos testes ou nos logs
- [ ] `STATUS.md` atualizado (tarefa marcada como concluída)
- [ ] Decisão de arquitetura nova registrada em `docs/02-arquitetura/ADR/`
- [ ] Documentação afetada atualizada (API, banco, fluxos)

## 6. Testes

| Tipo | Onde | Roda na CI? |
|---|---|---|
| Unitário Rust | `#[cfg(test)]` no próprio arquivo | ✅ |
| Integração Rust | `crates/<crate>/tests/` | ✅ |
| Pipeline em emulação | `crates/morfeu-worker/tests/` com fontes de teste | ✅ |
| Interface | `web/src/**/*.test.tsx` (Vitest + Testing Library) | ✅ |
| Hardware (DeckLink, GPU) | Marcados com `#[ignore = "hardware"]`; rodar com `cargo test -- --ignored` no servidor | ❌ (manual, registrado no `STATUS.md`) |
| E2E e carga | Fase 5 | — |

## 7. Segredos

- Nunca versionar `.env`, chaves, certificados ou credenciais reais.
- Nos testes, usar valores obviamente falsos (`TESTE-NAO-USAR-0000`).
- Se um segredo for parar no Git por engano: avisar o responsável de TI, trocar o segredo e só depois limpar o histórico.
