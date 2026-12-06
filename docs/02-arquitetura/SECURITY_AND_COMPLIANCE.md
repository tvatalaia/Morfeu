# SECURITY_AND_COMPLIANCE — Morfeu

> **Status:** Rascunho v0.1 — aguardando aprovação (Gate da Fase 2)
> Encarregado de dados (DPO) do Sistema Atalaia: **DPO@sisatalaia.com.br**

---

## 1. Modelo de ameaças (resumo)

| Ativo | Ameaça | Impacto | Controles principais |
|---|---|---|---|
| **Sinal no ar** | Alguém para um canal ou muda a configuração por engano ou de propósito | Tela preta, multa, prejuízo comercial | RBAC, canal protegido, confirmação por nome, auditoria, rollback automático |
| **Links de contribuição** | Interceptação ou uso indevido do sinal | Pirataria, vazamento de conteúdo | AES no SRT, BISS, Stream ID, lista de IPs permitidos |
| **Chaves BISS e passphrases SRT** | Vazamento pela interface, logs, backups ou banco | Perda da proteção do link | Cifragem em repouso, mascaramento, revelação auditada, nada em logs |
| **Interface e API** | Força bruta, sessão roubada, CSRF, injeção | Controle total do sistema | Argon2id, bloqueio, cookies seguros, CSRF, validação estrita, só na rede de gestão |
| **Portas SRT na internet** | Varredura, negação de serviço, conexões não autorizadas | Indisponibilidade do canal de externa | Passphrase obrigatória, lista de IPs, limite de conexões, firewall |
| **Servidor** | Exploração de dependência vulnerável | Comprometimento do host | Usuário sem privilégios, sandbox do systemd, atualização e auditoria de dependências |
| **Dados pessoais** | Uso indevido de nomes, e-mails, IPs | Infração à LGPD | Minimização, retenção, anonimização, controle de acesso |

---

## 2. Autenticação

| Item | Regra |
|---|---|
| Senhas | **Argon2id** (memória 64 MiB, 3 iterações, paralelismo 1; parâmetros revistos anualmente) |
| Política de senha | Mínimo de 12 caracteres, com letras, números e símbolo; verificada contra uma lista local das senhas mais vazadas; troca obrigatória no primeiro acesso |
| Bloqueio | 5 falhas em 10 min → 15 min de bloqueio da conta; 10 tentativas por minuto por IP no nginx |
| Sessão | Token aleatório de 256 bits no cookie `morfeu_session` (`HttpOnly`, `Secure`, `SameSite=Strict`, `Path=/`); no banco, só o hash SHA-256; expira após 12 h sem uso ou 7 dias no total; a troca de senha encerra as outras sessões |
| CSRF | Cookie `SameSite=Strict` **e** cabeçalho `X-Morfeu-CSRF` obrigatório em toda requisição que altera estado |
| Tokens de API | Formato `mf_<prefixo>_<segredo 256 bits>`; só o hash é guardado; exibido uma vez; validade opcional; revogação imediata |
| Mensagens de erro | Login inválido sempre devolve a mesma mensagem, sem revelar se o usuário existe |
| Futuro (Release 2) | Login pelo Google Workspace da emissora (OIDC) e segundo fator (TOTP) |

---

## 3. Autorização (RBAC)

Quatro perfis de pessoas e um de integração. Toda verificação acontece **na API**; a interface só esconde botões por conveniência.

| Permissão | Admin | Engenharia | Operador | Somente-leitura | Integração |
|---|:-:|:-:|:-:|:-:|:-:|
| `channel.read` (inclui preview e status) | ✅ | ✅ | ✅ | ✅ | ✅ |
| `channel.start_stop` | ✅ | ✅ | ✅ | ❌ | opcional |
| `channel.stop_protected` | ✅ | ✅ | ❌ | ❌ | ❌ |
| `channel.splice` | ✅ | ✅ | ✅ | ❌ | opcional |
| `channel.write` (criar, editar, excluir, saídas) | ✅ | ✅ | ❌ | ❌ | ❌ |
| `secret.reveal` | ✅ | ✅ | ❌ | ❌ | ❌ |
| `preset.write`, `slate.write`, `mux.write` | ✅ | ✅ | ❌ | ❌ | ❌ |
| `alarm.ack` | ✅ | ✅ | ✅ | ❌ | ❌ |
| `alarm.configure` | ✅ | ✅ | ❌ | ❌ | ❌ |
| `notification.configure` | ✅ | ❌ | ❌ | ❌ | ❌ |
| `user.manage`, `token.manage` | ✅ | ❌ | ❌ | ❌ | ❌ |
| `system.configure` (rede, ajustes) | ✅ | ❌ | ❌ | ❌ | ❌ |
| `audit.read` | ✅ | ❌ | ❌ | ❌ | ❌ |

- Tokens de integração recebem permissões explícitas no momento da criação (ex.: a Íris recebe `channel.read` e, se aprovado, `channel.start_stop`).
- **IDOR:** todos os recursos pertencem ao mesmo servidor e ao mesmo "inquilino", então o risco de um usuário acessar dados de outro é baixo. Mesmo assim, toda rota verifica a permissão **e** a existência do objeto (objetos excluídos devolvem 404).

