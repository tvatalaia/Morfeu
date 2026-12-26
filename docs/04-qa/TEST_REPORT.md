# Relatório de testes — Morfeu (Fase 5)

> **Data:** 2026-12-08 · **Versão testada:** `main` após o Lote E, com as correções desta fase
> **Ambiente:** emulação (Ubuntu 24.04, 2 núcleos, 8 GB, sem GPU nem DeckLink). O que só o
> servidor prova está no roteiro `JANELA_SERVIDOR.md`.

## 1. Resumo

| Item | Resultado |
|---|---|
| Testes automatizados | **335 Rust + 25 web**, todos passando; clippy e oxlint sem avisos |
| Critérios de aceite das 25 histórias | 95 critérios: **77 ✅** em teste automatizado (4 deles fechados na Fase 6); 9 ✅ em emulação com conferência final no servidor; 8 🖥️ só no servidor; **1 ⚠️** (US-10.2: o aviso de reinício não estima os segundos) e **0 ❌** |
| Longa duração (60 min, quedas de SRT e morte de worker a cada 5 min) | **Passou.** 11 falhas provocadas, todas recuperadas sozinhas; 0 erros da API; os dois canais no ar no fim. Memória do decoder com observação (O1) |
| Carga | **Passou** depois de 2 correções: 30 clientes e 20 painéis por 60 s, 733 requisições/s, p95 68 ms, 0 erros; canais a ≥ 29,7 fps durante a carga |
| Segurança | Matriz de permissões (413 chamadas), 31 testes ativos, dependências (RustSec e npm): ver `SECURITY_AUDIT.md` |
| Defeitos achados nesta fase | **13 funcionais e 7 de segurança**, todos corrigidos (seção 6; os de segurança em `SECURITY_AUDIT.md`) |

Legenda das tabelas: ✅ coberto por teste automatizado · 🎬 conferido em demonstração gravada
(`DEMO_LOTE_*.md`) · 🖥️ depende do servidor (roteiro da janela) · ⚠️ atende em parte ·
❌ não atende (decisão pendente).

## 2. Rastreabilidade: critérios de aceite → testes

Os nomes são das funções de teste (`crates/**/tests/*.rs`, `crates/**/src/*.rs` e `web/src/**/*.test.ts*`).

### Épico 1 — Instalação

| Critério | Situação | Evidência |
|---|---|---|
| US-1.1 Sem usuários, só o assistente responde | ✅ | `antes_do_setup_so_o_assistente_responde`; `App.test` (servidor novo abre o assistente) |
| US-1.1 Assistente lista DeckLinks e GPUs | ✅ (Fase 6) · 🖥️ real | `assistente_mostra_o_hardware_encontrado_so_antes_de_concluir`, `nvidia_smi` (driver e NVENC), `Setup.test`. Placas reais: T5.14 |
| US-1.1 Senha pela política; assistente não volta | ✅ | `senha_fraca_no_setup_e_recusada_por_campo`, `setup_conclui_uma_vez_e_o_admin_entra_sem_trocar_senha` |
| US-1.1 Duas abas concluindo | ✅ | `duas_abas_concluindo_ao_mesmo_tempo_criam_um_admin_so` |
| US-1.1 Sem DeckLink/GPU: aviso e segue | ✅ | `sem_gpu_tudo_vai_para_a_cpu`, `retomada_no_boot_e_hardware_ausente` |
| US-1.2 Papéis das interfaces de rede | ✅ (Fase 6) | `lista_as_placas_com_estado_velocidade_e_papel`, `papeis_so_o_admin_muda_e_sempre_sobra_uma_de_gestao`, `saida_multicast_so_em_placa_de_midia`, `placa_de_midia_sem_link_abre_rede_sem_link`, `Network.test`, `ChannelEditor.test` (só interfaces de mídia) |

### Épico 2 — Encoder

