# Morfeu Edge — instalação na retransmissora

O Morfeu Edge recebe por SRT o BTS que o re-mux da emissora envia, recupera o que se perdeu
no enlace e entrega o BTS por UDP (ou RTP) à **entrada BTS Ethernet** do transmissor
(Teletronix TE7040H). O painel do Morfeu na emissora consulta o Edge em `GET /status`.

```
emissora (re-mux) ──SRT──▶ Edge (NanoPi R5S) ──UDP, cabo local──▶ transmissor
```

## 1. Aparelho de referência: NanoPi R5S com Debian

- NanoPi R5S (RK3568, 4 GB, eMMC), caixa de metal e **fonte USB-C PD** (não vem na caixa),
  ligada no nobreak.
- Sistema: Debian 12 (Armbian para NanoPi R5S) gravado no eMMC.
- Portas: uma para o enlace (roteador/VPN da retransmissora) e outra **direto no
  transmissor**, numa rede só dos dois (ex.: 192.168.10.0/24).
- BIOS/U-Boot: liga sozinho quando a energia volta (padrão da placa).

### Compilar e instalar (no próprio NanoPi)

```sh
sudo apt install -y build-essential pkg-config git curl \
    libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev libgstreamer-plugins-bad1.0-dev \
    gstreamer1.0-plugins-base gstreamer1.0-plugins-bad
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
. "$HOME/.cargo/env"
git clone https://github.com/tvatalaia/Morfeu.git && cd Morfeu
scripts/build-edge-deb.sh            # 15 a 30 min no RK3568; gera target/deb/morfeu-edge_*_arm64.deb
sudo apt install ./target/deb/morfeu-edge_*_arm64.deb
```

O pacote pronto serve para os outros NanoPi (mesma arquitetura): copie o `.deb` e instale.

### Configurar

Edite `/etc/morfeu-edge/edge.json` (só root e o serviço leem; tem a senha):

| Campo | O que é |
|---|---|
| `name` | Nome da retransmissora (aparece no painel e nos alarmes) |
| `input.mode` | `listener`: o Edge espera a emissora chamar (o normal). `caller`: o Edge chama a emissora (use `input.address`) |
| `input.port` | Porta SRT (UDP). Libere no roteador/VPN |
| `input.latency_ms` | Latência SRT: **a mesma** do re-mux. Internet: 1000 a 2000 |
| `passphrase` | Senha AES: **a mesma** do re-mux (10 a 79 caracteres) |
| `output.address`, `output.port` | IP e porta da entrada BTS Ethernet do transmissor |
| `output_rtp` | `true` se o transmissor espera RTP |
| `per_datagram` | Pacotes de 204 bytes por datagrama (7 é o padrão) |
| `status_listen` | Onde responder `GET /status` (ex.: `0.0.0.0:8090`); vazio = sem status |

```sh
sudo systemctl restart morfeu-edge
journalctl -u morfeu-edge -f          # um relatório JSON por segundo
curl http://127.0.0.1:8090/status     # o mesmo relatório que o painel lê
```

### Na emissora (painel do Morfeu)

Menu **Re-mux BTS** → **Editar** → **Saída: BTS para a retransmissora** →
**SRT até o Morfeu Edge**: IP do Edge (pela VPN), porta, latência e senha iguais às do
`edge.json`; em **Status do Edge**, `http://<IP do Edge>:8090/status`.

## 2. MikroTik (RouterOS com contêiner)

Modelos ARM64 com o pacote `container` (ex.: RB5009). Precisa de acesso físico uma vez para
ligar o modo contêiner (`/system/device-mode/update container=yes` e apertar o reset).

1. Numa máquina ARM64 (ou com `docker buildx --platform linux/arm64`): compile o
   `morfeu-worker` e monte a imagem com `packaging/edge/Dockerfile`; salve com
   `docker save morfeu-edge > morfeu-edge.tar`.
2. Envie o `.tar` para um pendrive ext4 da MikroTik e crie o contêiner em `/container`
   (interface `veth`, porta 9000/udp e 8090/tcp encaminhadas), com o `edge.json` montado em
   `/etc/morfeu-edge/edge.json`.
3. Teste de bancada antes do campo: o ritmo da entrega precisa ficar estável por horas.

## 3. O que o status mostra

`receiving` (chega sinal), `in_mbps`/`out_mbps`, `tsp_gaps` (pacotes que faltaram de verdade
na saída: deve ficar em 0), e `srt`: `lost` (perdidos no enlace), `retransmitted`
(recuperados), `dropped` (chegaram tarde: não recuperados), `rtt_ms`, `reconnects`.
