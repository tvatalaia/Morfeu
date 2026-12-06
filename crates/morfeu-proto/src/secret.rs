//! Segredos (passphrases SRT, chaves BISS) que nunca podem vazar.
//!
//! Regras (`SECURITY_AND_COMPLIANCE.md` §4.3):
//! - na leitura, a API devolve só `{"set": true, "last4": "AB12"}`;
//! - na escrita, o cliente envia `{"value": "..."}`;
//! - `Debug` nunca mostra o valor.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Valor secreto em memória. Não implementa `Display` nem `Serialize`:
/// a única forma de ler o conteúdo é [`Secret::expose`].
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Cria um segredo a partir do texto.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Devolve o valor em claro. Use só no ponto exato em que ele é necessário.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Últimos 4 caracteres, para exibir o segredo mascarado.
    #[must_use]
    pub fn last4(&self) -> String {
        let chars: Vec<char> = self.0.chars().collect();
        chars[chars.len().saturating_sub(4)..].iter().collect()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(****)")
    }
}

/// Campo secreto de uma configuração.
///
/// Pode conter o valor (recebido do cliente ou decifrado do cofre) ou só a
/// informação de que existe um valor salvo (`set`) com os últimos 4 caracteres.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SecretField {
    value: Option<Secret>,
    stored_last4: Option<String>,
}

impl SecretField {
    /// Campo com valor conhecido.
    #[must_use]
    pub fn with_value(value: impl Into<String>) -> Self {
        Self {
            value: Some(Secret::new(value)),
            stored_last4: None,
        }
    }

    /// Campo que só sabe que existe um valor salvo no cofre.
    #[must_use]
    pub fn stored(last4: impl Into<String>) -> Self {
        Self {
            value: None,
            stored_last4: Some(last4.into()),
        }
    }

    /// Valor, se conhecido.
    #[must_use]
    pub fn value(&self) -> Option<&Secret> {
        self.value.as_ref()
    }

    /// Há valor salvo ou recebido.
    #[must_use]
    pub fn is_set(&self) -> bool {
        self.value.is_some() || self.stored_last4.is_some()
    }

    /// Últimos 4 caracteres para exibição.
    #[must_use]
    pub fn last4(&self) -> Option<String> {
        self.value
            .as_ref()
            .map(Secret::last4)
            .or_else(|| self.stored_last4.clone())
    }
}

impl fmt::Debug for SecretField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretField")
            .field("set", &self.is_set())
            .field("last4", &self.last4())
            .finish()
    }
}

#[derive(Serialize)]
struct MaskedOut {
    set: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    last4: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FieldIn {
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    set: Option<bool>,
    #[serde(default)]
    last4: Option<String>,
}

impl Serialize for SecretField {
    /// Sempre mascarado: o valor nunca é serializado.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        MaskedOut {
            set: self.is_set(),
            last4: self.last4(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SecretField {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = FieldIn::deserialize(deserializer)?;
        Ok(match (raw.value, raw.set, raw.last4) {
            (Some(v), _, _) => Self::with_value(v),
            (None, Some(true), last4) => Self::stored(last4.unwrap_or_default()),
            _ => Self::default(),
        })
    }
}

/// Representação **interna** com o valor em claro, usada só na configuração
/// escrita para o worker em `/run` (memória, permissão 0600).
pub mod reveal {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::SecretField;

    /// Serializa o valor em claro (ou `null`).
    ///
    /// # Errors
    /// Erros do serializador.
    #[allow(clippy::ref_option)]
    pub fn serialize<S: Serializer>(field: &SecretField, s: S) -> Result<S::Ok, S::Error> {
        field.value().map(super::Secret::expose).serialize(s)
    }

    /// Lê o valor em claro.
    ///
    /// # Errors
    /// Erros do desserializador.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<SecretField, D::Error> {
        Ok(Option::<String>::deserialize(d)?
            .map(SecretField::with_value)
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALOR: &str = "TESTE-NAO-USAR-1234";

    #[test]
    fn serializacao_nunca_contem_o_valor() {
        let f = SecretField::with_value(VALOR);

        let json = serde_json::to_string(&f).unwrap();

        assert_eq!(json, r#"{"set":true,"last4":"1234"}"#);
        assert!(!json.contains("TESTE"));
    }

    #[test]
    fn debug_nunca_contem_o_valor() {
        let f = SecretField::with_value(VALOR);

        let dbg = format!("{f:?} {:?}", f.value().unwrap());

        assert!(!dbg.contains("TESTE"), "{dbg}");
    }

    #[test]
    fn leitura_aceita_valor_novo() {
        let f: SecretField = serde_json::from_str(r#"{"value":"abcdefghij"}"#).unwrap();

        assert_eq!(f.value().unwrap().expose(), "abcdefghij");
    }

    #[test]
    fn leitura_aceita_campo_mascarado_devolvido_pelo_cliente() {
        let f: SecretField = serde_json::from_str(r#"{"set":true,"last4":"AB12"}"#).unwrap();

        assert!(f.is_set());
        assert!(f.value().is_none());
        assert_eq!(f.last4().as_deref(), Some("AB12"));
    }

    #[test]
    fn campo_vazio_nao_esta_definido() {
        let f: SecretField = serde_json::from_str("{}").unwrap();
        assert!(!f.is_set());
        assert_eq!(serde_json::to_string(&f).unwrap(), r#"{"set":false}"#);
    }

    #[test]
    fn campo_desconhecido_e_recusado() {
        assert!(serde_json::from_str::<SecretField>(r#"{"valor":"x"}"#).is_err());
    }

    #[test]
    fn last4_funciona_com_texto_curto_e_acentuado() {
        assert_eq!(Secret::new("ab").last4(), "ab");
        assert_eq!(Secret::new("chaveçãoé").last4(), "çãoé");
    }
}
