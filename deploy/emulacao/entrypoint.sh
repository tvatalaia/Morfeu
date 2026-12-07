#!/bin/sh
# Sobe o Morfeu sem systemd: a API como o usuário morfeu e o nginx na frente.
set -eu

# volume novo em /etc/morfeu: refaz o que o pacote criaria na instalação
if [ ! -f /etc/morfeu/morfeu.env ]; then
    echo "volume /etc/morfeu vazio; recrie o contêiner sem ele" >&2
    exit 1
fi
if [ ! -f /etc/morfeu/master.key ]; then
    head -c 32 /dev/urandom > /etc/morfeu/master.key
    chown root:morfeu /etc/morfeu/master.key
    chmod 0640 /etc/morfeu/master.key
fi
[ -f /etc/morfeu/tls/morfeu.crt ] || morfeuctl tls-autoassinado "${MORFEU_NOME:-morfeu-emulacao}" > /dev/null
install -d -o morfeu -g morfeu -m 0751 /var/lib/morfeu
install -d -o morfeu -g morfeu -m 0750 /var/lib/morfeu/db
install -d -o morfeu -g morfeu -m 0700 /var/lib/morfeu/backup
install -d -o morfeu -g morfeu-hls -m 2750 /var/lib/morfeu/hls
install -d -o morfeu -g morfeu -m 0750 /run/morfeu /run/morfeu/channels

set -a
. /etc/morfeu/morfeu.env
set +a
export MORFEU_EMULATION=1

nginx
# a API em primeiro plano: parar o contêiner para os canais junto (modo emulação)
exec setpriv --reuid=morfeu --regid=morfeu --init-groups --no-new-privs \
    /usr/lib/morfeu/morfeu-api