| Critério | Situação | Evidência |
|---|---|---|
| US-2.1 Formato SDI detectado | 🖥️ | T4.10 (emulação usa fonte de teste) |
| US-2.1 Codec, perfil, nível, resolução, fps, CBR/VBR, GOP, B-frames, baixa latência | ✅ | `validation_tests` (18 testes de vídeo), `video_sai_em_high_4_2_0_progressivo`, `entrelacado_480i_sai_codificado_por_campos_e_conforme` |
| US-2.1 Valor fora da faixa: erro no campo | ✅ (Fase 6) | `ChannelEditor.test` ("valor fora da faixa mostra o erro no campo e desabilita o botão"), `validate_de_canal_existente_nao_acusa_conflito_com_ele_mesmo` |
| US-2.1 No ar em até 10 s, bitrate ±5 % | ✅ emulação · 🖥️ real | `ciclo_iniciar_no_ar_parar_com_confirmacao_e_excluir`, `taxa_do_ts_e_constante` |
| US-2.1 Porta SDI em uso aparece com o nome do canal | ✅ | `mesma_porta_sdi_em_dois_canais_conflita`; editor mostra "(usada por …)" |
| US-2.1 Mudança de formato com o canal no ar | 🖥️ | T4.9 |
| US-2.1 Sem sinal ao iniciar: `SEM_ENTRADA` com slate | ✅ | `inicio_sem_entrada_vai_para_sem_entrada_e_volta_com_o_sinal`, `queda_de_entrada_congela_vai_para_o_slate_e_volta_sem_quebrar_o_ts` |
| US-2.1 Sessões NVENC esgotadas | ✅ emulação · 🖥️ real | `limite_de_sessoes_nvenc_e_respeitado`, `sem_capacidade_o_inicio_e_recusado` |
| US-2.2 Até 8 faixas com pares, formato, bitrate, idioma, PID | ✅ | `mais_de_8_faixas_e_recusado`, `par_fora_de_1_a_8_idioma_invalido_e_par_repetido`, `he_aac_v1_e_v2_no_ar_com_o_plugin_fdkaac` |
| US-2.2 Medidores atualizados 5×/s | ✅ | Corrigido nesta fase (antes 1×/s): evento `channel.audio` a cada 200 ms. `websocket_entrega_o_estado_ao_vivo` (≥ 13 em 3 s), `Shell.test` |
| US-2.2 Dolby em pass-through intacto | 🖥️ | T7.4 |
| US-2.2 Silêncio, pass-through sem Dolby, bitrate inválido | ✅ · 🖥️ Dolby | `AUDIO_SILENCIO` não existia e foi feito nesta fase (`faixa_em_silencio_abre_e_fecha_audio_silencio`); `he_aac_v2_a_256_kbit_e_recusado`, `passthrough_nao_aceita_bitrate_e_usa_um_par`. `PASSTHROUGH_SEM_DOLBY` depende do Dolby real (T7.4) |
| US-2.3 Até 6 saídas | ✅ | `mais_de_6_saidas_e_nomes_repetidos_sao_recusados` |
| US-2.3 Saídas TS com o mesmo TS, sem recodificar | ✅ | `saidas_entram_e_saem_a_quente_sem_interromper_a_que_ja_estava_no_ar` |
| US-2.3 Saída com problema não afeta as outras | ✅ | `saida_travada_nao_segura_as_outras`, `destino_srt_cai_e_volta_com_alarme_sem_afetar_as_outras_saidas` |
| US-2.3 Adicionar/remover saída sem interromper as outras | ✅ | `saidas_entram_e_saem_com_o_canal_no_ar_sem_reiniciar` (agora também com SRT cifrado e BISS), `ChannelEditor.test` (editor aplica só a saída nova, a quente), longa duração |
| US-2.3 Conflito de multicast e de listener | ✅ | `dois_canais_no_mesmo_grupo_multicast_de_saida_conflitam`, `dois_listeners_srt_na_mesma_porta_conflitam` |
| US-2.4 Campos do TS e PIDs sugeridos | ✅ | `pids_sugeridos_nao_conflitam`, `canal_no_ar_gera_ts_conforme_com_programa_e_pids_configurados` |
| US-2.4 0 erros P1/P2, CBR, PCR ≤ 40 ms | ✅ emulação · 🖥️ real | `canal_no_ar_gera_ts_conforme…` (TSDuck), `taxa_do_ts_e_constante`, `matriz_do_mux_adr006_nao_trava_e_gera_ts_conforme` |
| US-2.4 PID duplicado, reservado, TS insuficiente | ✅ | `pid_duplicado_aponta_o_dono`, `pid_reservado_e_recusado`, `bitrate_de_ts_insuficiente_informa_o_minimo` |
| US-2.5 MPTS com PAT e PMTs | ✅ | `junta_dois_servicos_com_pids_deslocados`, `dois_canais_num_mpts_com_servico_mantido`, `mpts_com_remapeamento_saidas_protegidas_e_no_ar` |
| US-2.5 Membro sem entrada segue no mux | ✅ | `membro_parado_continua_listado`, `dois_canais_num_mpts_com_servico_mantido` |
| US-2.5 Remapeamento proposto e confirmado; soma acima da taxa | ✅ | `proposta_e_conferencia`, `mpts_com_remapeamento…`; 🎬 `DEMO_LOTE_E` passo 10 |

### Épico 3 — SRT

| Critério | Situação | Evidência |
|---|---|---|
| US-3.1 Modo, latência, passphrase, chave, Stream ID, overhead | ✅ | `srt_fora_das_faixas`, `passphrase_obrigatoria_em_ponta_exposta`, `saida_srt_caller_cifrada_entrega_ts_conforme_e_publica_estatisticas` |
| US-3.1 RTT, banda, perdidos, retransmitidos, descartados, estado | ✅ | `estatisticas_de_caller_e_de_listener`; tela do canal passou a mostrar tudo por saída nesta fase |
| US-3.1 IP do caller no log e na tela | ✅ | `saida_listener_confere_stream_id_registra_o_ip_e_recusa_segundo_caller`, `saida_srt_listener_registra_recusa_conexao_ip_e_alarme_no_status` |
| US-3.1 Reconexão com espera 1→30 s; passphrase errada; segundo caller; perda alta | ✅ | `espera_dobra_ate_30_s`, `passphrase_errada_no_destino_abre_falha_de_autenticacao`, `perda_alta_depois_de_10_s_e_fecha_com_histerese` |
| US-3.2 Externa no ar em até 3 s | ✅ emulação · 🖥️ 4G | `entrada_srt_listener_entra_no_ar_cai_para_o_slate_e_volta_sozinha`, `decoder_srt_recebe_a_externa_e_mostra_formato_e_origem` |
| US-3.2 IP, formato, bitrate e estatísticas no painel | ✅ | `decoder_srt_recebe_a_externa_e_mostra_formato_e_origem` |
| US-3.2 Stream ID diferente recusado | ✅ | `stream_id_errado_na_entrada_e_recusado` |
| US-3.2 Codec não suportado; queda com slate em 1 s; instabilidade | ✅ | `codec_nao_suportado_abre_alarme_e_mantem_o_slate`, `entrada_instavel_com_mais_de_5_quedas_por_minuto`; longa duração (seção 4) |

### Épico 4 — Decoder

| Critério | Situação | Evidência |
|---|---|---|
| US-4.1 Vídeo e áudio na porta SDI | 🖥️ | T7.6 (emulação grava a "saída SDI" em arquivo) |
| US-4.1 Escolha do serviço num MPTS | ✅ | `entrada_udp_mpts_decodifica_o_servico_escolhido` |
| US-4.1 Conversão de resolução e cadência | ✅ | `saida_1080i_entrelacada_a_partir_de_fonte_progressiva` |
| US-4.1 CC no VANC da saída | 🖥️ | `decoder_preserva_a_legenda_recebida` cobre até o elemento; VANC real no T10.5 |
| US-4.1 Congela e vai para o slate; erros de continuidade | ✅ | `entrada_srt_listener…cai_para_o_slate…`, `pacotes_perdidos_na_rede_contam_erros_de_continuidade` |
| US-4.2 Genlock e `REF_AUSENTE` | 🖥️ | T7.7 |

### Épico 5 — HLS

