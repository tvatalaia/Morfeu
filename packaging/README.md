# packaging

Pacote `.deb` do Morfeu para o servidor (Ubuntu 24.04, amd64). Montagem:

```bash
scripts/build-deb.sh            # compila e gera target/deb/morfeu_<versão>_amd64.deb
sudo apt install ./target/deb/morfeu_*_amd64.deb
```

| Pasta | O que tem | Vai para |
|---|---|---|
| `deb/` | `control`, scripts de instalação (`postinst`, `prerm`, `postrm`), `conffiles` e `copyright` | `DEBIAN/` |
| `systemd/` | `morfeu-api.service` (endurecida), `morfeu-backup.service` e `.timer` | `/usr/lib/systemd/system/` |
| `etc/morfeu.env` | Configuração da API (lida pelo systemd) | `/etc/morfeu/morfeu.env` |
| `nginx/morfeu.conf` | TLS, cabeçalhos de segurança, proxy da API e do WebSocket, HLS | `/etc/nginx/sites-available/` |
| `nftables/morfeu.nft` | Firewall do servidor (aplicado à mão) | `/etc/morfeu/nftables.nft` |
| `bin/morfeuctl` | Administração: cópia de segurança, restauração, TLS, firewall, emulação | `/usr/sbin/morfeuctl` |
| `snmp/MORFEU-MIB.txt` | MIB dos traps | `/usr/share/snmp/mibs/` |
| `fdkaac/build.sh` | Plugin HE-AAC (fora do pacote até a liberação do jurídico) | `/usr/lib/morfeu/gstreamer-1.0/` |

## O que a instalação faz

1. Cria o usuário de serviço `morfeu` (sem login), nos grupos `video` e `render` (DeckLink e GPU) e `morfeu-hls`. O `www-data` do nginx entra só no `morfeu-hls`.
2. Cria `/var/lib/morfeu` (banco em `db/` 0750, cópias em `backup/` 0700, HLS em `hls/` com setgid no grupo `morfeu-hls`).
3. Gera a chave mestra `/etc/morfeu/master.key` (só na primeira vez). **Guarde uma cópia fora do servidor**: sem ela, os segredos do banco e das cópias de segurança não abrem.
4. Gera um certificado autoassinado e liga o site do nginx (tira o site padrão do Ubuntu).
5. Habilita e inicia `morfeu-api` e o `morfeu-backup.timer`.

Depois: abra `https://<servidor>/` e crie o administrador no assistente.

## morfeuctl

| Comando | O que faz |
|---|---|
| `morfeuctl estado` | Serviços, modo, validade do certificado, última cópia e firewall |
| `morfeuctl backup` | Cópia do banco agora (`VACUUM INTO`, conferida e compactada) |
| `sudo morfeuctl restaurar <arquivo>` | Volta o banco de uma cópia; guarda o atual ao lado e reinicia a API |
| `sudo morfeuctl tls-autoassinado [nome]` | Certificado autoassinado novo (825 dias) |
| `sudo morfeuctl tls-instalar <cert> <chave>` | Instala o certificado da CA interna (confere se a chave corresponde e se não venceu) |
| `sudo morfeuctl firewall aplicar` | Aplica `/etc/morfeu/nftables.nft` (revise as redes antes) |
| `sudo morfeuctl emulacao ligar\|desligar` | Modo emulação (notebook, treinamento) |

## Firewall

`/etc/morfeu/nftables.nft` recusa tudo o que chega, menos: painel e API (80/443) e SSH só das redes de administração; SRT na faixa 9000–9099 de qualquer origem (o SRT tem passphrase e lista de origens por canal); UDP/RTP de entrada (5000–5999) e IGMP só das redes de mídia. Ajuste as redes e as faixas para as da Atalaia antes de aplicar. Para valer depois de reiniciar, inclua o arquivo no `/etc/nftables.conf` e habilite o serviço `nftables`.

## Pendências no servidor

- **T5.14 / T15.5:** em produção, os workers ainda são filhos da API; reiniciar a API (inclusive numa atualização do pacote) derruba os canais. A unidade `morfeu-worker@.service` com a regra polkit resolve isso e entra na janela de testes no servidor.
- **DeviceAllow:** os nomes `char-blackmagic` e `char-nvidia-*` seguem os drivers da Blackmagic e da NVIDIA; conferir em `/proc/devices` no servidor real (T15.7).
- **Maintainer:** o e-mail do pacote (`engenharia@tvatalaia.local`) é provisório; troque pelo da engenharia.
