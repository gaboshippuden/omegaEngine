# omega_reflect_derive

Derive macro `#[derive(Reflect)]` para `omega_reflect` (úsese vía `omega_reflect::Reflect`).

**API pública:** `#[derive(Reflect)]` para structs con campos con nombre y unit structs
(el tipo debe ser `Clone`). Atributos de campo: `#[reflect(range = a..b, step = s,
tooltip = "..", read_only, hidden, skip)]`. Enums, tuple structs, unions y genéricos dan
error de compilación.
