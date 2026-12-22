//! Leitura do backup do mux Hitachi / Linear (ISMUX, `TableGenerator`, ADR-007).
//!
//! Do backup sai a tabela que o Morfeu tem de seguir: por serviço, nome, Service ID,
//! PIDs de PMT e PCR, tipo (TV ou dados/1SEG) e, por componente, PID, `stream_type` e
//! component tag; do mux, o Network ID e as versões das tabelas. Camadas, TMCC e EIT
//! são do mux da emissora e não são lidos.

use serde::Serialize;

/// O que o componente é para o Morfeu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Vídeo (`stream_type` 0x1B H.264, 0x24 HEVC, 0x02 MPEG-2).
    Video,
    /// Áudio (0x11 LATM, 0x0F ADTS, 0x03/0x04 MPEG, 0x81 AC-3).
    Audio,
    /// Legenda ABNT (0x06 com component tag 0x30..0x37 ou 0x87).
    Caption,
    /// Interatividade (Ginga: AIT, carrossel); o Morfeu não gera.
    Ginga,
    /// Outro.
    Other,
}

/// Um componente da PMT.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stream {
    /// Nome no mux (ex.: "Audio 1").
    pub name: String,
    /// PID.
    pub pid: u16,
    /// `stream_type`.
    pub stream_type: u8,
    /// Component tag.
    pub component_tag: u8,
    /// O que é.
    pub kind: Kind,
}

/// Um serviço.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Service {
    /// Nome (SDT).
    pub name: String,
    /// Service ID (`program_number`).
    pub service_id: u16,
    /// PID da PMT.
    pub pmt_pid: u16,
    /// PID do PCR.
    pub pcr_pid: u16,
    /// `service_type` da SDT: 0x01 TV, 0xC0 dados (1SEG).
    pub service_type: u8,
    /// Camada hierárquica (A, B ou C).
    pub layer: String,
    /// Recepção parcial (1SEG).
    pub one_seg: bool,
    /// Componentes, na ordem do backup.
    pub streams: Vec<Stream>,
}

/// A tabela do mux.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Table {
    /// Nome da rede.
    pub network_name: String,
    /// Network ID (= `original_network_id`; no SBTVD também é o TSID usual).
    pub network_id: u16,
    /// Versão da PAT.
    pub pat_version: u8,
    /// Versão da SDT.
    pub sdt_version: u8,
    /// Serviços.
    pub services: Vec<Service>,
}

fn kind(stream_type: u8, tag: u8) -> Kind {
    match stream_type {
        0x01 | 0x02 | 0x1B | 0x24 => Kind::Video,
        0x03 | 0x04 | 0x0F | 0x11 | 0x81 => Kind::Audio,
        0x06 if (0x30..=0x37).contains(&tag) || tag == 0x87 => Kind::Caption,
        0x05 | 0x0B | 0x0C | 0x0D => Kind::Ginga,
        _ => Kind::Other,
    }
}

fn text<'a>(n: roxmltree::Node<'a, '_>, tag: &str) -> &'a str {
    n.children()
        .find(|c| c.has_tag_name(tag))
        .and_then(|c| c.text())
        .map_or("", str::trim)
}

fn num<T: std::str::FromStr>(n: roxmltree::Node<'_, '_>, tag: &str) -> Result<T, String> {
    let t = text(n, tag);
    t.parse()
        .map_err(|_| format!("campo {tag} inválido: \"{t}\""))
}

