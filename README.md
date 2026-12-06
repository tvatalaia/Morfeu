# Morfeu

Plataforma de **encoder e decoder de vídeo por software** do Sistema Atalaia: SDI, SRT, UDP/TS e HLS
num servidor Linux com Blackmagic DeckLink e GPU NVIDIA. Referências de mercado: Ericsson AVP 4000 e
Ateme Kyrion CM5000e.

> Morfeu: de *morphé*, "forma" em grego. O sistema dá nova forma ao mesmo sinal.

## Onde está cada coisa

| Documento | Conteúdo |
|---|---|
| [`STATUS.md`](STATUS.md) | Situação atual do projeto (leia primeiro) |
| [`docs/01-produto/`](docs/01-produto) | PRD, histórias de usuário, fluxos |
| [`docs/02-arquitetura/`](docs/02-arquitetura) | Arquitetura, banco, API, segurança, ADRs |
| [`docs/03-planejamento/`](docs/03-planejamento) | Plano de execução e guia de estilo |
| [`CONTRIBUTING.md`](CONTRIBUTING.md) | Como preparar o ambiente e contribuir |

## Começo rápido (Ubuntu 24.04)

```bash
cp .env.example .env
make web-install
make check          # formatação, lint e testes de tudo
make worker-check   # elementos GStreamer disponíveis nesta máquina
make run-api        # API em http://127.0.0.1:8080/healthz
```

---
Departamento de Tecnologia e Inovação — Televisão Atalaia LTDA. Uso interno.
