# Morfeu em modo emulação (notebook)

O mesmo pacote do servidor, num contêiner: painel, API, alarmes, HLS e SRT funcionam
como no servidor, mas com fontes de teste (barras e tom) no lugar da DeckLink e
codificação em CPU. Serve para treinar a operação, testar integrações (Íris, Chronos,
NMS) e mostrar o sistema. **Não serve para pôr sinal no ar.**

## Precisa de

- Docker Desktop (Windows ou Mac) ou Docker no Linux.
- O pacote `morfeu_<versão>_amd64.deb` (gerado com `scripts/build-deb.sh` ou baixado da CI).

## Subir

Nesta pasta:

```bash
cp ../../target/deb/morfeu_*_amd64.deb morfeu.deb
docker compose up -d --build
```

Abra **https://localhost:8443**. O navegador avisa do certificado autoassinado:
aceite e crie o administrador no assistente.

## No dia a dia

| Quero | Comando |
|---|---|
| Ver se está de pé | `docker compose ps` (coluna STATUS: `healthy`) |
| Ver o log da API | `docker compose logs -f` |
| Parar (dados ficam) | `docker compose down` |
| Apagar tudo e começar do zero | `docker compose down -v` |
| Fazer uma cópia do banco | `docker compose exec morfeu morfeuctl backup` |

## Limites da emulação

- A capacidade depende da CPU do notebook: um canal HD 1080i a 12 Mbit/s pede uns
  4 núcleos. Para treinar, use 640×360 ou 1280×720 com taxa menor; o painel avisa
  quando não cabe ("CPU insuficiente").
- As portas SDI (`decklink:0:0` a `decklink:0:3`) são de mentira.
- O SRT em modo listener recebe nas portas 9000 a 9009 do notebook.
- As saídas UDP ficam dentro do contêiner; para mandar para outra máquina, use SRT.