| Critério | Situação | Evidência |
|---|---|---|
| US-5.1 1 a 4 perfis, segmento 2–10 s | ✅ | `hls_sem_perfis_com_cinco_perfis_e_segmento_fora_da_faixa`, `hls_valido_com_tres_perfis` |
| US-5.1 Player abre e troca de perfil | ✅ emulação | `master_com_perfis_do_maior_para_o_menor`; 🎬 `DEMO_LOTE_B`; player do A8SE: 🖥️ |
| US-5.1 IDR alinhado nos perfis | ✅ | `hls_com_escada_alinhada_retencao_e_endlist_ao_parar`, `gop_de_um_segmento` |
| US-5.1 `ENDLIST` ao parar e retenção | ✅ | `hls_com_escada_alinhada_retencao_e_endlist_ao_parar`, `limpeza_mantem_so_o_que_a_playlist_cita` |
| US-5.1 Disco cheio; perfil maior que a origem; slate no HLS | ✅ | `politica_de_disco`, `hls_perfil_maior_que_a_origem_gera_so_aviso` |
| US-5.2 Integração lista canais e URLs; sem permissão, 403 | ✅ | `token_de_integracao_so_recebe_permissoes_permitidas`, `rbac_matrix.py` |

### Épico 6 — SCTE

| Critério | Situação | Evidência |
|---|---|---|
| US-6.1 SCTE-104 do VANC → `splice_insert` | ✅ tradução · 🖥️ VANC real | `traducao_para_splice_insert`, `pedido_de_break_em_mensagem_multipla`; T9.8 |
| US-6.1 IDR no ponto de corte | ✅ | `break_com_pts_no_idr_e_volta_automatica` |
| US-6.1 CUE-OUT/IN no HLS | ✅ | `hls_marca_cue_out_e_cue_in_nos_segmentos_do_corte`, `marcas_de_break_no_segmento_do_corte` |
| US-6.1 Registro do evento; 104 malformado; volta automática | ✅ | `break_scte35_pela_api_idempotente_com_volta_e_registro`, `mensagens_malformadas` |
| US-6.2 Break manual e pela API, idempotente, 403 sem permissão | ✅ | `break_scte35_pela_api_idempotente_com_volta_e_registro`, `canal_sem_scte_recusa_break`, `rbac_matrix.py` |

### Épico 7 — Legenda

| Critério | Situação | Evidência |
|---|---|---|
| US-7.1 CC no H.264 como SEI A/53 | ✅ emulação · 🖥️ real | `legenda_vai_no_ts_como_sei_a53`; T10.5 |
| US-7.1 WebVTT no HLS | ✅ | `hls_ganha_legendas_webvtt`, `webvtt_do_segmento_e_playlist_de_legendas` |
| US-7.1 Indicador CC e alarme `CC_AUSENTE` | ✅ | `presenca_e_alarme_cc_ausente`; 🎬 `DEMO_LOTE_E` passos 4–6 |
| US-7.1 Sem CC e alarme desligado; transcoder preserva | ✅ | `sem_repasse_a_legenda_nao_sai`, `transcoder_recodifica_e_preserva_legenda_e_scte` |

### Épico 8 — Criptografia

| Critério | Situação | Evidência |
|---|---|---|
| US-8.1 BISS-1 e BISS-E, PIDs escolhidos | ✅ | `saidas_biss_1_e_biss_e_que_o_tsduck_decifra`, `cifra_so_os_pids_pedidos_e_volta_igual` |
| US-8.1 IRD comercial decodifica | 🖥️ | T11.6 |
| US-8.1 Chave mascarada; revelar só A/E, auditado | ✅ | `segredos_nunca_aparecem_e_revelacao_e_auditada`, `security_probe.py` |
| US-8.1 Chave inválida; BISS em HLS indisponível | ✅ | `biss1_aceita_12_hex_e_recusa_outros`, `bisse_exige_16_hex_e_id` |
| US-8.2 Decifra na entrada; chave errada abre alarme | ✅ | `decoder_decifra_a_entrada_e_avisa_chave_errada` |
| US-8.3 Passphrase cifrada, nunca em log, export ou resposta | ✅ | `serializacao_nunca_contem_o_valor`, `exporta_sem_segredos_e_importa_com_simulacao`, `security_probe.py` (log e exportação) |

### Épico 9 — Monitoramento

| Critério | Situação | Evidência |
|---|---|---|
| US-9.1 Cartão com nome, tipo, estado, miniatura ≥ 1×/s, 2 medidores, bitrate, alarmes | ✅ | `Multiview.test`; miniatura passou de 2 s para 1 s nesta fase |
| US-9.1 Vermelho em até 2 s; alerta sonoro opcional | ✅ (Fase 6) | Estado pelo WebSocket em ~1 s (`websocket_entrega_o_estado_ao_vivo`); alerta sonoro opcional (`criticalAlert.test`) |
| US-9.1 Detalhe com preview, medidores, saídas e eventos | ✅ | 🎬 `DEMO_LOTE_E` (tela) |
| US-9.1 Sem conexão: faixa e reconexão | ✅ | `live.test` (reconecta depois de cair) |
| US-9.1 Preview até 5 % de CPU | 🖥️ | Medir no T1.10 |
| US-9.2 Severidade, limite e persistência por tipo | ✅ | `definicoes_alteram_severidade_e_desligam` |
| US-9.2 Trap v2c/v3 e webhook; notificação de limpeza | ✅ | `traps_snmp_v2c_e_v3`, `webhook_assinado_com_novas_tentativas_e_desistencia`; 🎬 `DEMO_LOTE_E` passo 6 |
| US-9.2 Histórico com início, fim e duração | ✅ | `historico_paginado_e_filtrado` |
| US-9.2 Intermitente; webhook fora do ar | ✅ | `alarme_piscando_vira_intermitente`, `pisca_vira_intermitente_e_para_de_notificar` |
| US-9.3 Indicadores e 24 h | ✅ emulação · 🖥️ GPU | `saude_do_servidor_e_historico_por_minuto`; T12.6 |
| US-9.3 Aviso de capacidade antes de salvar | ✅ | `validate_nao_salva_e_avisa_capacidade` |
| US-9.3 `/metrics` Prometheus | ✅ | `metrics_no_formato_prometheus` |

### Épico 10 — Operação