---

## 4. Criptografia

### 4.1 Em trânsito

| Caminho | Proteção |
|---|---|
| Navegador e sistemas → servidor | **TLS 1.2+ (preferência TLS 1.3)** no nginx; HSTS; certificado da CA interna da emissora ou Let's Encrypt (se houver DNS público); HTTP redireciona para HTTPS |
| Links SRT | **AES-128/192/256** nativo do SRT; passphrase obrigatória em toda saída e entrada SRT exposta à internet (regra de validação) |
| TS em UDP/RTP | **BISS-1 ou BISS-E** opcional; TS sem criptografia só é permitido em interfaces marcadas como "mídia" (rede interna) |
| SNMP | v3 com autenticação SHA e privacidade AES recomendado; v2c permitido só na rede de gestão |
| Webhooks | HTTPS recomendado; corpo assinado com HMAC-SHA256 (`X-Morfeu-Signature`) |
| API ↔ workers | Socket Unix local com permissão `0600`, usuário `morfeu`; não sai do servidor |

### 4.2 Em repouso

| Dado | Proteção |
|---|---|
| Chaves BISS, passphrases SRT, credenciais SNMP, segredos de webhook | **AES-256-GCM** com nonce aleatório de 96 bits por cifragem, na tabela `secret`; a chave mestra fica fora do banco |
| Chave mestra | `/etc/morfeu/master.key` (`0400`, dono `morfeu`), gerada na instalação; quando houver TPM, protegida por credencial do systemd (`systemd-creds`). Rotação: nova versão de chave e recifragem em lote (`key_version`) |
| Senhas e tokens | Só hashes (Argon2id e SHA-256) |
| Configuração ativa dos workers | `/run` (memória), `0600`, apagada quando o canal para |
| Backups do banco | Contêm segredos cifrados, **sem** a chave mestra; a chave é guardada em local separado (cofre de senhas da TI) |
| Disco do servidor | Cifragem do disco (LUKS) **recomendada**, com desbloqueio por TPM para não exigir senha no boot |

### 4.3 Regras para segredos

1. Nunca aparecem em logs, mensagens de erro, auditoria, exportação de configuração ou resposta da API (sempre `{"set": true, "last4": "AB12"}`).
2. A revelação exige `secret.reveal`, é registrada na auditoria e mostra o valor uma única vez.
3. A exportação de configuração omite os segredos por padrão; a importação pede os segredos que faltarem.
4. Testes automatizados verificam que nenhum segredo de teste aparece em log ou resposta.

---

## 5. LGPD

### 5.1 Dados pessoais tratados

| Dado | Titular | Finalidade | Base legal (art. 7º da LGPD) | Retenção |
|---|---|---|---|---|
| Nome de usuário, nome de exibição, e-mail (opcional) | Funcionários | Controle de acesso | Execução de contrato de trabalho / legítimo interesse | Enquanto ativo + 30 dias; depois anonimizado |
| Hash de senha | Funcionários | Autenticação | Legítimo interesse (segurança) | Enquanto ativo |
| IP, navegador, data e hora de acesso e ações | Funcionários e sistemas | Auditoria e segurança do sinal no ar | Legítimo interesse (segurança e responsabilidade operacional) | 1 ano |
| IP de origem de conexões SRT | Técnicos de externa e parceiros | Segurança e diagnóstico do link | Legítimo interesse | 90 dias (`channel_event`) |

O Morfeu **não** trata dados de telespectadores nem armazena o conteúdo de vídeo (a gravação é função do Chronos).

### 5.2 Princípios aplicados

- **Minimização:** e-mail opcional; nenhum outro dado pessoal é pedido.
- **Transparência:** aviso na tela de login de que as ações são registradas para auditoria.
- **Direitos do titular:** o Admin pode exportar os registros de um usuário (`GET /audit?actor_id=`) e anonimizar contas excluídas. Pedidos de titulares são encaminhados ao DPO.
- **Segurança:** controles das §§2 a 4.
- **Incidentes:** procedimento no `RUNBOOK.md` (Fase 6), com comunicação ao DPO para avaliar a notificação à ANPD e aos titulares.
- **Registro de operações:** este documento serve de base para o registro de tratamento mantido pelo DPO.

---

## 6. OWASP Top 10 (2021)

