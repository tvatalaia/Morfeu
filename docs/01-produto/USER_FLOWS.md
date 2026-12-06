# User Flows — Morfeu (MVP)

> **Status:** Rascunho v0.1 — aguardando aprovação (Gate da Fase 1)
> Diagramas em Mermaid.js. Eles aparecem como imagem no GitHub e em editores com suporte a Mermaid.

---

## 1. Onboarding — primeira configuração do servidor (US-1.1, US-1.2, US-11.1)

```mermaid
flowchart TD
    A([Admin abre a interface web]) --> B{Já existe usuário?}
    B -- Sim --> L[Tela de login]
    B -- Não --> C[Assistente: boas-vindas]
    C --> D[Detecção de hardware]
    D --> E{DeckLink detectada?}
    E -- Não --> E1[Aviso: só canais IP para IP] --> F
    E -- Sim --> E2{Driver na versão mínima?}
    E2 -- Não --> E3[Bloqueia canais SDI e mostra versão exigida] --> F
    E2 -- Sim --> F{GPU com NVENC?}
    F -- Não --> F1[Aviso: codificação em CPU, capacidade reduzida] --> G
    F -- Sim --> G[Definir NICs de gestão e de mídia]
    G --> H[Criar usuário Admin]
    H --> I{Senha cumpre a política?}
    I -- Não --> H
    I -- Sim --> J[Configurar fuso horário e NTP]
    J --> K[Concluir assistente]
    K --> M([Painel principal vazio, com convite para criar o 1º canal])
```

---

## 2. Fluxo principal A — criar e colocar no ar um canal encoder (US-2.1 a US-2.4, US-3.1, US-5.1)

```mermaid
flowchart TD
    A([Engenheiro clica em Novo canal]) --> B{Partir de um preset?}
    B -- Sim --> B1[Escolher preset] --> C
    B -- Não --> C[Escolher tipo: Encoder]
    C --> D[Escolher entrada SDI livre]
    D --> E[Sistema detecta o formato de entrada]
    E --> F{Sinal presente?}
    F -- Não --> F1[Aviso: sem sinal agora, canal iniciará com slate] --> G
    F -- Sim --> G[Configurar vídeo: codec, resolução, bitrate, GOP, latência]
    G --> H[Configurar faixas de áudio]
    H --> I[Configurar TS: Service ID, PIDs, nomes]
    I --> J[Adicionar saídas: SRT, UDP, HLS]
    J --> K[Opcional: SCTE-35, CC, BISS]
    K --> V{Validação}
    V -- Erro --> V1[Mostrar campos inválidos] --> G
    V -- Conflito de porta ou multicast --> V2[Mostrar canal em conflito] --> J
    V -- Capacidade insuficiente --> V3[Mostrar uso de GPU e CPU] --> G
    V -- OK --> S[Salvar canal: estado PARADO]
    S --> T{Iniciar agora?}
    T -- Não --> Z1([Canal salvo])
    T -- Sim --> U[Estado INICIANDO]
    U --> W{Pipeline subiu em até 10 s?}
    W -- Sim --> X([Estado NO_AR, preview e métricas ativos])
    W -- Não --> Y[Estado FALHA e alarme crítico com o motivo]
```

---

## 3. Fluxo principal B — externa via SRT até o switcher e a OTT (cenário âncora 1)

```mermaid
sequenceDiagram
    autonumber
    actor Tec as Técnico de Externa
    participant Kit as Kit de externa
    participant P as Morfeu (emissora)
    participant SDI as Switcher (SDI)
    participant Iris as Íris
    actor Op as Operador do Controle Mestre

    Note over P: Canal DECODER "Externa 1" com entrada SRT listener :9001, saída SDI 3 e saída HLS
    P->>P: Estado SEM_ENTRADA, slate na SDI 3
    Tec->>Kit: Liga o encoder e escolhe o perfil "Emissora"
    Kit->>P: SRT caller, passphrase e Stream ID
    alt Credenciais corretas
        P-->>Kit: Handshake aceito
        P->>P: Detecta H.264 1080i, estado NO_AR em até 3 s
        P->>SDI: Vídeo e áudio decodificados na SDI 3
        P->>Iris: HLS disponível
        P-->>Op: Cartão verde, preview e estatísticas SRT
        Op->>Tec: Confirma recepção pelo Hermes ou telefone
    else Passphrase ou Stream ID incorretos
        P-->>Kit: Conexão recusada
        P-->>Op: Alarme SRT_FALHA_AUTENTICACAO
    end
```