| Critério | Situação | Evidência |
|---|---|---|
| US-10.1 Salvar como preset; canal a partir dele; exportar/importar | ✅ | `preset_modelo_e_canal_a_partir_dele`, `exporta_sem_segredos_e_importa_com_simulacao` |
| US-10.1 Porta inexistente na importação; esquema mais novo | ✅ | `exporta_sem_segredos_e_importa_com_simulacao` |
| US-10.2 Parar pede o nome; protegido só E/A; encerra em 5 s | ✅ | `ciclo_iniciar_no_ar_parar_com_confirmacao_e_excluir`, `canal_protegido_so_engenharia_para`, `hls_entra_e_sai_a_quente_e_fecha_a_playlist` |
| US-10.2 Edição concorrente | ✅ | `patch_com_if_match_mantem_ou_troca_o_segredo`, `alterar_exige_if_match_e_detecta_edicao_concorrente` |
| US-10.2 Aviso de interrupção ao aplicar | ⚠️ | O painel avisa que aplicar reinicia o canal, sem estimar os segundos |
| US-10.3 Worker morre: volta em até 5 s com `CANAL_REINICIADO` | ✅ | `watchdog_reinicia_o_worker_que_morre`, `reinicio_e_falha_do_canal_viram_alarmes`; longa duração: volta em ~1,2 s |
| US-10.3 Reinício do servidor: canais voltam | ✅ emulação · 🖥️ | `retomada_no_boot_e_hardware_ausente` |
| US-10.3 5 falhas em 10 min: `FALHA` | ✅ | `watchdog_desiste_apos_o_limite_de_falhas`, `watchdog_desiste_na_quinta_falha_em_10_minutos` |
| US-10.4 Upload validado e redimensionado; slate em ≤ 1 s sem quebrar TS e HLS | ✅ | `slate_recodificado_tipos_recusados_e_em_uso`, `queda_de_entrada_congela_vai_para_o_slate_e_volta_sem_quebrar_o_ts` |

### Épico 11 — Acesso e auditoria

| Critério | Situação | Evidência |
|---|---|---|
| US-11.1 Troca de senha no 1º acesso | ✅ | `primeiro_acesso_exige_troca_de_senha` |
| US-11.1 Matriz de permissões | ✅ | `matriz_bate_com_o_documento_de_seguranca`, `perfis_somente_leitura_e_operador`, `rbac_matrix.py` (todas as rotas × todos os perfis) |
| US-11.1 Token com perfil, validade, exibido uma vez | ✅ | `token_aparece_uma_vez_funciona_sem_csrf_e_pode_ser_revogado`, `token_expirado_e_token_malformado_sao_recusados` |
| US-11.1 Bloqueio após 5 erros; último Admin | ✅ | `cinco_falhas_em_10_minutos_bloqueiam_por_15_minutos`, `ultimo_admin_nao_pode_ser_excluido_nem_rebaixado` |
| US-11.2 Registro com ator, IP, antes e depois, segredos mascarados | ✅ | `acoes_sao_registradas_com_ator_e_ip`, `mascara_segredos_em_qualquer_nivel`, `nenhuma_senha_vai_para_a_auditoria` |
| US-11.2 Filtro e CSV | ✅ | `exportacao_csv_com_cabecalho_e_campos_escapados` |
| US-11.2 Retenção | ✅ | `retencao_apaga_o_vencido_e_anonimiza` |

### Épico 12 — Transcoder

| Critério | Situação | Evidência |
|---|---|---|
| US-12.1 Mesmas opções do encoder | ✅ | `canal_transcoder_aceito_pela_api`; 🎬 `DEMO_LOTE_E` passo 11 |
| US-12.1 SCTE-35 preservado com PTS e IDR | ✅ | `transcoder_recodifica_e_preserva_legenda_e_scte` |
| US-12.1 CC preservado; desentrelaçamento | ✅ | `transcoder_recodifica_e_preserva_legenda_e_scte` |

## 3. Métricas do PRD (§4.1)

| Métrica | Meta | Emulação | Servidor |
|---|---|---|---|
| 4 canais HD com todas as saídas | GPU < 80 %, CPU < 70 % | Estimador: `quatro_canais_1080i_cabem_em_24_nucleos_mas_nao_em_16` | 🖥️ T1.10 |
| Latência do encoder | ≤ 150 ms | — | 🖥️ T1.8 |
| Glass-to-glass SRT na LAN | ≤ 400 ms | — | 🖥️ T1.8 |
| Reação à perda de entrada (slate) | ≤ 1 s | No worker: `queda_de_entrada_congela…` (dentro de 1 s). De ponta a ponta, pela API: 1,6 a 2,3 s até a API mostrar o decoder sem entrada (11 quedas). Inclui o tempo do SRT para notar a falta de pacotes e o status publicado 1×/s; a medida que vale é na saída SDI, no servidor (⚠️ até lá) | 🖥️ |
| Reconexão SRT | ≤ 5 s depois da rede voltar | ✅ 1,9 a 3,1 s depois do SRT voltar (6 quedas) | 🖥️ T6.8 |
| Boot até o canal no ar | ≤ 60 s | Canais retomados sozinhos (`retomada_no_boot_e_hardware_ausente`); tempo de boot não medido aqui | 🖥️ |
| TR 101 290 | 0 P1, 0 P2 | 0 e 0 (TSDuck, testes do encoder e MPTS) | 🖥️ |
| VMAF 1080i 12 Mbit/s | ≥ 90 | — | 🖥️ (material da emissora) |

## 4. Teste de longa duração

`scripts/qa/soak.py --duracao 3600 --intervalo 300`, com os binários finais desta fase, em
2026-12-08 das 00:01 às 01:02. Dois canais encadeados: encoder "Programa" (fonte de teste →
UDP, SRT caller cifrado e HLS) e decoder "Retorno" (SRT listener → SDI emulado). A cada 5 min,
uma falha, alternando entre derrubar a saída SRT do encoder por 20 s e matar o worker do
encoder com SIGKILL. Amostras a cada 15 s (231 no total). Dados brutos: `amostras.csv`,
`eventos.log` e `resumo.json`, em `docs/04-qa/dados/soak/`.

