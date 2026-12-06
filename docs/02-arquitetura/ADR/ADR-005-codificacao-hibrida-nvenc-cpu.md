# ADR-005 — Codificação híbrida: NVENC e CPU

- **Status:** Proposto (aguardando aprovação da Fase 2)
- **Data:** 2026-12-06

## Contexto
O ISDB-Tb usa 1080i. Pelo que consta da documentação da NVIDIA, gerações recentes de GPU podem não oferecer codificação por campos (entrelaçada) no NVENC. O HLS e a contribuição progressiva não têm essa limitação.

## Decisão
**Proposta, a confirmar na PoC:** HLS, contribuição progressiva e decodificação na GPU (NVENC/NVDEC); codificação entrelaçada (1080i) com **x264 na CPU**. O campo `video.encoder = auto` escolhe o codificador conforme a capacidade detectada.

## Consequências
- ✅ Atende ao 1080i sem depender de um recurso que a GPU pode não ter.
- ⚠️ Mais CPU: a recomendação sobe para 24 a 32 núcleos se houver vários canais 1080i.
- 🔁 Se a PoC mostrar que o NVENC da placa escolhida suporta 1080i com qualidade aceitável, este ADR é revisto e a CPU pode ser menor.

## Alternativas consideradas
- **Tudo em NVENC:** depende da confirmação do suporte entrelaçado.
- **Tudo em CPU:** viável para poucos canais, mas desperdiça a GPU no HLS.
