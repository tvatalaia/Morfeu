# Runbook — Morfeu

> Fase 6. O que fazer quando algo dá errado, do sintoma à solução. Primeiro o que a
> **operação** faz pelo painel; depois, se não resolver, o que a **engenharia** faz no
> servidor. Instalação e atualização estão no `DEPLOYMENT_GUIDE.md`; o significado de cada
> alarme, no `OBSERVABILITY.md`.

## Regra de ouro

**Canal no ar não se mexe sem necessidade.** O Morfeu já tenta resolver sozinho: reinicia
um canal que caiu (até 5 vezes em 10 min), religa uma saída que falhou a cada 30 s e
reconecta o SRT. Antes de agir, veja no detalhe do canal (seção **Eventos**) o que ele já
tentou.

## 1. Canal sem sinal (`ENTRADA_PERDIDA`)

O alarme abre em 1 s sem sinal e fecha sozinho com 2 s de sinal de volta.

**Operação:**
1. Abra o canal no **Mosaico** e veja **Sinal**: qual entrada, desde quando.
2. Entrada **SDI**: confira com o switcher se o sinal está saindo para aquela porta.
3. Entrada **SRT**: veja na tela do canal se o SRT conectou. Se não conectou, ligue para quem
   envia (externa, parceiro) e confirme o endereço, a porta e a senha.
4. Entrada **UDP**: confira com a engenharia se o multicast está chegando.

**Engenharia:**
- SDI: `BlackmagicFirmwareUpdater status`, cabo e porta certa (`decklink:<placa>:<porta>`).
- UDP: `sudo tcpdump -ni <interface-de-mídia> udp port <porta> -c 20` mostra se os pacotes
  chegam. Se não chegam: IGMP no switch ou o firewall (`sudo morfeuctl firewall mostrar`).

## 2. Canal em falha (`CANAL_FALHOU`)

O processo do canal caiu 5 vezes em 10 minutos e o sistema parou de tentar, para não ficar
derrubando o resto.

**Operação:** veja o motivo no topo do canal (ex.: "worker terminou pelo sinal 9" ou uma
mensagem de erro). Clique **Iniciar** uma vez. Se cair de novo, chame a engenharia: não
fique reiniciando.

**Engenharia:**
```bash
journalctl -u morfeu-api --since "-15 min" | grep <id-do-canal>
```
- Mensagem de hardware (DeckLink, GPU): veja a seção 7.
- Erro de configuração depois de uma mudança: no canal, **Editar**, desfaça a última
  mudança (a **Auditoria** mostra o antes e o depois) e **Iniciar**.

## 3. Uma saída parou (`SAIDA_FALHOU`)

O canal e as outras saídas continuam no ar. A saída com problema é religada a cada 30 s.

- **HLS**: quase sempre disco. Veja a seção 6.
- **UDP/RTP**: interface de rede errada ou sem link. Veja em **Sistema → Rede**.
- **SRT caller**: o destino não aceita. Ligue para quem recebe.

Quando a causa acaba, a saída volta sozinha e o alarme fecha.

## 4. SRT

| Alarme | Causa provável | O que fazer |
|---|---|---|
| `SRT_DESCONECTADO` | O outro lado caiu ou a rede caiu | Esperar a reconexão automática; se passar de 1 min, ligar para o outro lado |
| `SRT_FALHA_AUTENTICACAO` | Senha (passphrase) ou Stream ID diferente | Conferir com o outro lado e, se preciso, digitar de novo a senha combinada em **Editar → Geral e entrada** (ou **Saídas**). O painel não mostra a senha salva |
| `SRT_PERDA_ALTA` | Rede ruim (4G fraco, internet congestionada) | Aumentar a latência SRT do canal (ex.: de 800 para 2000 ms) em **Editar → Geral e entrada**; ou baixar a taxa |

## 5. Decoder / IRD

| Alarme | O que fazer |
|---|---|
| `BISS_CHAVE_INVALIDA` | Confirmar a chave com quem gera o sinal e corrigir em **Editar → Geral e entrada** |
| `CODEC_NAO_SUPORTADO` | O sinal recebido não é H.264, HEVC nem MPEG-2. Pedir ao outro lado para mudar |
| `TS_ERROS_CC` | Pacotes perdidos no caminho. Conferir a rede de mídia; em SRT, aumentar a latência |

## 6. Disco cheio (`DISCO_CHEIO`, `DISCO_HLS_CHEIO`)

