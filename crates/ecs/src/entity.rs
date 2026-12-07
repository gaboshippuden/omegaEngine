//! Entidades (índice + generación) y su asignador con lista libre.

use std::fmt;

/// Identificador de entidad: índice de ranura más generación.
///
/// La generación sube cada vez que la ranura se libera, así que un `Entity` viejo nunca
/// confunde a la entidad que reutiliza su índice. Orden total: por índice y luego generación.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Entity {
    index: u32,
    generation: u32,
}

impl Entity {
    /// Construye un `Entity` a partir de sus partes (útil para serialización y tests).
    #[must_use]
    pub const fn from_raw_parts(index: u32, generation: u32) -> Self {
        Self { index, generation }
    }

    #[must_use]
    pub const fn index(self) -> u32 {
        self.index
    }

    #[must_use]
    pub const fn generation(self) -> u32 {
        self.generation
    }

    /// Empaqueta en 64 bits: generación en los 32 altos, índice en los 32 bajos.
    #[must_use]
    pub const fn to_bits(self) -> u64 {
        ((self.generation as u64) << 32) | self.index as u64
    }

    /// Inverso de [`Entity::to_bits`].
    #[must_use]
    #[allow(clippy::cast_possible_truncation)] // truncado intencional a las dos mitades
    pub const fn from_bits(bits: u64) -> Self {
        Self {
            index: bits as u32,
            generation: (bits >> 32) as u32,
        }
    }
}

impl fmt::Debug for Entity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}v{}", self.index, self.generation)
    }
}

impl fmt::Display for Entity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// Dónde vive una entidad viva: arquetipo y fila.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Location {
    pub(crate) archetype: usize,
    pub(crate) row: usize,
}

#[derive(Debug, Clone, Copy)]
struct Slot {
    generation: u32,
    location: Option<Location>,
}

/// Asignador de entidades con lista libre (LIFO, determinista).
///
/// Al liberar una ranura su generación sube; si llegaría a desbordar `u32`, la ranura se
/// retira para siempre (no vuelve a la lista libre), así que un `Entity` nunca se repite.
#[derive(Debug, Default)]
pub(crate) struct Entities {
    slots: Vec<Slot>,
    free: Vec<u32>,
    alive: usize,
}

impl Entities {
    /// Reserva una entidad nueva (todavía sin ubicación).
    pub(crate) fn alloc(&mut self) -> Entity {
        self.alive += 1;
        if let Some(index) = self.free.pop() {
            let generation = self
                .slots
                .get(index as usize)
                .map_or(0, |slot| slot.generation);
            return Entity { index, generation };
        }
        // 2^32 entidades agotarían antes la memoria (cada ranura ocupa 24 bytes).
        let index = u32::try_from(self.slots.len()).unwrap_or(u32::MAX);
        self.slots.push(Slot {
            generation: 0,
            location: None,
        });
        Entity {
            index,
            generation: 0,
        }
    }

    fn slot(&self, e: Entity) -> Option<&Slot> {
        self.slots
            .get(e.index as usize)
            .filter(|slot| slot.generation == e.generation)
    }

    /// `true` si la entidad fue asignada y no liberada.
    pub(crate) fn contains(&self, e: Entity) -> bool {
        self.slot(e).is_some_and(|slot| slot.location.is_some())
    }

    pub(crate) fn location(&self, e: Entity) -> Option<Location> {
        self.slot(e).and_then(|slot| slot.location)
    }

    /// Fija la ubicación de una entidad viva (o recién asignada).
    pub(crate) fn set_location(&mut self, e: Entity, location: Location) {
        if let Some(slot) = self.slots.get_mut(e.index as usize)
            && slot.generation == e.generation
        {
            slot.location = Some(location);
        }
    }

    /// Libera la entidad. Devuelve su última ubicación, o `None` si no estaba viva.
    pub(crate) fn free(&mut self, e: Entity) -> Option<Location> {
        let slot = self
            .slots
            .get_mut(e.index as usize)
            .filter(|slot| slot.generation == e.generation)?;
        let location = slot.location.take()?;
        self.alive -= 1;
        // Ranura agotada (`checked_add` falla): se retira. La generación queda en `u32::MAX`
        // sin ubicación, así que el `Entity` viejo sigue sin estar vivo.
        if let Some(next) = slot.generation.checked_add(1) {
            slot.generation = next;
            self.free.push(e.index);
        }
        Some(location)
    }

    pub(crate) fn len(&self) -> usize {
        self.alive
    }

    /// Entidades vivas en orden de índice.
    pub(crate) fn iter(&self) -> impl Iterator<Item = Entity> + '_ {
        self.slots.iter().enumerate().filter_map(|(i, slot)| {
            slot.location?;
            Some(Entity {
                index: u32::try_from(i).unwrap_or(u32::MAX),
                generation: slot.generation,
            })
        })
    }

    #[cfg(test)]
    fn force_generation(&mut self, index: u32, generation: u32) {
        if let Some(slot) = self.slots.get_mut(index as usize) {
            slot.generation = generation;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: Location = Location {
        archetype: 0,
        row: 0,
    };

    fn spawn(entities: &mut Entities) -> Entity {
        let e = entities.alloc();
        entities.set_location(e, HERE);
        e
    }

    #[test]
    fn bits_roundtrip() {
        let e = Entity::from_raw_parts(0xDEAD_BEEF, 7);
        assert_eq!(Entity::from_bits(e.to_bits()), e);
        assert_eq!(e.to_bits() >> 32, 7);
        assert_eq!(format!("{e}"), format!("{}v7", 0xDEAD_BEEF_u32));
    }

    #[test]
    fn ordering_is_index_then_generation() {
        let a = Entity::from_raw_parts(1, 5);
        let b = Entity::from_raw_parts(2, 0);
        let c = Entity::from_raw_parts(2, 1);
        assert!(a < b && b < c);
    }

    #[test]
    fn free_list_reuses_with_new_generation() {
        let mut entities = Entities::default();
        let a = spawn(&mut entities);
        let b = spawn(&mut entities);
        assert_eq!((a.index(), b.index()), (0, 1));
        assert_eq!(entities.free(a), Some(HERE));
        assert!(!entities.contains(a));
        assert_eq!(entities.free(a), None, "doble free no hace nada");
        let c = spawn(&mut entities);
        assert_eq!(c.index(), 0);
        assert_eq!(c.generation(), 1);
        assert!(entities.contains(c));
        assert!(!entities.contains(a), "el handle viejo sigue muerto");
        assert_eq!(entities.len(), 2);
        assert_eq!(entities.iter().collect::<Vec<_>>(), vec![c, b]);
    }

    #[test]
    fn exhausted_slot_is_retired() {
        let mut entities = Entities::default();
        let a = spawn(&mut entities);
        entities.force_generation(0, u32::MAX);
        let old = Entity::from_raw_parts(0, u32::MAX);
        assert!(entities.contains(old));
        assert!(entities.free(old).is_some());
        let next = spawn(&mut entities);
        assert_eq!(next.index(), 1, "la ranura 0 no se reutiliza");
        assert!(!entities.contains(old));
        assert!(!entities.contains(a));
    }
}
