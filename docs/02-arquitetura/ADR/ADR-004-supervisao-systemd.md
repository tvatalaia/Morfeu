# ADR-004 — Supervisão dos canais por systemd

- **Status:** Aceito; implementado em 2026-12-29 (T5.14)
- **Data:** 2026-12-06

## Contexto
O sinal no ar não pode depender da API. Um canal que falha deve ser reiniciado sozinho, com limite de tentativas (US-10.3).

## Decisão
Cada canal é uma instância da unidade template **`morfeu-worker@<id>.service`**. A API inicia e para as unidades pelo `systemctl` (D-Bus, autorizado pela regra do polkit `50-morfeu.rules`, só essas unidades). `Restart=on-failure`, `RestartPreventExitStatus=2 5`, `StartLimitIntervalSec=600`, `StartLimitBurst=5`.

Implementação (2026-12-29): a API se reconecta ao socket da unidade que ficou no ar quando ela reinicia, desliga unidades órfãs na partida e, se o systemd recusar a unidade, roda o canal como processo filho (com aviso). `/run/morfeu` fica preservado (`RuntimeDirectoryPreserve=yes`) e a API não usa `RemoveIPC`. MPTS e re-mux continuam processos da API.

## Consequências
- ✅ Os canais continuam no ar se a API reiniciar ou for atualizada.
- ✅ Limites de CPU e memória por canal; logs no journald.
- ✅ Limite de 5 falhas em 10 min implementado pelo próprio systemd.
- ⚠️ A API precisa de permissão para controlar só as unidades `morfeu-worker@*` (regra polkit específica).
- ⚠️ Amarra o produto ao Linux com systemd (aceitável: é o alvo único).

## Alternativas consideradas
- **Supervisor dentro da API:** mais simples, mas a API vira ponto único de falha do sinal.
- **Containers por canal:** isolamento parecido, com camadas extras para DeckLink e GPU.
