# ADR-003 — Banco de dados: SQLite em modo WAL

- **Status:** Proposto (aguardando aprovação da Fase 2)
- **Data:** 2026-12-06

## Contexto
O MVP roda num único servidor, com dezenas de escritas por minuto e configuração pequena (até algumas dezenas de canais e presets).

## Decisão
Usar **SQLite em modo WAL** via `sqlx`, com migrations versionadas e tipos compatíveis com PostgreSQL.

## Consequências
- ✅ Nenhum serviço extra para instalar, monitorar ou atualizar.
- ✅ Backup consistente com `VACUUM INTO` sem parar a API.
- ⚠️ Não serve para vários nós escrevendo ao mesmo tempo: a Release 2 (redundância N+1) deve reavaliar a migração para PostgreSQL.

## Alternativas consideradas
- **PostgreSQL desde já:** mais robusto para vários nós, mas mais um serviço para operar sem benefício no MVP.