| Risco | Como o Morfeu trata |
|---|---|
| **A01 Quebra de controle de acesso** | RBAC verificado em toda rota por um middleware único; testes automatizados de permissão para cada endpoint e cada perfil; negação por padrão |
| **A02 Falhas de criptografia** | TLS 1.2+, AES-256-GCM para segredos, Argon2id, nada sensível em URL (exceto o token do WebSocket para integrações, que é de uso restrito e aparece mascarado no log do nginx) |
| **A03 Injeção** | SQL só com consultas parametrizadas (`sqlx`, verificadas em tempo de compilação); **nenhum comando de shell montado com texto do usuário** — pipelines GStreamer são montados por API, nunca por string de `gst-launch`; `snmptrap` chamado com argumentos separados, sem shell; JSON validado contra esquema |
| **A04 Design inseguro** | Modelo de ameaças (§1); limites de taxa; confirmação de ações destrutivas; canais protegidos; o sinal no ar não depende da API |
| **A05 Configuração insegura** | Cabeçalhos de segurança no nginx (`Content-Security-Policy` restritiva, `X-Content-Type-Options`, `Referrer-Policy`, `frame-ancestors 'none'`); documentação da API só para usuários autenticados; mensagens de erro sem detalhes internos; configuração padrão segura (passphrase SRT obrigatória para portas expostas) |
| **A06 Componentes vulneráveis** | `cargo audit` e `cargo deny` (licenças e vulnerabilidades), `npm audit` na interface, SBOM (CycloneDX) a cada versão; acompanhamento de alertas do GStreamer, libsrt e nginx |
| **A07 Falhas de autenticação** | §2: Argon2id, bloqueio, sessões seguras, mensagens genéricas, troca obrigatória de senha |
| **A08 Integridade de software e dados** | Pacote `.deb` assinado; dependências com versão travada (`Cargo.lock`, `package-lock.json`); importação de configuração com simulação e validação; cadeia de hashes na auditoria |
| **A03 (CSV)** | A exportação da auditoria neutraliza fórmulas de planilha (campos iniciados por `=`, `+`, `-`, `@` recebem `'` na frente) |
| **A09 Falhas de log e monitoramento** | Auditoria completa (US-11.2); logs estruturados; alarmes para falhas de login em sequência e revelação de segredos |
| **A10 SSRF** | Destinos de webhook validados (só `http`/`https`); bloqueio de endereços de loopback e link-local por padrão; os destinos SRT e UDP são configuração de mídia (o propósito do sistema), restritos ao perfil Engenharia |

### 6.1 Upload de arquivos (slate)

- Só PNG, JPEG e WAV, verificados pelo conteúdo (não pela extensão); limite de 10 MB.
- A imagem é **decodificada e recodificada** pelo servidor antes de ser usada (remove metadados e conteúdo malicioso embutido).
- Arquivos gravados com nome gerado pelo sistema, fora da pasta servida pelo nginx.

---

## 7. Endurecimento do servidor

| Item | Configuração |
|---|---|
| Usuário | Serviços rodam como `morfeu` (sem shell, sem sudo), membro só dos grupos necessários para a DeckLink e a GPU (`video`, `render`) |
| systemd (API) | `NoNewPrivileges`, `ProtectSystem=strict`, `ProtectHome`, `PrivateTmp`, `ReadWritePaths` só para `/var/lib/morfeu` e `/run/morfeu`, `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6`, `SystemCallFilter=@system-service` |
| systemd (workers) | Mesmas restrições, mais `DeviceAllow` só para `/dev/blackmagic/*` e `/dev/nvidia*`; limite de memória por canal (`MemoryMax`); `CPUWeight` alto para mídia e baixo para a API |
| Firewall (nftables) | Entrada: 443 e 22 só da rede de gestão; portas SRT listener configuradas, com lista de IPs quando definida; IGMP e multicast só nas interfaces de mídia |
| SSH | Só por chave, sem login de root |
| Atualizações | Atualizações automáticas de segurança do Ubuntu, **sem reinício automático** (o reinício é planejado pela operação) |
| Relógio | chrony sincronizado; alarme se o desvio passar de 100 ms |

---

## 8. Gestão de segredos de infraestrutura

| Segredo | Onde fica | Quem tem acesso |
|---|---|---|
| Chave mestra do Morfeu | `/etc/morfeu/master.key` ou credencial systemd/TPM; cópia no cofre de senhas da TI | Admin de TI |
| Senha do Admin inicial | Definida no assistente; cofre da TI | Admin de TI |
| Chave privada TLS | `/etc/morfeu/tls/` (`0400`) | Root e nginx |
| Segredos de CI/CD (Fase 6) | GitHub Actions Secrets do repositório `tvatalaia/Morfeu` | Mantenedores do repositório |
| Credenciais de teste | Arquivos de exemplo do repositório (`.env.example`), **nunca** reais | — |

Nenhum segredo real é versionado no Git. Um verificador de segredos (`gitleaks`) roda na CI.

---

## 9. Conformidade de broadcast

| Item | Referência | Situação no MVP |
|---|---|---|
| Estrutura do TS | ISO/IEC 13818-1 e ETSI TR 101 290 (prioridades 1 e 2) | ✅ Testado com analisador |
| Perfis de vídeo e áudio para TV digital | ABNT NBR 15602 (H.264 e AAC/HE-AAC no ISDB-Tb) | ✅ Perfis disponíveis |
| Legenda oculta ISDB-Tb | ABNT NBR 15606-1 | ⏳ Release 2 (pré-requisito para multiprogramação) |
| Sinalização de breaks | ANSI/SCTE 35 e SCTE 104 | ✅ |
| Closed caption em SDI | SMPTE 334, CEA-608/708 | ✅ |
| Criptografia de contribuição | EBU Tech 3292 (BISS) e EBU R 139 | ✅ BISS-1 e BISS-E |
