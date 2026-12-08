# Janela de testes no servidor — roteiro

> Fase 5 (QA). Tudo o que o desenvolvimento em emulação não consegue provar, numa
> sequência só, para quando o servidor de referência (PRD §10.2) estiver montado.
> Cada bloco tem o que preparar, o passo a passo, o critério de aceite e quem precisa
> estar junto. Tempo total estimado: **4 a 5 dias úteis**, contando ajustes.

## Antes da janela

| Item | Responsável | Pronto? |
|---|---|---|
| Servidor com Ubuntu 24.04, 16+ núcleos, 32 GB, DeckLink Quad 2 (ou 8K Pro), GPU NVIDIA profissional (RTX A2000/A4000 ou L4) | TI / Engenharia | ☐ |
| Duas redes ligadas: gestão e mídia (multicast liberado no switch de mídia, IGMP snooping) | TI | ☐ |
| Gerador de sinal SDI com claquete de vídeo e áudio (ou saída de programa do switcher) | Engenharia | ☐ |
| Sinal SDI com closed caption real (saída do legendador) e com SCTE-104 do playout | Engenharia | ☐ |
| Referência (black burst ou tri-level) chegando na DeckLink | Engenharia | ☐ |
| IRD comercial da emissora (para BISS) e o analisador de TS (TSDuck no próprio servidor serve) | Engenharia | ☐ |
| Kit de externa com SRT por 4G/5G | Jornalismo / Engenharia | ☐ |
| Certificado da CA interna, e-mail da engenharia, redes para o `nftables.nft`, PEN da IANA (ou manter o de teste) | TI | ☐ |
| Liberação do Jurídico para o HE-AAC (sem ela, o pacote sai só com AAC-LC) | Jurídico | ☐ |

## Dia 1 — Instalação e hardware (T1.6, T1.7, T5.14, T12.6)

1. Instalar o driver NVIDIA, o Desktop Video e conferir com `nvidia-smi` e `BlackmagicFirmwareUpdater status`.
2. `sudo apt install ./morfeu_<versão>_amd64.deb`; abrir `https://<servidor>/` e passar pelo assistente.
3. `morfeu-worker check`: **nenhum elemento ausente** (`nvh264enc`, `nvh265enc`, `decklinkvideosrc`, `decklinkvideosink`…).
4. Conferir em `/proc/devices` os nomes que a unidade libera (`DeviceAllow=char-blackmagic`, `char-nvidia-*`); ajustar a unidade se a DeckLink ou a NVIDIA usarem outro nome. Rodar `systemd-analyze security morfeu-api` (meta: até 2,0).
5. **T1.7:** medir quantas sessões NVENC simultâneas a GPU aceita e se o NVENC codifica entrelaçado; registrar no ADR-005. O estimador de capacidade (`morfeu_core::capacity`) usa esses números.
6. **T5.14:** ativar `morfeu-worker@.service` com a regra polkit; conferir que `systemctl stop morfeu-api` não derruba os canais.
7. **T12.6:** tela Sistema com CPU, GPU, NVENC, temperatura e rede reais; histórico de 24 h enchendo.

**Aceite:** check sem ausências; portas SDI listadas na tela; saúde com valores reais.

## Dia 2 — Encoder e decoder com sinal real (T4.9, T4.10, T7.4, T7.6, T7.7, T1.8)

1. **T4.10:** canal encoder 1080i59.94 H.264 12 Mbit/s com áudio embutido (pares 1 e 2), saída UDP multicast. Analisar com `tsp -I ip … -P continuity -P pcrverify -P tables` e um analisador TR 101 290: **0 erros P1 e P2**, PCR ≤ 40 ms, bitrate ±5 %.
2. **T4.9:** trocar o formato na fonte (1080i → 720p) com o canal no ar: o canal se reconfigura (auto-formato) ou abre `FORMATO_INCOMPATIVEL`.
3. **T7.6:** decoder SRT → SDI na DeckLink, com áudio embutido; o switcher recebe.
4. **T7.4:** fonte com Dolby (SMPTE 337) em pass-through: chega intacto no decoder de referência.
5. **T7.7:** genlock ligado com referência: "Ref: travado"; tirar a referência: `REF_AUSENTE`.
6. **T1.8:** latência glass-to-glass SDI → SRT (LAN, latência SRT 120 ms) → SDI com claquete: **≤ 400 ms**. Medir também SDI → rede no modo baixa latência: **≤ 150 ms**.
7. Perda de entrada no encoder (tirar o cabo SDI): slate em **≤ 1 s**, TS sem quebra.

