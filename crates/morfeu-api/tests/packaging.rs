//! A configuração do nginx (T8.7) acompanha a da API: mesmo caminho HLS e cabeçalhos
//! de cache da arquitetura. O nginx em si só roda no servidor.
#![allow(clippy::unwrap_used)]

use morfeu_api::config::Config;

fn conf() -> String {
    let p =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/nginx/morfeu.conf");
    std::fs::read_to_string(p).unwrap()
}

#[test]
fn nginx_serve_o_hls_onde_os_workers_gravam() {
    let c = conf();
    let cfg = Config::production_defaults();
    assert_eq!(
        c.matches('{').count(),
        c.matches('}').count(),
        "chaves desbalanceadas"
    );
    let location = format!("location {}/ {{", cfg.hls_public_base);
    assert!(c.contains(&location), "falta {location}");
    let alias = format!("alias {}/;", cfg.data_dir.join("hls").display());
    assert!(c.contains(&alias), "falta {alias}");
}

#[test]
fn cache_da_playlist_e_dos_segmentos() {
    let c = conf();
    assert!(c.contains(r#"add_header Cache-Control "max-age=1" always;"#));
    assert!(c.contains(r#"add_header Cache-Control "max-age=3600, immutable" always;"#));
    assert!(c.contains("frame-ancestors 'none'"));
    assert!(c.contains("client_max_body_size 11m;"));
}

#[test]
fn mib_do_morfeu_em_ascii_e_na_raiz_padrao() {
    let mib = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packaging/snmp/MORFEU-MIB.txt"),
    )
    .unwrap();
    assert!(mib.is_ascii(), "MIB precisa ser ASCII puro");
    assert!(mib.contains("::= { netSnmpPlaypen 2026 }"));
    // netSnmpPlaypen = 1.3.6.1.4.1.8072.9999.9999 (NET-SNMP-MIB)
    assert_eq!(
        morfeu_api::notify::DEFAULT_ENTERPRISE_OID,
        "1.3.6.1.4.1.8072.9999.9999.2026"
    );
    for n in 1..=10 {
        assert!(
            mib.contains(&format!("::= {{ morfeuObjects {n} }}")),
            "objeto {n}"
        );
    }
}

fn file(rel: &str) -> String {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(rel),
    )
    .unwrap()
}

/// Valor de `CHAVE=valor` num arquivo de ambiente do systemd.
fn env_value(env: &str, key: &str) -> String {
    env.lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("falta {key}"))
        .to_string()
}

#[test]
fn nginx_repassa_o_ip_do_cliente_para_bloqueio_auditoria_e_metrics() {
    let c = conf();
    // a API lê X-Real-IP (principal.rs); sem ele, todo mundo vira 127.0.0.1 e o
    // bloqueio de login por IP trava a casa inteira
    for loc in [
        "location /api/ {",
        "location ~ ^/api/v1/channels/[^/]+/thumbnail\\.jpg$ {",
        "location = /api/v1/ws {",
        "location = /metrics {",
    ] {
        let start = c.find(loc).unwrap_or_else(|| panic!("falta {loc}"));
        let block = &c[start..start + c[start..].find('}').unwrap()];
        assert!(
            block.contains("proxy_set_header X-Real-IP $remote_addr;"),
            "{loc} sem X-Real-IP"
        );
    }
}

#[test]
fn nginx_cabecalhos_de_seguranca_valem_para_a_pagina_e_aceitam_as_fontes_do_build() {
    let c = conf();
    // o location da index.html redefine add_header: precisa repetir tudo
    assert_eq!(c.matches("add_header Content-Security-Policy").count(), 2);
    assert_eq!(
        c.matches("font-src 'self' data:").count(),
        2,
        "o Vite embute fontes pequenas em data:"
    );
    for h in [
        "X-Frame-Options",
        "Strict-Transport-Security",
        "Referrer-Policy",
        "Permissions-Policy",
    ] {
        assert!(c.matches(h).count() >= 2, "{h}");
    }
    assert!(c.contains("ssl_protocols TLSv1.2 TLSv1.3;"));
    assert!(c.contains("server_tokens off;"));
}

#[test]
fn ambiente_do_pacote_bate_com_a_unidade_e_com_os_padroes() {
    let env = file("packaging/etc/morfeu.env");
    let unit = file("packaging/systemd/morfeu-api.service");
    let cfg = Config::production_defaults();
    assert_eq!(env_value(&env, "MORFEU_LISTEN"), cfg.listen);
    assert_eq!(
        format!("sqlite://{}", env_value(&env, "MORFEU_DB_PATH")),
        cfg.database_url
    );
    assert_eq!(
        env_value(&env, "MORFEU_RUN_DIR"),
        cfg.run_dir.display().to_string()
    );
    assert_eq!(
        env_value(&env, "MORFEU_WORKER_BIN"),
        cfg.worker_bin.display().to_string()
    );
    assert_eq!(
        env_value(&env, "MORFEU_EMULATION"),
        "0",
        "pacote sai em produção"
    );
    // o systemd cria /run/morfeu/channels e /var/lib/morfeu
    assert!(unit.contains("RuntimeDirectory=morfeu morfeu/channels"));
    assert!(unit.contains("StateDirectory=morfeu"));
    assert!(unit.contains("ExecStart=/usr/lib/morfeu/morfeu-api"));
    for k in [
        "NoNewPrivileges=yes",
        "ProtectSystem=strict",
        "CapabilityBoundingSet=\n",
        "DevicePolicy=closed",
    ] {
        assert!(unit.contains(k), "falta {k}");
    }
    // os canais são unidades próprias e /run/morfeu não pode sumir quando a API para
    assert!(unit.contains("RuntimeDirectoryPreserve=yes"));
    assert!(
        !unit.contains("RemoveIPC=yes"),
        "apagaria a memória compartilhada dos canais"
    );
    assert_eq!(env_value(&env, "MORFEU_SUPERVISION"), "systemd");
    assert!(cfg.systemd, "produção: canais no systemd");
    // o nginx lê o HLS pelo grupo morfeu-hls, que o postinst cria
    assert!(unit.contains("morfeu-hls"));
    assert!(file("packaging/deb/postinst").contains("-g morfeu-hls -m 2750 /var/lib/morfeu/hls"));
}

#[test]
fn unidade_dos_canais_e_regra_do_polkit_batem_com_a_api() {
    let w = file("packaging/systemd/morfeu-worker@.service");
    let cfg = Config::production_defaults();
    // o caminho da configuração é o que a API grava: <run_dir>/<id>/config.json
    assert!(w.contains(&format!(
        "Environment=MORFEU_RUN_DIR={}",
        cfg.run_dir.display()
    )));
    assert!(w.contains(&format!(
        "ExecStart={} run ${{MORFEU_RUN_DIR}}/%i/config.json",
        cfg.worker_bin.display()
    )));
    for k in [
        "User=morfeu",
        "Restart=on-failure",
        "RestartPreventExitStatus=2 5",
        "StartLimitIntervalSec=600",
        "StartLimitBurst=5",
        "NoNewPrivileges=yes",
        "ProtectSystem=strict",
        "ReadWritePaths=/run/morfeu /var/lib/morfeu",
        "DevicePolicy=closed",
    ] {
        assert!(w.contains(k), "falta {k}");
    }
    assert!(
        !w.contains("[Install]"),
        "o canal só sobe pela API, nunca sozinho no boot"
    );
    let rule = file("packaging/polkit/50-morfeu.rules");
    assert!(rule.contains(r#"subject.user !== "morfeu""#));
    assert!(rule.contains(&format!(
        "/^{}[A-Za-z0-9_-]+\\.service$/",
        morfeu_api::units::UNIT_PREFIX
    )));
    for verb in ["start", "stop", "restart", "reset-failed"] {
        assert!(rule.contains(&format!("\"{verb}\"")), "{verb}");
    }
    let build = file("scripts/build-deb.sh");
    assert!(build.contains("packaging/systemd/morfeu-worker@.service"));
    assert!(build.contains("rules.d/50-morfeu.rules"));
    assert!(build.contains("stamp-versions.py"));
    assert!(file("packaging/deb/control.in").contains("polkitd"));
    assert!(file("packaging/deb/prerm").contains("morfeu-worker@*.service"));
}
