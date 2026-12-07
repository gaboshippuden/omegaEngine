use thiserror::Error;

use crate::entity::Entity;

/// Errores del ECS.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum EcsError {
    /// La entidad no existe (nunca existió o ya se destruyó).
    #[error("la entidad {0} no existe")]
    NoSuchEntity(Entity),
    /// Un valor reflejado no es del tipo esperado.
    #[error("tipo incompatible: se esperaba `{expected}`, llegó `{found}`")]
    TypeMismatch {
        expected: &'static str,
        found: &'static str,
    },
    /// Tipo no registrado con `World::register_reflect`.
    #[error("tipo no registrado: `{0}`")]
    NotRegistered(String),
    /// Una query pide acceso incompatible al mismo tipo (p. ej. `(&mut T, &T)`).
    #[error("acceso con alias a `{0}` en la misma query")]
    AliasedAccess(&'static str),
    /// Otro préstamo dinámico activo impide este (columna o recurso ya prestado).
    #[error("`{0}` ya está prestado de forma incompatible")]
    BorrowConflict(&'static str),
    /// Un sistema pidió un acceso que no declaró.
    #[error("el sistema `{system}` no declaró acceso a `{type_name}`")]
    UndeclaredAccess {
        system: String,
        type_name: &'static str,
    },
    /// Falta el recurso pedido.
    #[error("no existe el recurso `{0}`")]
    MissingResource(&'static str),
    /// El arquetipo no tiene el tipo de componente pedido.
    #[error("el arquetipo no tiene el componente `{0}`")]
    MissingComponentType(&'static str),
    /// La entidad existe pero no tiene el componente pedido.
    #[error("la entidad {entity} no tiene el componente `{type_name}`")]
    MissingComponent {
        entity: Entity,
        type_name: &'static str,
    },
    /// Fallo interno del almacenamiento (bundle inconsistente). No debería ocurrir.
    #[error("error interno del almacenamiento: {0}")]
    Storage(&'static str),
    /// Un sistema del scheduler devolvió un error.
    #[error("el sistema `{system}` falló: {source}")]
    System {
        system: String,
        source: Box<EcsError>,
    },
}