/// Lê o backup (XML) do mux.
///
/// # Errors
/// Texto em português dizendo o que falta ou está errado.
pub fn parse(xml: &str) -> Result<Table, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| format!("XML inválido: {e}"))?;
    let root = doc.root_element();
    if !root.has_tag_name("TableGenerator") {
        return Err("não é um backup de tabela do mux (falta <TableGenerator>)".into());
    }
    let mut services = Vec::new();
    for s in root.descendants().filter(|n| n.has_tag_name("Service")) {
        let name = text(s, "Service__Name").to_string();
        let ctx = |e: String| format!("serviço \"{name}\": {e}");
        let mut streams = Vec::new();
        for st in s.descendants().filter(|n| n.has_tag_name("Stream")) {
            let stream_type: u8 = num(st, "Stream__Type").map_err(ctx)?;
            let component_tag: u8 = num(st, "Component__Tag").map_err(ctx)?;
            streams.push(Stream {
                name: text(st, "Stream__Name").to_string(),
                pid: num(st, "PID").map_err(ctx)?,
                stream_type,
                component_tag,
                kind: kind(stream_type, component_tag),
            });
        }
        let one_seg = text(s, "Partial__Reception") == "true";
        services.push(Service {
            service_id: num(s, "Service__Number").map_err(ctx)?,
            pmt_pid: num(s, "PMT").map_err(ctx)?,
            pcr_pid: num(s, "PCR").map_err(ctx)?,
            service_type: if text(s, "Service__Type") == "TV" {
                0x01
            } else {
                0xC0
            },
            layer: text(s, "Hierarchical__Layer").to_string(),
            one_seg,
            name,
            streams,
        });
    }
    if services.is_empty() {
        return Err("o backup não tem nenhum serviço".into());
    }
    let bp = root
        .children()
        .find(|n| n.has_tag_name("Broadcaster__Parameters"))
        .ok_or("falta <Broadcaster__Parameters>")?;
    let vt = root.children().find(|n| n.has_tag_name("VersionTables"));
    let version = |tag: &str| vt.and_then(|v| num::<u8>(v, tag).ok()).unwrap_or(0) & 0x1F;
    Ok(Table {
        network_name: text(bp, "Network__Name").to_string(),
        network_id: num(bp, "Network__ID")?,
        pat_version: version("Version__PAT"),
        sdt_version: version("Version__SDT"),
        services,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const BACKUP: &str =
        include_str!("../../../docs/04-qa/mux-hitachi/backup_Mux_Princ_161226.xml");

    #[test]
    fn le_o_backup_da_tv_atalaia() {
        let t = parse(BACKUP).unwrap();
        assert_eq!(t.network_id, 2305);
        assert_eq!(t.network_name, "TV ATALAIA");
        assert_eq!((t.pat_version, t.sdt_version), (8, 8));
        assert_eq!(t.services.len(), 2);

        let one = &t.services[0];
        assert_eq!(one.name, "TV Atalaia 1SEG");
        assert_eq!(
            (one.service_id, one.pmt_pid, one.pcr_pid),
            (8248, 8136, 512)
        );
        assert!(one.one_seg);
        assert_eq!(one.service_type, 0xC0);
        let pids: Vec<(u16, Kind, u8)> = one
            .streams
            .iter()
            .map(|s| (s.pid, s.kind, s.component_tag))
            .collect();
        assert_eq!(
            pids,
            [
                (641, Kind::Video, 0x81),
                (643, Kind::Audio, 0x83),
                (530, Kind::Caption, 0x87)
            ]
        );

        let hd = &t.services[1];
        assert_eq!(
            (hd.service_id, hd.pmt_pid, hd.pcr_pid, hd.service_type),
            (8224, 257, 768, 1)
        );
        assert_eq!(hd.layer, "B");
        let audio: Vec<u16> = hd
            .streams
            .iter()
            .filter(|s| s.kind == Kind::Audio)
            .map(|s| s.pid)
            .collect();
        assert_eq!(audio, [274, 275, 276, 277]);
        assert_eq!(
            hd.streams.iter().filter(|s| s.kind == Kind::Ginga).count(),
            4
        );
        let cc = hd.streams.iter().find(|s| s.kind == Kind::Caption).unwrap();
        assert_eq!((cc.pid, cc.component_tag), (278, 0x30));
    }

    #[test]
    fn arquivo_errado_diz_o_que_falta() {
        assert!(parse("isso não é xml")
            .unwrap_err()
            .contains("XML inválido"));
        assert!(parse("<Outro/>").unwrap_err().contains("TableGenerator"));
        assert!(parse("<TableGenerator><list/></TableGenerator>")
            .unwrap_err()
            .contains("nenhum serviço"));
        let bad = BACKUP.replacen("<PID>641</PID>", "<PID>x</PID>", 1);
        let e = parse(&bad).unwrap_err();
        assert!(e.contains("TV Atalaia 1SEG") && e.contains("PID"), "{e}");
    }
}
