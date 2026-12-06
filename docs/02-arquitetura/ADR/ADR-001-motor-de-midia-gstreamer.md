# ADR-001 — Motor de mídia: GStreamer

- **Status:** Proposto (aguardando aprovação da Fase 2)
- **Data:** 2026-12-06

## Contexto
O Morfeu precisa de pipelines ao vivo, rodando 24/7, com saídas adicionadas e removidas sem interromper as outras (US-2.3), troca para slate em até 1 s (US-10.4), DeckLink, NVENC/NVDEC, SRT com estatísticas, MPEG-TS com SCTE-35 e HLS.

## Decisão
Usar **GStreamer 1.24+** com `gst-plugins-rs`, controlado por código Rust (`gstreamer-rs`). Funções que não existem prontas (BISS, SCTE-104 → SCTE-35) viram elementos GStreamer próprios no crate `gst-morfeu`.

## Consequências
- ✅ Ramos de `tee` ligados e desligados a quente; `fallbackswitch` pronto para o slate.
- ✅ Elementos maduros para DeckLink, NVENC, SRT, MPEG-TS e HLS.
- ⚠️ Curva de aprendizado maior que a do FFmpeg; mitigada pela PoC no início da Fase 4.
- ⚠️ Extração de SCTE-104 do VANC pode exigir elemento próprio (`morfeuvanc`).

## Alternativas consideradas
- **FFmpeg pela linha de comando:** adicionar uma saída exige reiniciar o processo, e a troca para slate sem quebrar o TS é frágil.
- **libav (FFmpeg como biblioteca):** controle total, mas todo o encadeamento e o sincronismo teriam de ser escritos à mão.