| Medida | Resultado |
|---|---|
| Falhas provocadas | 6 quedas de SRT e 5 mortes de worker; **todas recuperadas sem intervenção** |
| Decoder nota a queda do SRT | 1,6 a 2,3 s (estado `no_input`, slate no ar) |
| Decoder volta depois do SRT voltar | 1,9 a 3,1 s (meta ≤ 5 s) |
| Encoder de volta depois do SIGKILL | 1,22 a 1,23 s (meta ≤ 5 s), com `CANAL_REINICIADO` |
| API: `GET /channels` | p50 5,9 ms, p99 11,8 ms, 0 falhas |
| WebSocket | 43.557 mensagens, 0 reconexões, 34 de alarme |
| Alarmes abertos | `CANAL_REINICIADO`, `ENTRADA_PERDIDA` e `SRT_DESCONECTADO`, todos fechados no fim (sobrou 1 aberto, o último `CANAL_REINICIADO`, que fecha sozinho) |
| Descritores abertos | API 23 a 31 (fim 23); encoder 24; decoder 26 a 28: sem vazamento |
| Memória | API 32 → 34 MB; encoder 85 → 85 MB; **decoder 113 → 151 MB** (O1) |

**Primeira rodada (2026-12-07):** a primeira tentativa achou o defeito D4. Com o disco a 96 %,
a limpeza do HLS apagou um segmento que o `hlssink2` ainda acompanhava. O erro derrubou o
canal inteiro até o watchdog desistir (`FALHA`). Isso levou também ao D5 e ao D6.

**Observação O1 — memória do decoder.** O decoder cresce aos degraus de ~3 MB a cada
reconexão do SRT nos primeiros minutos e depois vai se firmando. Numa rodada extra de 15 min
com uma falha a cada 40 s, as últimas 5 reconexões somaram só 0,8 MB (estável em ~128 MB).
Na rodada de 60 min ainda subia devagar no fim (145 → 151 MB em 10 min). Não dá para
afirmar vazamento nem descartar em 1 hora. Fica no roteiro da janela (dia 4, item 4):
uma noite inteira com pelo menos 20 quedas.

A rodada extra também confirmou o limite do watchdog: com uma morte de worker a cada ~80 s,
a 5ª em 10 min deixou o encoder em `FALHA`, como manda a US-10.3.

## 5. Teste de carga

`scripts/qa/load.py --duracao 60`, binários de depuração, 2 núcleos.

**Capacidade.** Canais encoder de 640×360 ligados um a um até o servidor recusar. O 3º foi
recusado por CPU: o estimador previu ~0,5 núcleo por canal, contra 0,15 a 0,16 medido (média
de 20 s), com 30 fps e 0 quadros perdidos.

**Observação O2 — estimador conservador.** Nesta máquina o estimador sobra ~3×. Errar para
cima é o lado seguro, porque recusa antes de sobrecarregar. Mas pode recusar um 4º canal HD
que caberia. A calibração com NVENC e DeckLink reais entra no T1.10.

**API e painéis.** Com os 2 canais no ar: 30 clientes pedindo `GET /channels` e
`GET /alarms/active` sem parar, e 20 painéis no WebSocket.

| Medida | 1ª rodada | Depois das correções |
|---|---|---|
| Requisições | 51.098 (852/s) | 43.980 (733/s) |
| Latência p50 / p95 / p99 | 30 / 82 / 114 ms | 40 / 68 / 85 ms |
| Erros | **50.533 (429)** | **0** |
| fps dos canais durante a carga | não medido (o próprio teste levou 429) | 29,7 a 30,0 |
| Painéis WebSocket | 20 de 20, ~733 mensagens cada | 20 de 20, 734 cada |

A primeira rodada achou dois defeitos de limite:

- **D11.** O limite de 300 requisições por minuto por usuário contava as leituras do painel.
  O multiview pede uma miniatura por canal por segundo, então um operador com 5 ou mais canais
  na tela já passava do limite. O nginx (10 por segundo por IP) fazia o mesmo com várias telas
  atrás de um IP.
- **D12.** O limite de conexões WebSocket por usuário do `API_SPEC.md` não existia.

## 6. Defeitos achados nesta fase

| # | Defeito | Como apareceu | Correção | Teste novo |
|---|---|---|---|---|
| D1 | `GET` de uma saída seguido de `PATCH` com o mesmo corpo dava 422 (`url` e `status` são só de leitura) | Rastreabilidade (US-2.3) | Campos só de leitura ignorados na entrada | `saida_lida_da_api_volta_sem_erro_e_sem_os_campos_de_leitura`, `patch_com_if_match_mantem_ou_troca_o_segredo` |
| D2 | Saída SRT cifrada ou com BISS adicionada a quente era recusada pelo worker (`OUTPUT_REJECTED`). Um teste antigo dava esse erro como esperado | Rastreabilidade (US-2.3, US-8.1) | Comandos `AddOutput`/`UpdateOutput` levam os segredos da saída | `saidas_entram_e_saem_com_o_canal_no_ar_sem_reiniciar` (SRT cifrado e BISS) |
| D3 | O editor dizia aplicar as saídas a quente, mas regravava o canal inteiro e o reiniciava | Rastreabilidade (US-2.3) | Editor usa as rotas por saída com o canal no ar | `ChannelEditor.test`, `channelForm.test` (`planOutputs`) |
| D4 | Limpeza do HLS apagava segmento ainda usado pelo `hlssink2`: erro fatal, canal em `FALHA` | Longa duração, 1ª rodada | Limpeza mantém o que o `hlssink2` acompanha (`max-files` = playlist + 3) | `limpeza_mantem_so_o_que_a_playlist_cita` |
| D5 | Erro dentro de uma saída derrubava o canal e as outras saídas | Longa duração, 1ª rodada | A saída com erro sai sozinha, abre `SAIDA_FALHOU` e tenta de novo a cada 30 s | `hls_com_erro_para_so_a_saida_e_o_canal_segue_no_ar` |
| D6 | Erros tardios de saídas já removidas eram tratados como fatais | Longa duração, 1ª rodada | Erro de elemento fora do pipeline é ignorado | Idem D5 |
| D7 | Medidores de áudio atualizados 1×/s; a US-2.2 pede 5×/s | Rastreabilidade | Evento `channel.audio` a cada 200 ms | `websocket_entrega_o_estado_ao_vivo`, `Shell.test` |
| D8 | Alarme `AUDIO_SILENCIO` (US-2.2) não existia | Rastreabilidade | Detecção no worker e migration 0006 | `faixa_em_silencio_abre_e_fecha_audio_silencio` |
| D9 | Tela do canal sem as estatísticas SRT completas por saída (US-3.1) | Rastreabilidade | Tela mostra RTT, banda, perdidos, retransmitidos, descartados e estado por saída e na entrada | — (tela; entra na próxima demonstração) |
| D10 | Miniatura do multiview a cada 2 s; a US-9.1 pede ≥ 1×/s | Rastreabilidade | 1 s | `Multiview.test` |
| D11 | Limite de requisições travava o multiview com 5 ou mais canais | Carga | Limite conta escritas e tokens; nginx 30/s por IP e zona própria para miniaturas | `limite_de_requisicoes_vale_para_escritas_e_tokens_mas_nao_para_leitura_do_painel`, `packaging.rs` |
| D12 | Limite de conexões WebSocket por usuário não existia | Carga | 20 por usuário; a 21ª recebe 429 | `websocket_limita_conexoes_por_usuario` |
| D13 | Motivo do reinício mostrava a primeira linha do log do worker ("iniciando") em vez do sinal | Longa duração | Motivo diz o sinal (ex.: "worker terminou pelo sinal 9 (SIGKILL)") | `watchdog_desiste_apos_o_limite_de_falhas` |
| S1–S6, S15 | Segurança: `serde_json`, DNS rebinding, SQLite, `Origin` no WebSocket, IPv6 no webhook, 413, limite de WebSocket | Auditoria | Ver `SECURITY_AUDIT.md` | Ver `SECURITY_AUDIT.md` |

