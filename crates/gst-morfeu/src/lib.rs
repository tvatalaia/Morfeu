//! Elementos GStreamer próprios do Morfeu.
//!
//! Os elementos `morfeubiss` (M11), `morfeuscte` (M9) e, se a PoC indicar,
//! `morfeuvanc` (M1/M9) serão registrados aqui como um plugin GStreamer.
//! Nesta fase o crate só confirma que a biblioteca GStreamer inicializa.

/// Inicializa o GStreamer. Deve ser chamada antes de criar qualquer elemento.
///
/// # Errors
/// Retorna erro se a biblioteca GStreamer não puder ser inicializada.
pub fn init() -> Result<(), gstreamer::glib::Error> {
    gstreamer::init()
}

#[cfg(test)]
mod tests {
    #[test]
    fn gstreamer_inicializa_na_versao_minima() {
        super::init().unwrap();
        let (major, minor, _, _) = gstreamer::version();
        assert!(
            (major, minor) >= (1, 24),
            "GStreamer {major}.{minor} < 1.24"
        );
    }
}