---

## 4. Fluxo principal C — break comercial com SCTE (US-6.1, US-6.2)

```mermaid
flowchart TD
    A{Origem do break} -- Playout envia SCTE-104 no VANC --> B[Morfeu extrai SCTE-104]
    A -- Operador clica Iniciar break --> C[Operador informa duração ou sem duração]
    A -- Sistema externo chama a API --> C2[API recebe pedido de splice]
    B --> D{Mensagem válida?}
    D -- Não --> D1[Alarme SCTE104_INVALIDO e hex no log]
    D -- Sim --> E
    C --> E2{Já existe break em andamento?}
    C2 --> E2
    E2 -- Sim --> E3[Ignorar: idempotente]
    E2 -- Não --> E[Gerar splice_insert OUT]
    E --> F[Forçar IDR no quadro do corte]
    F --> G[Inserir SCTE-35 no TS]
    F --> H[HLS: segmentar no corte e adicionar CUE-OUT]
    G --> I[Registrar evento no log do canal]
    H --> I
    I --> J{Como termina?}
    J -- SCTE-104 de retorno ou clique Encerrar --> K[splice_insert IN e CUE-IN]
    J -- Duração vence com auto_return --> K
    K --> L([Break encerrado e registrado])
```

---

## 5. Recuperação de erro — perda de entrada (US-4.1, US-10.4, US-3.2)

```mermaid
stateDiagram-v2
    [*] --> PARADO
    PARADO --> INICIANDO: Iniciar
    INICIANDO --> NO_AR: Pipeline ok e entrada presente
    INICIANDO --> SEM_ENTRADA: Pipeline ok e sem entrada
    INICIANDO --> FALHA: Pipeline não subiu em 10 s
    NO_AR --> SEM_ENTRADA: Entrada perdida
    SEM_ENTRADA --> NO_AR: Entrada voltou
    NO_AR --> DEGRADADO: Alarme maior, ex. perda SRT alta ou saída com erro
    DEGRADADO --> NO_AR: Condição normalizada
    NO_AR --> REINICIANDO: Processo de mídia morreu
    SEM_ENTRADA --> REINICIANDO: Processo de mídia morreu
    DEGRADADO --> REINICIANDO: Processo de mídia morreu
    REINICIANDO --> INICIANDO: Watchdog, menos de 5 falhas em 10 min
    REINICIANDO --> FALHA: 5 falhas em 10 min
    FALHA --> INICIANDO: Operador reinicia manualmente
    NO_AR --> PARANDO: Parar
    SEM_ENTRADA --> PARANDO: Parar
    DEGRADADO --> PARANDO: Parar
    FALHA --> PARADO: Reconhecer e parar
    PARANDO --> PARADO: Saídas encerradas
    PARADO --> [*]

    note right of SEM_ENTRADA
        Congela o último quadro por N s, depois slate.
        TS e HLS continuam contínuos.
        SRT de saída segue conectado.
    end note
```

### 5.1 Linha do tempo da perda de entrada

```mermaid
sequenceDiagram
    autonumber
    participant In as Entrada
    participant Ch as Canal
    participant Out as Saídas
    participant Al as Alarmes
    participant Op as Operador

    In--xCh: Sinal perdido em T0
    Ch->>Out: Congela o último quadro (T0 até T0 + 2 s)
    Ch->>Al: Abre ENTRADA_PERDIDA (persistência 1 s)
    Al->>Op: Cartão vermelho, SNMP trap e webhook
    Ch->>Out: Slate a partir de T0 + 2 s, mesmo formato e bitrate
    In->>Ch: Sinal volta em T1
    Ch->>Out: Volta ao vídeo ao vivo no próximo IDR
    Ch->>Al: Fecha ENTRADA_PERDIDA
    Al->>Op: Notificação de limpeza, duração T1 − T0
```