## 7. Lacunas que ficam (decisão do usuário)

| Lacuna | Proposta |
|---|---|
| US-1.2, US-9.1, US-2.1, US-1.1 | **Feitas na Fase 6** (2026-12-09), por decisão do usuário |
| O1 memória do decoder | Noite inteira com quedas no servidor (roteiro, dia 4, item 4) |
| O2 estimador de capacidade conservador | Calibrar com NVENC e DeckLink no T1.10 |
| Quadros perdidos | `dropped_frames` sai sempre 0: a contagem real vem da DeckLink e entra no T4.10 |
| Alarmes que só o servidor dispara | `FORMATO_INCOMPATIVEL` (T4.9), `PASSTHROUGH_SEM_DOLBY` (T7.4) e `REF_AUSENTE` (T7.7) estão nas regras mas nenhum código os abre ainda; `REDE_SEM_LINK` passou a existir na Fase 6 (US-1.2) |

## 8. Lote F — saída no padrão da tabela do mux Hitachi (ADR-007)

> **Data:** 2026-12-22 · emulação (mesmo ambiente). Conferência contra o backup
> `docs/04-qa/mux-hitachi/backup_Mux_Princ_161226.xml` com `scripts/qa/confere_isdb.py`.

| Item | Resultado | Evidência |
|---|---|---|
| F1 PMT igual à tabela (PIDs, `stream_type`, component tags, sem "HDMV") | ✅ | `pmt_segue_a_tabela_da_hitachi`, `servico_hd_sai_igual_a_tabela_da_hitachi` |
| F2 PCR em PID próprio (768/512), no lugar e com o valor do PCR do vídeo | ✅ intervalo 32–35 ms, jitter < 1 µs | `pcr_sai_no_pid_proprio_no_lugar_e_com_o_valor_do_pcr_do_video` |
| F3 Áudio AAC em LATM (`stream_type` 0x11) | ✅ todo quadro LATM válido | `adts_vira_loas…`, `audio_sai_em_latm_sem_mudar_o_tamanho_do_ts` |
| F4 Conferência automática com a tabela | ✅ | `scripts/qa/confere_isdb.py` (sai com 1 se houver diferença) |
| F5 Legenda ABNT NBR 15606-1 em PID próprio (278 tag 0x30 no HD; 530 tag 0x87 no 1SEG), gerada do CC1 que chega no SDI | ✅ em emulação; ⏳ confirmação com captura do ar | `cc_da_sei_a53_sai_com_o_pts_do_quadro`, `legenda_abnt_sai_no_pid_proprio_e_entra_na_pmt`, `legenda_do_sdi_sai_em_abnt_no_pid_278`, `legenda_abnt_precisa_do_cc_de_entrada_e_de_pid_e_tag_livres` |
| TR 101 290 com legenda | ✅ prioridades 1 e 2 sem erro (gestão da legenda a cada 0,5 s para o PID nunca passar 700 ms sem PTS) | `legenda_do_sdi_sai_em_abnt_no_pid_278` |

**Decodificador de referência.** Os PES de legenda tirados do TS real do Morfeu foram lidos
pela libaribcaption (decodificador ARIB/ABNT de código aberto, usado pelo FFmpeg e pelo
mpv). Ela reconheceu idioma "por", tela 960x540 (HD) e 320x180 (1SEG), os acentos do
português ("Atenção", "às") e as linhas centralizadas na parte de baixo da tela.

**O que ainda precisa da captura do ar** (`tstables --brazil` na saída da Hitachi):
- o valor inicial do CRC-16 do grupo de dados (usamos 0; a libaribcaption não confere o CRC);
- o modo de exibição (DMF) e o formato que a emissora usa hoje na gestão da legenda.

**Defeito achado:** três testes (`falha_deterministica…` e `apply_rejeitado…` na API,
`configuracoes_ainda_nao_suportadas_dao_erro_claro` no worker) usavam
"PCR em PID próprio" como exemplo de configuração que o worker recusa. O F2 passou a aceitar
isso, e os testes falhavam desde então. Agora usam pass-through de áudio sem DeckLink.

**Suíte após o F5:** 359 testes Rust e 37 web, todos passando; clippy e oxlint sem avisos.

## 9. Lote G — MPTS com tabela de PIDs (ADR-008)

> **Data:** 2026-12-22 · emulação. Referência: catálogo do ISMUX-004 e o backup do mux
> principal (`docs/04-qa/mux-hitachi/backup_Mux_Princ_161226.xml`).

