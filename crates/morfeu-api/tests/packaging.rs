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