O HLS se limpa sozinho (fica só o que a playlist usa). Disco cheio é quase sempre outra
coisa ocupando espaço.

```bash
df -h /var/lib/morfeu
sudo du -sh /var/lib/morfeu/* | sort -h
```
- `backup` grande: baixar `MORFEU_BACKUP_KEEP` no `/etc/morfeu/morfeu.env`.
- `hls` grande: saída HLS com muitos segmentos na playlist. Diminuir **Segmentos na
  playlist** em **Editar → Saídas**.
- Fora do Morfeu (logs, downloads): limpar com a TI.

**Não apague arquivos de `hls/` com canal no ar**: isso derruba a saída HLS (`SAIDA_FALHOU`).

## 7. Hardware (`HARDWARE_AUSENTE`, `TEMPERATURA_ALTA`)

- **DeckLink sumiu:** `BlackmagicFirmwareUpdater status`. Depois de atualizar o Desktop
  Video, é preciso reiniciar o servidor; programe com a operação.
- **GPU sumiu:** `nvidia-smi`. Se não responder: driver quebrado depois de atualização do
  Ubuntu → `sudo ubuntu-drivers install` e reiniciar.
- **Temperatura:** conferir ventilação do rack e filtros. Acima de 90 °C a GPU reduz a
  velocidade e os canais podem perder quadros.

## 8. Rede (`REDE_SEM_LINK`)

Uma interface marcada como **mídia** em **Sistema → Rede** ficou sem link.
1. Confira na tela qual interface e se a coluna **Link** mostra "Sem link".
2. Cabo, porta do switch, módulo SFP.
3. Se a interface foi trocada de propósito (placa nova com outro nome), ajuste os papéis em
   **Sistema → Rede** e as saídas que usavam a antiga.

## 9. Painel não abre

```bash
sudo morfeuctl estado
sudo systemctl status morfeu-api nginx
journalctl -u morfeu-api -n 50
```
- API parada: `sudo systemctl restart morfeu-api`. **Os canais continuam no ar** enquanto a
  API reinicia.
- nginx com erro: `sudo nginx -t` mostra a linha.
- Certificado vencido: `sudo morfeuctl estado` mostra a validade; renove com a TI e
  `sudo morfeuctl tls-instalar`.
- Bloqueado pelo firewall: teste de uma máquina da rede de gestão; revise `admin_v4`.

## 10. Acesso

| Situação | O que fazer |
|---|---|
| Usuário bloqueado (5 senhas erradas) | Espere 15 min, ou um Administrador usa **Usuários → Desbloquear** |
| Usuário esqueceu a senha | Administrador: **Usuários → Nova senha** gera uma temporária; a pessoa troca no primeiro acesso |
| Funcionário saiu | **Usuários → Remover**. As sessões dele caem na hora; a Auditoria guarda o que ele fez |
| Token de integração vazou | **Tokens → Revogar** e crie outro para a integração |

O sistema não deixa excluir nem rebaixar o último Administrador.

## 11. Voltar o banco de uma cópia

Use quando uma configuração foi perdida ou estragada e não dá para desfazer pelo painel.

```bash
ls -lt /var/lib/morfeu/backup/ | head
sudo morfeuctl restaurar /var/lib/morfeu/backup/morfeu-<data>.db
```
A API para, o banco volta e a API sobe de novo. Tudo o que foi feito depois daquela cópia se
perde, inclusive a auditoria do período. Registre o motivo fora do sistema.

**Servidor novo com o banco de outro:** copie também a `master.key` do servidor antigo para
`/etc/morfeu/master.key` (dono `root:morfeu`, modo `0640`) **antes** de restaurar. Sem ela,
os canais voltam, mas as chaves BISS e as senhas SRT precisam ser digitadas de novo.

## 12. Notificação não chega (`NOTIFICACAO_FALHOU`)

Em **Alarmes → aba Notificações**, veja a última entrega do destino e use **Testar**.
- Webhook: a URL responde de dentro do servidor? (`curl -sv <url>`). Endereços internos do
  próprio servidor são bloqueados de propósito.
- SNMP: o NMS está ouvindo na porta 162/UDP? A community ou o usuário v3 bate?

O alarme fecha sozinho na próxima entrega que der certo.

## 13. Antes de chamar o suporte

Junte:
- `sudo morfeuctl estado`;
- `journalctl -u morfeu-api --since "-1 h" > morfeu.log`;
- o nome do canal, o horário e a seção **Eventos** do canal (captura de tela).
