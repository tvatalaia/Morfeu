# Morfeu em modo emulação (T15.4): o mesmo pacote .deb do servidor, num contêiner,
# com fontes de teste no lugar da DeckLink e codificação em CPU. Para notebook,
# treinamento e testes da Íris e do Chronos; não serve para pôr sinal no ar.
#
# Montagem: scripts/build-deb.sh e depois, nesta pasta:
#   cp ../../target/deb/morfeu_*_amd64.deb morfeu.deb && docker compose up -d --build
ARG BASE=ubuntu:24.04
FROM ${BASE}
ENV DEBIAN_FRONTEND=noninteractive
COPY morfeu.deb /tmp/morfeu.deb
RUN apt-get update \
    && apt-get install -y --no-install-recommends /tmp/morfeu.deb ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* /tmp/morfeu.deb \
    && sed -i 's/^MORFEU_EMULATION=.*/MORFEU_EMULATION=1/' /etc/morfeu/morfeu.env
COPY entrypoint.sh /usr/local/bin/morfeu-emulacao
RUN chmod 0755 /usr/local/bin/morfeu-emulacao
EXPOSE 443/tcp 80/tcp 9000-9009/udp
VOLUME ["/var/lib/morfeu", "/etc/morfeu"]
HEALTHCHECK --interval=15s --timeout=3s --start-period=20s \
    CMD curl -fsSk https://127.0.0.1/healthz || exit 1
ENTRYPOINT ["/usr/local/bin/morfeu-emulacao"]
