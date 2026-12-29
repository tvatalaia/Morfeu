# Calíope — teste de closed caption automático sobre o sinal

Prova de conceito: reconhece a fala do sinal de um canal do Morfeu (faster-whisper, na GPU)
e mostra a legenda como ela apareceria na TV (3 linhas de 32 caracteres, rolando). Grava um
`.srt` e, ao parar (Ctrl+C), um resumo do atraso. Serve para avaliar a qualidade e o atraso
no sinal real antes de integrar a legenda automática ao Morfeu.

## 1. Mandar o áudio do canal para o teste (painel do Morfeu)

Menu **Mosaico** → canal → **Editar** → aba **Saídas** → nova saída **UDP**:
endereço `127.0.0.1`, porta `6000` → **Salvar alterações**. A saída fica só dentro do
servidor; remova depois do teste.

## 2. Instalar (no servidor, uma vez)

```bash
sudo apt install -y python3-venv ffmpeg
python3 -m venv ~/caliope && . ~/caliope/bin/activate
pip install faster-whisper nvidia-cublas-cu12 "nvidia-cudnn-cu12==9.*"
export LD_LIBRARY_PATH=$(python3 -c 'import os, nvidia.cublas.lib, nvidia.cudnn.lib; print(os.path.dirname(nvidia.cublas.lib.__file__) + ":" + os.path.dirname(nvidia.cudnn.lib.__file__))')
```

Na primeira execução o modelo é baixado do huggingface.co (cerca de 1,6 GB para o
`large-v3-turbo`): o servidor precisa de internet nesse momento.

## 3. Rodar

```bash
. ~/caliope/bin/activate
python3 caliope_poc.py udp://127.0.0.1:6000
```

Opções úteis:

| Opção | Para quê |
|---|---|
| `--model large-v3` | mais preciso, mais lento |
| `--model small --device cpu` | sem GPU (bem menos preciso) |
| `--max 3` | trechos menores: menos atraso, menos contexto |
| `--silence -40` | se cortar no meio da fala com música de fundo |
| `--dry-run` | só confere se o áudio chega e como é cortado |

## 4. O que observar

- **Acerto:** nomes próprios, números, termos locais (bairros de Aracaju, nomes de
  apresentadores). Anote os erros: viram vocabulário no Calíope.
- **Atraso:** o resumo mostra o atraso médio desde o início da fala. Na TV ao vivo, até uns
  4 a 5 s é o usual para legenda automática.
- **Processamento / duração** abaixo de 1: a GPU acompanha o ao vivo com folga.
