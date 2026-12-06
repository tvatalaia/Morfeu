# ADR-002 — Linguagem: Rust para workers e API

- **Status:** Proposto (aguardando aprovação da Fase 2)
- **Data:** 2026-12-06

## Contexto
Os workers rodam 24/7 manipulando mídia em tempo real; a API precisa compartilhar com eles os mesmos tipos de configuração e validação.

## Decisão
Usar **Rust** nos dois binários (`morfeu-worker` e `morfeu-api`), com crates compartilhados (`morfeu-proto`, `morfeu-core`). Interface em **TypeScript/React**.

## Consequências
- ✅ Segurança de memória sem coletor de lixo; binários sem runtime externo.
- ✅ `gstreamer-rs` é a linguagem oficial dos plugins novos do GStreamer.
- ✅ Validação idêntica na API e no worker (o mesmo código).
- ⚠️ Compilação mais lenta; mitigada com cache na CI.

## Alternativas consideradas
- **Python:** desenvolvimento rápido, mas pausas do interpretador e do GIL no caminho de mídia, e tipos duplicados.
- **Go:** bom para a API, mas os bindings de GStreamer são menos maduros.
- **C/C++:** desempenho igual, com risco de erros de memória num processo 24/7.