## Dia 3 — Legenda, SCTE e BISS (T1.9, T9.8, T10.5, T11.6)

1. **T1.9/T10.5:** SDI com CC 608/708 real → TS: decoder de referência mostra a legenda; HLS com WebVTT sincronizado (±200 ms).
2. **T9.8:** playout manda SCTE-104 pelo SDI → `splice_insert` no TS com PTS no quadro (±1) e IDR no corte; `#EXT-X-CUE-OUT/IN` no HLS.
3. **T11.6:** saída BISS-1 e BISS-E para o IRD comercial: decodifica normalmente. Chave errada no IRD: não decodifica.

## Dia 4 — Externa e carga (T6.8, T1.10)

1. **T6.8:** kit de externa por 4G/5G → SRT listener com passphrase AES-256: no ar em ≤ 3 s depois da conexão, **estável por 30 min**; derrubar o 4G: slate em ≤ 1 s e volta sozinho em ≤ 5 s depois da rede voltar.
2. **T1.10:** **4 canais HD** com todas as saídas (UDP, SRT, HLS de 3 perfis) por **1 hora**: GPU < 80 %, CPU < 70 %, 0 erros P1/P2, memória estável. O roteiro `scripts/qa/soak.py` serve de base (troque os canais pelos reais).
3. Reiniciar o servidor com os 4 canais no ar: todos voltam em **≤ 60 s** do boot.
4. **Memória do decoder (observação O1 do `TEST_REPORT.md`):** deixar o decoder recebendo a externa durante a noite (do dia 4 para o 5) com o kit caindo e voltando pelo menos 20 vezes. Anotar a memória (`ps -o rss`) de hora em hora: depois da primeira hora ela tem de se firmar (crescer menos de 20 MB nas horas seguintes). Se crescer em linha reta a cada queda, é vazamento: abrir defeito antes da aceitação.

## Dia 5 — Operação e aceitação (T15.5, T15.7)

1. **T15.5:** instalar uma versão nova do pacote com os canais no ar: nenhum canal cai.
2. Aplicar o firewall (`morfeuctl firewall aplicar`) e conferir de outra máquina: painel só pela rede de gestão; SRT de fora só na faixa liberada.
3. Instalar o certificado da CA interna (`morfeuctl tls-instalar`) e conferir que o navegador não avisa mais.
4. Ligar o webhook e o trap SNMP no NMS da emissora; provocar um alarme e ver chegar.
5. **T15.7:** os 5 cenários do PRD §3, com a lista abaixo assinada.

### Lista de aceitação (T15.7)

| # | Cenário | Verificação | OK | Quem |
|---|---|---|---|---|
| 1 | Externa do Sergipano | Kit SRT → decoder SDI no switcher + HLS para a Íris; queda e volta automática | ☐ | |
| 2 | Contribuição para fora | SDI 1080i → H.264 → SRT caller para o parceiro, com SCTE-35 nos breaks | ☐ | |
| 3 | Multiprogramação ISDB-T | SDI → H.264 + AAC → UDP multicast com PIDs e Service ID combinados; entra no modulador | ☐ | |
| 4 | OTT | SDI → HLS com 3 a 4 perfis no player do portal A8SE, troca de perfil sem travar | ☐ | |
| 5 | IRD de retorno | TS de terceiro (UDP/SRT, BISS) → SDI, com alarme se o sinal cair | ☐ | |
| — | Métricas do PRD §4.1 | 4 canais, latências, reação ≤ 1 s, reconexão ≤ 5 s, boot ≤ 60 s, TR 101 290, VMAF ≥ 90 | ☐ | |

Resultados vão para `docs/04-qa/POC_REPORT.md` (medidas) e `STATUS.md` (tarefas).