| Item | Resultado | Evidência |
|---|---|---|
| G1 Filtro e remapeamento por canal (até 40 PIDs, component tag) | ✅ | `tabela_de_pids_filtra_remapeia_e_poe_as_tags`, `conferencia_da_tabela_de_pids`, `mpts_com_tabela_de_pids_previa_edicao_e_no_ar` |
| G2 Tabelas editáveis (TSID, ONID, versões PAT/PMT/SDT, nome e tipo de serviço) e SDT | ✅ | mesmos testes; `sem_nome_de_servico_nao_sai_sdt` |
| G2 Prévia ao vivo e conflitos antes de gravar | ✅ | `POST /muxes/preview` no teste da API; `Mpts.test.tsx` |
| G2 Edição no ar | ✅ o MPTS volta com a tabela nova em menos de 5 s | `mpts_com_tabela_de_pids_previa_edicao_e_no_ar` |
| G3 Importação do backup da Hitachi | ✅ lê os 2 serviços, PIDs, tags, Network ID 2305 e versões 8 | `le_o_backup_da_tv_atalaia`, `importa_o_backup_da_hitachi`, `muxTable.test.ts`, `ChannelEditor.test.tsx` |
| Tela no computador e no celular | ✅ | `docs/04-qa/img/telas/30` a `35` (`scripts/tour-mpts-tabela.py`) |

**Conferência independente (TSDuck 3.45)** do TS real do MPTS montado com a tabela da Hitachi
(HD 8224 e 1SEG 8248): `tstables --brazil` lê a PAT (TSID 2305, versão 8, PMTs 257 e 8136),
a SDT (versão 8, "TV Atalaia HD" como TV e "TV Atalaia 1SEG" como serviço de dados, ONID 2305)
e as duas PMTs (PIDs 273/274 e 641/643, tags 0x00/0x10 e 0x81/0x83). `tsanalyze`: nenhum PID
sem referência; `tsp -P continuity`: nenhuma descontinuidade.

**Defeitos achados e corrigidos:**
- **PAT vazia no início, com a versão da tabela.** As primeiras PATs saíam antes de o mux
  conhecer as PMTs dos canais, com o mesmo número de versão das completas. Um receptor que
  guarda a tabela pela versão podia ficar com a vazia. Agora a PAT espera todos os serviços
  (até 3 s) e, se a lista mudar depois, a versão sobe (`pat_espera_os_servicos_e_muda_de_versao_se_a_lista_mudar`).
- **Tabela no celular vazava da tela** (o `fieldset` não encolhe abaixo do conteúdo). Corrigido
  e conferido nas imagens 34 e 35.
- No teste de edição no ar, o runtime de uma thread impedia o supervisor de iniciar o
  processo novo (defeito do teste, não do produto); o teste roda com várias threads.

**Suíte após o Lote G:** 367 testes Rust e 47 web, todos passando; clippy e oxlint sem avisos.

## 10. Re-mux BTS — H1 (ADR-009)

> **Data:** 2026-12-26 · emulação. BTS de teste montado como o da emissora (modo 3, guarda
> 1/16, 4352 pacotes por quadro, camada A 1 segmento QPSK 2/3 com 64 pacotes por quadro,
> camada B 12 segmentos 16QAM 3/4 com 1728, IIP a cada quadro e a NIT do backup da Hitachi).

| Item | Resultado | Evidência |
|---|---|---|
| Paridade RS (204,196) igual à conta do Chronos | ✅ | `paridade_rs_fecha_as_sindromes` |
| Frequência pelo canal (canal 35 = 599,142857 MHz, como na NIT da Hitachi) | ✅ | `frequencia_do_canal_como_na_nit_da_hitachi` |
| NIT do novo canal muda só o pedido; sem pedido sai idêntica | ✅ | `nit_do_novo_canal_muda_so_o_pedido` |
| Só a NIT muda; camada, contador TSP, flags e paridade de todos os pacotes certos | ✅ | `remux_troca_a_nit_e_nao_mexe_em_mais_nada` |
| NIT maior usa os nulos da mesma camada, nunca os de camada 0 | ✅ | `nit_maior_usa_os_nulos_da_mesma_camada_e_nunca_os_de_camada_zero` |
| Processo de ponta a ponta por UDP, com e sem RTP, sem perder pacote | ✅ | `crates/morfeu-worker/tests/remux.rs` |
| API: criar, validar, permissões, no ar, de/para no relatório, editar no ar, remover, auditoria | ✅ | `crates/morfeu-api/tests/remux.rs` |
| Tela no computador e no celular | ✅ | `docs/04-qa/img/telas/40` a `43` (`scripts/tour-remux.py`); `Remux.test.tsx`, `remuxForm.test.ts` |

**Conferência independente** (40 quadros, 174.080 pacotes, entrada e saída gravadas pelo
exemplo `bts_remux`):
- TSDuck 3.45, `tsp --format RS204 -P isdbinfo --iip --continuity`: saída **idêntica** à da
  entrada (40 IIPs nas mesmas posições, TMCC igual).
- TSDuck, `tables --brazil` no PID 16 (0x0010): a frequência passa de 599.142.857 Hz para
  521.142.857 Hz (canal 22); guarda e modo iguais.
- Analisador de BTS do Chronos (`servidor/chronos/bts.py`): entrada e saída com o mesmo
  resultado (contador TSP 100%, 40 quadros de 4352 pacotes, paridade confere, camadas A 0,441
  Mb/s e B 11,89 Mb/s, IIP igual, sem erro de continuidade).
- No painel, o re-mux no ar recebe e entrega 32,51 Mb/s (a taxa do BTS).

**Achado no sinal de teste** (não no re-mux): na primeira versão o IIP de teste não contava a
continuidade e a camada B levava mais pacotes que a capacidade do TMCC. Corrigido para o
sinal de teste ser fiel (base do H2).

**Suíte após o H1:** 381 testes Rust e 51 web, todos passando; clippy e oxlint sem avisos.

## 11. Re-mux BTS — H2: modulação e camadas (ADR-009)

> **Data:** 2026-12-26 · emulação. Mesmo BTS de teste do H1, agora com PCR no PID 273 (0x0111).

