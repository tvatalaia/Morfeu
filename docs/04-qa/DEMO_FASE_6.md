# Demonstração — Fase 6 (Operação)

> 2026-12-09, em emulação. Roteiro automático: `scripts/demo-fase-6.py` (sobe a API com duas
> placas de rede de mentira e o painel, percorre as telas num Chromium real e grava as
> imagens em `img/fase-6/`).

## O que entrou

| Item | História | Onde |
|---|---|---|
| Papéis das interfaces de rede (gestão, mídia, sem uso) | US-1.2 | Sistema → Rede |
| Saídas e entradas UDP/RTP só em interface de mídia | US-1.2 | Editor do canal → Saídas |
| Alarme `REDE_SEM_LINK` | US-1.2 | Alarmes |
| Validação enquanto digita; Salvar só sem erro | US-2.1 | Editor do canal |
| Alerta sonoro opcional em alarme crítico | US-9.1 | Mosaico |
| Hardware na primeira configuração | US-1.1 | Assistente, etapa 1 |
| Segurança semanal na CI | — | `.github/workflows/seguranca.yml` |
| Guia de instalação, observabilidade, runbook e manual | — | `docs/05-operacao/` |

## Como testar (passo a passo, com o menu de cada passo)

Use o contêiner de emulação (`deploy/emulacao/`) ou um servidor com o pacote novo.

### 1. Assistente com o hardware (US-1.1)

1. Num servidor recém-instalado, abra `https://<servidor>/`.
2. **Assistente → Etapa 1:** confira a seção *Placas de vídeo SDI* (modelo e número de
   portas) e a seção *GPU* (modelo, memória, driver, NVENC). Sem GPU, aparece o aviso
   em vermelho de que a codificação vai usar a CPU.
3. Clique **Continuar**.
4. **Assistente → Etapa 2:** crie o administrador. O painel abre no Mosaico.

![Assistente com o hardware](img/fase-6/assistente-hardware.png)

### 2. Papéis das interfaces de rede (US-1.2)

1. Entre como **Administrador**.
2. **Menu Sistema → seção Rede:** cada interface aparece com endereços, velocidade, link
   e papel.
3. Na coluna **Papel**, escolha **Gestão** para a interface do painel e **Mídia** para a
   do vídeo. Clique **Salvar papéis**.
4. Ainda em **Sistema → Rede**, troque a de gestão para **Mídia** e clique **Salvar
   papéis**: aparece "Deixe pelo menos uma interface de gestão" e nada muda. Clique
   **Descartar**.
5. **Menu Auditoria:** a mudança aparece como `system.network.update`, com o antes e o
   depois.
6. Entre como **Engenharia**: em **Sistema → Rede** a tabela aparece só para leitura. Como
   **Operador**, a seção não aparece.

![Sistema → Rede](img/fase-6/sistema-rede.png)
![Sem interface de gestão: bloqueado](img/fase-6/sistema-rede-sem-gestao.png)

### 3. Saída só em interface de mídia (US-1.2)

1. **Menu Mosaico → Novo canal → aba Saídas → Adicionar saída** (tipo UDP).
2. O campo **Interface de rede** virou uma lista: só aparecem as interfaces de **mídia**
   (as sem link vêm marcadas "sem link"). A de gestão não aparece.
3. Pela API, uma saída na interface de gestão é recusada com 422 `NOT_MEDIA_INTERFACE`.
   O teste automático `saida_multicast_so_em_placa_de_midia` cobre isso.

![Interface de mídia no editor](img/fase-6/editor-interface-midia.png)

### 4. Alarme de rede (US-1.2)

1. No servidor, desconecte o cabo da interface marcada como **Mídia** (em emulação, o
   roteiro simula).
2. **Menu Alarmes → aba Abertos:** em cerca de 3 s (2 s de persistência) aparece `REDE_SEM_LINK` (Maior), com o nome
   da interface.
3. **Menu Sistema → Rede:** a coluna **Link** mostra "Sem link".
4. Reconecte o cabo: o alarme fecha sozinho depois de 5 s com link.

![REDE_SEM_LINK](img/fase-6/alarme-rede-sem-link.png)

### 5. Validação enquanto digita (US-2.1)

1. Entre como **Engenharia**. **Menu Mosaico → Novo canal**, digite o nome.
2. **Aba Vídeo:** em **Taxa (kbit/s)**, digite `200000`.
3. Em menos de 1 s o campo fica vermelho com "Para H.264 HD, use de 1000 a 80000". A aba
   mostra "(1 erro)" e o botão **Criar canal** fica desabilitado.
4. Corrija para `12000`: o erro some e **Criar canal** libera.
5. **Editando um canal existente** (no canal → **Editar**), as portas do próprio canal não
   contam como conflito.

![Validação enquanto digita](img/fase-6/editor-validacao.png)

### 6. Alerta sonoro (US-9.1)

1. **Menu Mosaico:** marque **Alerta sonoro em alarme crítico** (canto superior direito).
2. Provoque um alarme crítico. Exemplo: um canal decoder SRT no ar e desligue quem envia.
   `ENTRADA_PERDIDA` abre em 1 s.
3. O navegador toca dois bipes curtos. Alarmes que já estavam abertos quando a página
   carregou não tocam; alarmes maiores ou menores também não.
4. Desmarque: não toca mais. A escolha fica guardada naquele navegador.

![Mosaico com o alerta sonoro](img/fase-6/mosaico-alerta-sonoro.png)

### 7. Segurança semanal (CI)

1. **GitHub → tvatalaia/Morfeu → Actions → Segurança semanal → Run workflow.**
2. Três verificações:
   - **dependências:** RustSec e `npm audit`;
   - **api:** matriz de permissões com 406 chamadas e as 31 verificações ativas.
3. Roda sozinha toda segunda às 06:17. Falha só com problema novo: os desvios já aceitos
   estão anotados nos scripts, citando o `SECURITY_AUDIT.md`.

## Resultado

| Verificação | Resultado |
|---|---|
| Testes Rust | 341 de 341 (6 novos na Fase 6) |
| Testes do painel | 35 de 35 (10 novos) |
| clippy, oxlint, tsc | Sem avisos |
| Matriz de permissões | 406 verificações, nenhum desvio |
| `security_probe.py` | 31 de 31 |
| RustSec | 2 avisos, os 2 já aceitos (S13) |
| Roteiro com navegador real | 7 telas, todas como esperado |
