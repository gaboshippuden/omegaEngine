//! Bundles: grupos de componentes que se insertan juntos (tuplas).

use crate::Component;
use crate::entity::Entity;
use crate::error::EcsError;
use crate::storage::{BundleWriter, ComponentInfo};
use crate::world::World;

/// Grupo de componentes para `World::spawn`: tuplas `()` a 12 elementos de [`Component`].
///
/// Un único componente se pasa como tupla de uno: `world.spawn((Name::new("a"),))`.
/// Si una tupla repite un tipo, gana el último valor.
pub trait Bundle: Send + Sync + 'static {
    /// Añade la info de cada componente, en orden.
    #[doc(hidden)]
    fn component_infos(out: &mut Vec<ComponentInfo>);

    /// Escribe cada componente en su columna.
    #[doc(hidden)]
    fn write(self, writer: &mut BundleWriter<'_>);

    /// Inserta los componentes uno a uno (camino lento, para tuplas con tipos repetidos).
    ///
    /// # Errors
    /// Los de [`World::insert`].
    #[doc(hidden)]
    fn insert_each(self, world: &mut World, entity: Entity) -> Result<(), EcsError>;
}

macro_rules! impl_bundle {
    ($($name:ident),*) => {
        impl<$($name: Component),*> Bundle for ($($name,)*) {
            fn component_infos(_out: &mut Vec<ComponentInfo>) {
                $(_out.push(ComponentInfo::of::<$name>());)*
            }

            #[allow(non_snake_case)]
            fn write(self, _writer: &mut BundleWriter<'_>) {
                let ($($name,)*) = self;
                $(_writer.push($name);)*
            }

            #[allow(non_snake_case)]
            fn insert_each(self, _world: &mut World, _entity: Entity) -> Result<(), EcsError> {
                let ($($name,)*) = self;
                $(_world.insert(_entity, $name)?;)*
                Ok(())
            }
        }
    };
}

impl_bundle!();
impl_bundle!(A);
impl_bundle!(A, B);
impl_bundle!(A, B, C);
impl_bundle!(A, B, C, D);
impl_bundle!(A, B, C, D, E);
impl_bundle!(A, B, C, D, E, F);
impl_bundle!(A, B, C, D, E, F, G);
impl_bundle!(A, B, C, D, E, F, G, H);
impl_bundle!(A, B, C, D, E, F, G, H, I);
impl_bundle!(A, B, C, D, E, F, G, H, I, J);
impl_bundle!(A, B, C, D, E, F, G, H, I, J, K);
impl_bundle!(A, B, C, D, E, F, G, H, I, J, K, L);