---

## 6. Recuperação de erro — queda do destino SRT de saída (US-3.1)

```mermaid
flowchart TD
    A[Saída SRT caller conectada] --> B{Conexão caiu?}
    B -- Não --> A
    B -- Sim --> C[Saída em RECONECTANDO e alarme SRT_DESCONECTADO]
    C --> D[Outras saídas seguem normais]
    C --> E[Tentar reconectar: 1 s, 2 s, 4 s, ... até 30 s]
    E --> F{Conectou?}
    F -- Sim --> G[Saída CONECTADA e alarme limpo]
    G --> A
    F -- Não --> H{Erro de autenticação?}
    H -- Sim --> I[Alarme SRT_FALHA_AUTENTICACAO e intervalo máximo de 30 s]
    I --> E
    H -- Não --> E
```

---

## 7. Recuperação de erro — reinício do servidor (US-10.3)

```mermaid
flowchart TD
    A([Servidor liga]) --> B[Serviço Morfeu inicia]
    B --> C[Verificar DeckLink, GPU e NICs]
    C --> D{Hardware de algum canal ausente?}
    D -- Sim --> D1[Canais afetados em FALHA e alarme crítico HARDWARE_AUSENTE]
    D -- Não --> E[Carregar canais com iniciar automaticamente]
    D1 --> E
    E --> F[Iniciar canais um a um, intervalo de 2 s]
    F --> G{Todos no ar?}
    G -- Sim --> H([Alarme informativo SISTEMA_REINICIADO])
    G -- Não --> I([Alarme para cada canal que falhou])
```

---

## 8. Cancelamento — parar e excluir canal (US-10.2)

```mermaid
flowchart TD
    A([Usuário clica em Parar]) --> B{Perfil tem permissão?}
    B -- Não --> B1([Botão indisponível ou erro 403])
    B -- Sim --> C{Canal protegido?}
    C -- Sim --> C1{Usuário é Engenharia ou Admin?}
    C1 -- Não --> B1
    C1 -- Sim --> D
    C -- Não --> D[Confirmação: canal no ar com N saídas]
    D --> E{Confirmou?}
    E -- Não --> F([Nada muda])
    E -- Sim --> G[Estado PARANDO]
    G --> H[HLS recebe ENDLIST, SRT fecha a sessão, SDI vai para preto ou slate conforme configuração]
    H --> I[Estado PARADO e registro na auditoria]
    I --> J{Usuário quer excluir o canal?}
    J -- Não --> K([Canal fica salvo])
    J -- Sim --> L{Canal faz parte de um MPTS?}
    L -- Sim --> L1([Bloqueado: remover do MPTS primeiro])
    L -- Não --> M[Confirmar exclusão digitando o nome]
    M --> N[Exclusão lógica: some da interface, mantido 30 dias]
    N --> O([Portas SDI e de rede liberadas])
```

---

## 9. Fluxo de edição com canal no ar (US-10.2, concorrência)

```mermaid
flowchart TD
    A([Engenheiro edita canal NO_AR]) --> B[Salvar alterações]
    B --> C{Versão do canal mudou desde que abri?}
    C -- Sim --> C1([Conflito: alterado por outro usuário às hh:mm])
    C -- Não --> D{Mudança exige reinício do pipeline?}
    D -- Não, ex. adicionar saída ou mudar alarme --> E[Aplicar a quente, sem interrupção]
    D -- Sim, ex. trocar codec ou resolução --> F[Aviso: interrupção estimada de N s]
    F --> G{Confirmou?}
    G -- Não --> H([Descartar ou manter rascunho])
    G -- Sim --> I[Reiniciar pipeline com nova configuração]
    I --> J{Subiu?}
    J -- Sim --> K([NO_AR com nova configuração])
    J -- Não --> L[Rollback automático para a configuração anterior]
    L --> M([NO_AR com a configuração antiga e alarme CONFIG_REJEITADA])
    E --> N([Registro na auditoria com antes e depois])
    K --> N
```
