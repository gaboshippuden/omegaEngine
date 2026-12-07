# omega_reflect

Reflexión propia (campos, tipos, rangos, metadatos) para editor, serialización y undo.

**API pública:**

- Traits `Reflect`, `Typed` (`static_info()`), `Struct`; vistas `ReflectRef`/`ReflectMut`,
  `PrimitiveRef`/`PrimitiveMut`.
- Metadatos estáticos: `TypeInfo`, `TypeKind`, `StructInfo`, `FieldInfo`, `FieldMeta`,
  `RangeMeta`, `PrimitiveKind`.
- `TypeRegistry` / `TypeRegistration` (orden determinista por `type_name`).
- `apply_struct`, `ReflectError`.
- `#[derive(Reflect)]` (re-export de `omega_reflect_derive`) con atributos de campo
  `range`, `step`, `tooltip`, `read_only`, `hidden`, `skip`.
- Impls: primitivos, `String`, `glam::{Vec2, Vec3, Vec4, Quat, IVec3, I64Vec3}` y
  `omega_core::coords::WorldPos` (como `Struct`).
