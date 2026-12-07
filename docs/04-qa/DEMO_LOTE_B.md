# Demonstração do Lote B (emulação)

> Roteiro reproduzível: `scripts/demo-lote-b.sh`. Sobe a API em modo emulação, com os workers como processos filhos e fontes de teste no lugar da DeckLink.
> Execução registrada em 2026-12-06, no ambiente de desenvolvimento (2 núcleos, sem GPU nem DeckLink).

## O que a demonstração mostra

| Passo | Requisito |
|---|---|
| 1. Antes do assistente, a API só aceita `/setup` | US-1.1 |
| 2–3. Assistente e login | US-1.1, US-11.1 |
| 4. Canal criado pela API, com validação | US-2.1 a US-2.4 |
| 5. Conflito de porta SDI recusado, citando o canal dono | US-2.1 |
| 6. Canal no ar: 30 qps, 2 Mbit/s na saída UDP | US-2.1, US-9.1 |
| 7. Worker derrubado com `kill -9` volta sozinho | US-10.3 |
| 8. Parar exige confirmar o nome | US-10.2 |
| 9. Auditoria íntegra com todas as ações | US-11.2 |

## Saída registrada

```
1. Antes da configuração inicial, a API só aceita o assistente:
    SETUP_REQUIRED
2. Assistente: cria o administrador
    john admin
3. Login
   sessão aberta, permissões: 14
4. Cria o canal 'Programa' (encoder SDI → H.264/AAC → TS 2 Mbit/s em UDP)
   id 01a24e57-f8e0-728f-8a97-5beccc381e84
5. Um segundo canal na mesma porta SDI é recusado:
    CONFLICT_SDI_PORT — A porta SDI decklink:0:0 já é usada pelo canal "Programa"
6. Põe no ar
   estado: on_air | qps: 30.0 | saída: 1998 kbit/s | worker pid 12719
7. Derruba o worker de propósito (kill -9 12719) e espera o retorno automático
   estado: on_air | reinícios: 1 | novo pid: 12753
8. Parar sem confirmar o nome é recusado; com o nome, para
    CONFIRMATION_REQUIRED
   estado: stopped
9. Auditoria (íntegra) com as ações registradas
   cadeia íntegra: True | registros: 5
   setup.complete → auth.login → channel.create → channel.start → channel.stop
```

## O que ainda falta para o Lote B no servidor

- T4.9 e T4.10: captura pela DeckLink, NVENC e áudio embutido.
- T5.14: unidade systemd `morfeu-worker@.service`, regra polkit e detecção das portas SDI reais.
