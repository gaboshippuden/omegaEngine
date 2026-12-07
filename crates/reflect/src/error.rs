use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ReflectError {
    #[error("tipo incompatible: se esperaba `{expected}`, llegó `{found}`")]
    TypeMismatch {
        expected: &'static str,
        found: &'static str,
    },
    #[error("campo inexistente: `{0}`")]
    NoSuchField(String),
    #[error("tipo no registrado: `{0}`")]
    NotRegistered(String),
}