| Item | Resultado | Evidência |
|---|---|---|
| Capacidade pela norma bate com o sinal de hoje (A 64 e B 1728 pacotes por quadro) | ✅ | `capacidade_pela_norma_bate_com_o_sinal_de_hoje` |
| Validação da transmissão (13 segmentos, entrelaçamento do modo, origem, 1SEG) | ✅ | `conferencia_da_transmissao` |
| Quadro com a capacidade de cada camada e o IIP; IIP gerado e lido de volta | ✅ | `quadro_tem_a_capacidade_de_cada_camada_e_o_iip`, `iip_gerado_e_lido_de_volta` |
| Mesma transmissão remontada leva todo o conteúdo e o PCR bate | ✅ | `mesma_transmissao_remontada_leva_todo_o_conteudo_e_o_pcr_bate` |
| Modulação maior cabe; menor descarta e conta | ✅ | `modulacao_maior_cabe_e_menor_descarta_e_avisa` |
| Camada da entrada vai para outra camada ou fica de fora | ✅ | `camada_da_entrada_pode_ir_para_outra_ou_ficar_de_fora` |
| NIT com modo, guarda e modulação novos | ✅ | `nit_leva_modo_guarda_e_modulacao_da_transmissao_nova` |
| Processo em tempo real: saída a 32,5 Mb/s (±5%), B com 2592 posições por quadro (64QAM 3/4), conteúdo de B inteiro e na ordem | ✅ | `transmissao_nova_remonta_o_bts_no_relogio_proprio` |
| API: validação, TMCC que chega no relatório, recusa `DOES_NOT_FIT` com as taxas, remontagem no ar, `null` volta ao H1 | ✅ | `transmissao_nova_pela_api_valida_confere_capacidade_e_remonta` |
| Tela: capacidade ao vivo, aviso de excesso, 13 segmentos, copiar o que chega, uso por camada | ✅ | `Remux.test.tsx`, `remuxForm.test.ts`; imagens `44` a `47` (computador e celular) |

**Conferência independente** (exemplo `bts_rebuild`: 40 quadros, B em 64QAM 3/4, canal 22):
- TSDuck 3.45, `isdbinfo --iip`: modo 3, guarda 1/16, A QPSK 2/3 1 segmento, **B 64QAM 3/4**
  12 segmentos, C sem uso; atual = próximo; sem erro de continuidade.
- TSDuck, `tables --brazil`: frequência 521.142.857 Hz, guarda 1/16, modo 8k,
  `transmission_type_info` 0x2F (A QPSK) e **0x4F (B 64QAM)**.
- TSDuck, `pcrverify --jitter-max 50` (taxa de 188 bytes equivalente): **1.803 PCR, todos
  dentro de 50 µs**.
- Analisador do Chronos: contador TSP 100%, 40 quadros de 4352, paridade confere, IIP com B
  64QAM e **B a 17,84 Mb/s**, quadro confere, sem erro de continuidade.

**Achados na implementação:** (1) a leitura do UDP esperava dentro das travas e derrubava a
entrada; (2) sem otimização, a paridade RS de cada pacote não acompanhava 32,5 Mb/s nos
testes: núcleo e processo passam a compilar otimizados também em desenvolvimento.

**Ponto em aberto:** comparar o arranjo das camadas no quadro e o ponteiro do IIP com uma
captura do BTS real da Hitachi.

**Suíte após o H2:** 391 testes Rust e 57 web, todos passando; clippy e oxlint sem avisos.

## 12. Re-mux BTS — H3: SRT até a retransmissora e Morfeu Edge (ADR-009)

> **Data:** 2026-12-26 · emulação (localhost). O "transmissor" é um socket UDP.

| Item | Resultado | Evidência |
|---|---|---|
| Enlace perdendo **2% dos pacotes SRT** (1 em 50, só dados): BTS inteiro, na ordem, no transmissor; 0 saltos do contador TSP; recuperados > 0 e não recuperados = 0 | ✅ | `crates/morfeu-worker/tests/edge.rs` |
| Datagramas de 7 pacotes de 204 bytes para o transmissor | ✅ | idem |
| Contador TSP acusa só o que faltou (inclusive na virada do quadro) | ✅ | `contador_tsp_acusa_so_o_que_faltou` |
| Contadores SRT somam as sessões; perda do intervalo | ✅ | `contadores_somam_as_sessoes_e_a_perda_e_do_intervalo` |
| API com Edge de verdade (processo `morfeu-worker edge`): validação (senha curta, senha exigida, endereço do status), senha mascarada e fora da auditoria, SRT conectado, estado da retransmissora no painel; Edge some → `REMUX_RETRANSMISSORA_SEM_RESPOSTA` e `REMUX_SRT_DESCONECTADO`; volta para UDP apaga a senha | ✅ | `saida_srt_ate_o_edge_com_estado_da_retransmissora_e_alarmes` |
| Condições dos alarmes (sem entrada, SRT caído, perda não recuperada, Edge sem resposta) | ✅ | `condicoes_do_re_mux_no_ar` |
| Tela: saída SRT, senha salva mantida, status do Edge, tabela do enlace | ✅ | `Remux.test.tsx`, `remuxForm.test.ts`; imagens `48` a `51` (computador e celular) |
| Pacote `morfeu-edge` montado (amd64 aqui; arm64 no NanoPi pelo mesmo script) | ✅ | `scripts/build-edge-deb.sh` |

**Achado:** um teste que falhasse deixava o processo do Edge vivo e prendia a saída do
`cargo test`; o processo filho agora morre junto com o teste.

**Defeito anterior achado nesta rodada e corrigido:** parar o canal às vezes travava. O EOS
ficava preso numa consulta serializada entre o `fallbackswitch` e as filas, segurando a
trava de estado do pipeline. Reproduzia na versão de antes do H3, 1 vez em 2 ou 3. Agora o
EOS vai numa linha à parte com prazo (5 s); preso, o canal encerra sem esperar o pipeline.
Em 16 rodadas dos testes `scte` depois da correção, todas terminaram (o caso preso apareceu
em 4 das 8 rodadas com saída visível e foi tratado).

**Suíte após o H3 e a correção:** 396 testes Rust e 59 web, todos passando; clippy e oxlint
sem avisos.

**Fica para o campo (H5):** ritmo da entrega no NanoPi R5S por horas, com o Teletronix na
entrada BTS Ethernet, e o enlace real (VPN/internet) com a latência escolhida.
