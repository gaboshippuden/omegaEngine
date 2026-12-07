//! Metadatos estáticos de tipos. Todo es `const`-construible para que el derive
//! pueda emitir `static INFO: TypeInfo = ...`.

/// Metadatos de un tipo reflejado.
#[derive(Debug)]
pub struct TypeInfo {
    /// Ruta completa, estable entre ejecuciones (p. ej. `my_game::Health`). Clave del registro.
    pub type_name: &'static str,
    /// Nombre corto para la UI (p. ej. `Health`).
    pub short_name: &'static str,
    pub kind: TypeKind,
}

#[derive(Debug)]
pub enum TypeKind {
    Primitive(PrimitiveKind),
    Struct(StructInfo),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimitiveKind {
    Bool,
    I32,
    I64,
    U32,
    U64,
    Usize,
    F32,
    F64,
    String,
}

#[derive(Debug)]
pub struct StructInfo {
    /// Campos expuestos, en orden de declaración (sin los `#[reflect(skip)]`).
    pub fields: &'static [FieldInfo],
}

#[derive(Debug)]
pub struct FieldInfo {
    pub name: &'static str,
    /// Tipo tal como se escribió (`stringify!`), solo informativo.
    pub type_name: &'static str,
    pub meta: FieldMeta,
}

/// Metadatos de campo: `#[reflect(range = a..b, step = s, tooltip = "..", read_only, hidden)]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FieldMeta {
    pub range: Option<RangeMeta>,
    pub step: Option<f64>,
    pub tooltip: Option<&'static str>,
    pub read_only: bool,
    /// Visible para serialización/undo pero oculto en el inspector.
    pub hidden: bool,
}

impl FieldMeta {
    pub const DEFAULT: Self = Self {
        range: None,
        step: None,
        tooltip: None,
        read_only: false,
        hidden: false,
    };
}

impl Default for FieldMeta {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RangeMeta {
    pub min: f64,
    pub max: f64,
}

impl TypeInfo {
    /// Campos si es struct; vacío si no.
    #[must_use]
    pub fn fields(&self) -> &'static [FieldInfo] {
        match &self.kind {
            TypeKind::Struct(s) => s.fields,
            TypeKind::Primitive(_) => &[],
        }
    }

    #[must_use]
    pub fn field_index(&self, name: &str) -> Option<usize> {
        self.fields().iter().position(|f| f.name == name)
    }
}
