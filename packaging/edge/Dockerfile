# Morfeu Edge em contêiner (MikroTik RouterOS com o pacote container, ARM64; ou Docker).
# Montagem (numa máquina ARM64, ou com buildx --platform linux/arm64):
#   cargo build --release -p morfeu-worker      (na mesma arquitetura do aparelho)
#   docker build -f packaging/edge/Dockerfile -t morfeu-edge .
#   docker save morfeu-edge > morfeu-edge.tar   (para enviar à MikroTik)
FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends gstreamer1.0-plugins-base gstreamer1.0-plugins-bad \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --no-create-home --shell /usr/sbin/nologin morfeu-edge
COPY target/release/morfeu-worker /usr/lib/morfeu-edge/morfeu-worker
COPY packaging/edge/edge.json /etc/morfeu-edge/edge.json
USER morfeu-edge
EXPOSE 9000/udp 8090/tcp
ENTRYPOINT ["/usr/lib/morfeu-edge/morfeu-worker", "edge", "/etc/morfeu-edge/edge.json"]
