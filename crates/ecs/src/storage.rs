//! Almacenamiento por arquetipos con columnas tipo-borradas.
//!
//! Este es el **único** módulo de `omega_ecs` con `unsafe`. Todo lo que exporta es seguro de
//! usar; las invariantes se explican en cada bloque `// SAFETY:`.
//!
//! # Modelo de acceso
//!
//! Hay dos caminos para tocar componentes y recursos:
//!
//! 1. **Exclusivo** (`&Storage` / `&mut Storage`): getters normales del borrow checker de Rust.
//!    Los getters de lectura (`&self`) **no** miran los indicadores de préstamo.
//! 2. **Compartido con préstamos dinámicos** ([`Shared`]): se obtiene solo con
//!    [`Storage::shared`], que toma `&'w mut Storage`. Durante `'w` nadie más puede usar el
//!    `Storage`, así que los getters sin comprobar del punto 1 no pueden coexistir con los
//!    préstamos dinámicos. `Shared` es `Copy + Send + Sync` y entrega guardas
//!    ([`ColumnRef`], [`ColumnMut`], [`Ref`], [`Mut`], [`Res`], [`ResMut`]) controladas por un
//!    indicador atómico por columna / recurso (muchos lectores o un escritor). Un conflicto
//!    devuelve [`EcsError::BorrowConflict`], nunca comportamiento indefinido.
//!
//! Así el scheduler puede ejecutar sistemas en paralelo sin `unsafe` fuera de este módulo.
#![allow(unsafe_code)]

use std::alloc::{self, Layout};
use std::any::{Any, TypeId};
use std::cell::UnsafeCell;
use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::mem::ManuallyDrop;
use std::ops::{Deref, DerefMut};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::entity::Entity;
use crate::error::EcsError;
use crate::{Component, Resource};

// ---------------------------------------------------------------------------------------------
// Indicador de préstamo
// ---------------------------------------------------------------------------------------------

/// `0` = libre, `n` = `n` lectores, `WRITING` = un escritor.
#[derive(Debug, Default)]
struct BorrowFlag(AtomicUsize);

const WRITING: usize = usize::MAX;

impl BorrowFlag {
    fn try_read(&self) -> bool {
        let mut current = self.0.load(Ordering::Relaxed);
        loop {
            // `WRITING - 1` como tope evita desbordar el contador de lectores.
            if current >= WRITING - 1 {
                return false;
            }
            match self.0.compare_exchange_weak(
                current,
                current + 1,
                Ordering::Acquire,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    }

    fn release_read(&self) {
        self.0.fetch_sub(1, Ordering::Release);
    }

    fn try_write(&self) -> bool {
        self.0
            .compare_exchange(0, WRITING, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
    }

    fn release_write(&self) {
        self.0.store(0, Ordering::Release);
    }
}

// ---------------------------------------------------------------------------------------------
// ComponentInfo
// ---------------------------------------------------------------------------------------------

/// Descripción tipo-borrada de un tipo de componente (layout, drop, nombre).
#[derive(Debug, Clone, Copy)]
pub struct ComponentInfo {
    type_id: TypeId,
    type_name: &'static str,
    layout: Layout,
    drop: Option<unsafe fn(*mut u8)>,
}

/// Destruye en sitio un `T` apuntado por `ptr`.
///
/// # Safety
/// `ptr` debe apuntar a un `T` válido, alineado e inicializado que no se vuelva a usar.
unsafe fn drop_ptr<T>(ptr: *mut u8) {
    // SAFETY: garantizado por el contrato de la función.
    unsafe { ptr.cast::<T>().drop_in_place() }
}

impl ComponentInfo {
    /// Info de un tipo de componente concreto.
    #[must_use]
    pub fn of<T: Component>() -> Self {
        Self {
            type_id: TypeId::of::<T>(),
            type_name: std::any::type_name::<T>(),
            layout: Layout::new::<T>(),
            drop: if std::mem::needs_drop::<T>() {
                Some(drop_ptr::<T>)
            } else {
                None
            },
        }
    }

    #[must_use]
    pub fn type_id(&self) -> TypeId {
        self.type_id
    }

    #[must_use]
    pub fn type_name(&self) -> &'static str {
        self.type_name
    }
}

// ---------------------------------------------------------------------------------------------
// Column: vector tipo-borrado
// ---------------------------------------------------------------------------------------------

/// Vector tipo-borrado de componentes de un único tipo.
///
/// Invariantes:
/// - `data` apunta a una reserva de `cap * layout.size()` bytes alineada a `layout.align()`
///   (o es un puntero colgante alineado si `cap == 0` o el tipo es de tamaño cero).
/// - Los elementos `0..len` están inicializados y son del tipo `info.type_id`.
/// - Para tipos de tamaño cero `cap` es `usize::MAX` y nunca se reserva memoria.
pub(crate) struct Column {
    info: ComponentInfo,
    data: NonNull<u8>,
    len: usize,
    cap: usize,
    flag: BorrowFlag,
}

// SAFETY: una `Column` solo se crea a partir de `ComponentInfo::of::<T: Component>()` y
// `Component: Send + Sync`, así que mover la columna entre hilos mueve valores `Send`.
unsafe impl Send for Column {}
// SAFETY: el acceso compartido (`&Column`) solo permite leer (`T: Sync`) salvo a través de
// las guardas de `Shared`, que garantizan exclusión mutua con `BorrowFlag` (escribir desde
// otro hilo requiere `T: Send`, que también se cumple).
unsafe impl Sync for Column {}

fn dangling(align: usize) -> NonNull<u8> {
    // `Layout` garantiza `align >= 1` (potencia de dos), así que nunca es nulo; el
    // `unwrap_or` es solo para no usar `unwrap`.
    NonNull::new(ptr::without_provenance_mut::<u8>(align)).unwrap_or(NonNull::dangling())
}

impl Column {
    pub(crate) fn new(info: ComponentInfo) -> Self {
        let cap = if info.layout.size() == 0 {
            usize::MAX
        } else {
            0
        };
        Self {
            data: dangling(info.layout.align()),
            info,
            len: 0,
            cap,
            flag: BorrowFlag::default(),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    fn is<T: 'static>(&self) -> bool {
        self.info.type_id == TypeId::of::<T>()
    }

    fn array_layout(&self, cap: usize) -> Layout {
        let size = self.info.layout.size();
        match size
            .checked_mul(cap)
            .and_then(|bytes| Layout::from_size_align(bytes, self.info.layout.align()).ok())
        {
            Some(layout) => layout,
            // Desbordamiento de capacidad: igual que `Vec`, no es recuperable.
            None => alloc::handle_alloc_error(self.info.layout),
        }
    }

    /// Garantiza hueco para al menos un elemento más.
    fn reserve_one(&mut self) {
        if self.len < self.cap {
            return;
        }
        // Solo llega aquí con tipos de tamaño no nulo (`cap == usize::MAX` para ZST).
        let new_cap = if self.cap == 0 { 4 } else { self.cap * 2 };
        let new_layout = self.array_layout(new_cap);
        let new_ptr = if self.cap == 0 {
            // SAFETY: `new_layout` tiene tamaño > 0 (tipo no ZST y `new_cap > 0`).
            unsafe { alloc::alloc(new_layout) }
        } else {
            let old_layout = self.array_layout(self.cap);
            // SAFETY: `data` se reservó con `old_layout` (misma alineación) y
            // `new_layout.size() > 0`.
            unsafe { alloc::realloc(self.data.as_ptr(), old_layout, new_layout.size()) }
        };
        match NonNull::new(new_ptr) {
            Some(p) => self.data = p,
            None => alloc::handle_alloc_error(new_layout),
        }
        self.cap = new_cap;
    }

    /// Puntero al elemento `row` (sin comprobar límites).
    ///
    /// # Safety
    /// `row <= cap` (para tipos no ZST) para que el desplazamiento quede dentro de la reserva.
    unsafe fn ptr_at(&self, row: usize) -> *mut u8 {
        // SAFETY: el llamador garantiza que el desplazamiento está dentro de la reserva (o es
        // cero para ZST, donde `size == 0`).
        unsafe { self.data.as_ptr().add(row * self.info.layout.size()) }
    }

    /// Copia (mueve) un elemento desde `src` al final.
    ///
    /// # Safety
    /// `src` debe apuntar a un valor válido del tipo de la columna; la propiedad pasa a la
    /// columna (el llamador no debe destruirlo ni volver a usarlo).
    unsafe fn push_raw(&mut self, src: *const u8) {
        self.reserve_one();
        // SAFETY: `reserve_one` garantiza `len < cap`, así que `ptr_at(len)` está dentro de la
        // reserva; `src` es válido por contrato y no se solapa (está fuera de la columna).
        unsafe {
            ptr::copy_nonoverlapping(src, self.ptr_at(self.len), self.info.layout.size());
        }
        self.len += 1;
    }

    /// Añade un valor tipado. Devuelve el valor si el tipo no coincide.
    pub(crate) fn push<T: 'static>(&mut self, value: T) -> Result<(), T> {
        if !self.is::<T>() {
            return Err(value);
        }
        let value = ManuallyDrop::new(value);
        // SAFETY: el tipo coincide; `ManuallyDrop` impide que `value` se destruya aquí, así
        // que la propiedad pasa a la columna.
        unsafe { self.push_raw(ptr::from_ref::<T>(&value).cast::<u8>()) };
        Ok(())
    }

    /// Mueve el último elemento a `row` y reduce `len` en uno. Devuelve el puntero al
    /// elemento retirado (ya fuera de `0..len`, todavía sin destruir), o `None` si `row` está
    /// fuera de rango.
    fn swap_remove_raw(&mut self, row: usize) -> Option<*mut u8> {
        if row >= self.len {
            return None;
        }
        let last = self.len - 1;
        // SAFETY: `row < len` y `last < len`, ambos dentro de la reserva.
        let (row_ptr, last_ptr) = unsafe { (self.ptr_at(row), self.ptr_at(last)) };
        if row != last {
            // SAFETY: dos elementos inicializados distintos de la misma columna, sin solape.
            unsafe { ptr::swap_nonoverlapping(row_ptr, last_ptr, self.info.layout.size()) };
        }
        // Reducir `len` antes de destruir/mover: si un `Drop` de usuario entra en pánico, el
        // elemento ya no se considera parte de la columna (sin doble destrucción).
        self.len = last;
        Some(last_ptr)
    }

    /// Quita `row` (intercambiando con el último) y lo destruye.
    pub(crate) fn swap_remove_drop(&mut self, row: usize) -> bool {
        let Some(removed) = self.swap_remove_raw(row) else {
            return false;
        };
        if let Some(drop) = self.info.drop {
            // SAFETY: `removed` apunta a un valor inicializado del tipo de la columna que ya
            // no pertenece a `0..len`; se destruye exactamente una vez.
            unsafe { drop(removed) };
        }
        true
    }

    /// Quita `row` (intercambiando con el último) y lo devuelve tipado.
    pub(crate) fn swap_remove_take<T: 'static>(&mut self, row: usize) -> Option<T> {
        if !self.is::<T>() {
            return None;
        }
        let removed = self.swap_remove_raw(row)?;
        // SAFETY: el tipo coincide, el valor está inicializado y fuera de `0..len`, así que
        // leerlo transfiere la propiedad sin duplicarla.
        Some(unsafe { ptr::read(removed.cast::<T>()) })
    }

    /// Quita `row` de `self` y lo añade al final de `dst` (mismo tipo).
    pub(crate) fn swap_remove_move_to(&mut self, row: usize, dst: &mut Column) -> bool {
        if self.info.type_id != dst.info.type_id || row >= self.len {
            return false;
        }
        dst.reserve_one();
        let Some(removed) = self.swap_remove_raw(row) else {
            return false;
        };
        // SAFETY: mismo tipo; `removed` está inicializado y fuera de `0..len` de `self`, así
        // que la propiedad pasa a `dst` sin duplicarse.
        unsafe { dst.push_raw(removed) };
        true
    }

    /// Vista tipada de solo lectura (acceso exclusivo/normal; no mira el indicador).
    pub(crate) fn as_slice<T: 'static>(&self) -> Option<&[T]> {
        if !self.is::<T>() {
            return None;
        }
        // SAFETY: el tipo coincide; `data` está alineado y `0..len` está inicializado. Ningún
        // `ColumnMut` puede existir a la vez: requieren `Shared`, que toma `&mut Storage`.
        Some(unsafe { std::slice::from_raw_parts(self.data.as_ptr().cast::<T>(), self.len) })
    }

    /// Vista tipada mutable (acceso exclusivo).
    pub(crate) fn as_mut_slice<T: 'static>(&mut self) -> Option<&mut [T]> {
        if !self.is::<T>() {
            return None;
        }
        // SAFETY: el tipo coincide; `&mut self` garantiza exclusividad; `0..len` inicializado.
        Some(unsafe { std::slice::from_raw_parts_mut(self.data.as_ptr().cast::<T>(), self.len) })
    }

    /// Préstamo dinámico de lectura. Solo accesible desde [`ArchetypeView`] (vía [`Shared`]).
    fn try_borrow<T: 'static>(&self) -> Result<ColumnRef<'_, T>, EcsError> {
        if !self.is::<T>() {
            return Err(EcsError::TypeMismatch {
                expected: self.info.type_name,
                found: std::any::type_name::<T>(),
            });
        }
        if !self.flag.try_read() {
            return Err(EcsError::BorrowConflict(self.info.type_name));
        }
        // SAFETY: tipo correcto, memoria inicializada en `0..len`. El indicador de lectura
        // impide guardas de escritura mientras viva la guarda; los getters sin comprobar no
        // pueden coexistir (ver doc del módulo). `len` no cambia: mutar la estructura exige
        // `&mut Column`, imposible mientras exista este `&Column`.
        let slice = unsafe { std::slice::from_raw_parts(self.data.as_ptr().cast::<T>(), self.len) };
        Ok(ColumnRef {
            flag: &self.flag,
            slice,
        })
    }

    /// Préstamo dinámico de escritura. Solo accesible desde [`ArchetypeView`] (vía [`Shared`]).
    fn try_borrow_mut<T: 'static>(&self) -> Result<ColumnMut<'_, T>, EcsError> {
        if !self.is::<T>() {
            return Err(EcsError::TypeMismatch {
                expected: self.info.type_name,
                found: std::any::type_name::<T>(),
            });
        }
        if !self.flag.try_write() {
            return Err(EcsError::BorrowConflict(self.info.type_name));
        }
        // SAFETY: tipo correcto, `0..len` inicializado. El indicador de escritura garantiza
        // que no hay otra guarda (lectura o escritura) sobre esta columna, y los getters sin
        // comprobar no pueden coexistir (ver doc del módulo). La memoria apuntada por `data`
        // no forma parte del `Column` en sí, así que mutarla a través de `&Column` no viola
        // el aliasing del struct. `len` no cambia mientras viva la guarda.
        let slice =
            unsafe { std::slice::from_raw_parts_mut(self.data.as_ptr().cast::<T>(), self.len) };
        Ok(ColumnMut {
            flag: &self.flag,
            slice,
        })
    }
}

impl Drop for Column {
    fn drop(&mut self) {
        let len = self.len;
        // Si un `Drop` de usuario entra en pánico, el resto se filtra (sin doble destrucción).
        self.len = 0;
        if let Some(drop) = self.info.drop {
            for row in 0..len {
                // SAFETY: `row < len` original: elemento inicializado, destruido una sola vez.
                unsafe { drop(self.ptr_at(row)) };
            }
        }
        if self.info.layout.size() != 0 && self.cap != 0 {
            let layout = self.array_layout(self.cap);
            // SAFETY: `data` se reservó con exactamente este layout.
            unsafe { alloc::dealloc(self.data.as_ptr(), layout) };
        }
    }
}

impl std::fmt::Debug for Column {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Column")
            .field("type", &self.info.type_name)
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

// ---------------------------------------------------------------------------------------------
// Guardas
// ---------------------------------------------------------------------------------------------

/// Préstamo dinámico de lectura de una columna entera.
pub struct ColumnRef<'w, T> {
    flag: &'w BorrowFlag,
    slice: &'w [T],
}

impl<T> Deref for ColumnRef<'_, T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        self.slice
    }
}

impl<T> Drop for ColumnRef<'_, T> {
    fn drop(&mut self) {
        self.flag.release_read();
    }
}

/// Préstamo dinámico de escritura de una columna entera.
pub struct ColumnMut<'w, T> {
    flag: &'w BorrowFlag,
    slice: &'w mut [T],
}

impl<T> Deref for ColumnMut<'_, T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        self.slice
    }
}

impl<T> DerefMut for ColumnMut<'_, T> {
    fn deref_mut(&mut self) -> &mut [T] {
        self.slice
    }
}

impl<T> Drop for ColumnMut<'_, T> {
    fn drop(&mut self) {
        self.flag.release_write();
    }
}

/// Préstamo dinámico de lectura de un componente (bloquea su columna para escritura).
pub struct Ref<'w, T> {
    flag: &'w BorrowFlag,
    value: &'w T,
}

impl<T> Deref for Ref<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.value
    }
}

impl<T> Drop for Ref<'_, T> {
    fn drop(&mut self) {
        self.flag.release_read();
    }
}

/// Préstamo dinámico de escritura de un componente (bloquea su columna).
pub struct Mut<'w, T> {
    flag: &'w BorrowFlag,
    value: &'w mut T,
}

impl<T> Deref for Mut<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.value
    }
}

impl<T> DerefMut for Mut<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.value
    }
}

impl<T> Drop for Mut<'_, T> {
    fn drop(&mut self) {
        self.flag.release_write();
    }
}

impl<'w, T> ColumnRef<'w, T> {
    /// Convierte la guarda de columna en guarda de un elemento.
    fn into_single(self, row: usize) -> Option<Ref<'w, T>> {
        let this = ManuallyDrop::new(self);
        let flag = this.flag;
        if let Some(value) = this.slice.get(row) {
            Some(Ref { flag, value })
        } else {
            flag.release_read();
            None
        }
    }
}

impl<'w, T> ColumnMut<'w, T> {
    fn into_single(self, row: usize) -> Option<Mut<'w, T>> {
        let mut this = ManuallyDrop::new(self);
        let flag = this.flag;
        // `take` deja un slice vacío en la guarda olvidada; el préstamo `'w` pasa a `Mut`.
        let slice = std::mem::take(&mut this.slice);
        if let Some(value) = slice.get_mut(row) {
            Some(Mut { flag, value })
        } else {
            flag.release_write();
            None
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Archetype
// ---------------------------------------------------------------------------------------------

/// Conjunto de entidades con exactamente el mismo conjunto de componentes.
#[derive(Debug)]
pub(crate) struct Archetype {
    /// Tipos ordenados (`TypeId: Ord`); `columns[i]` guarda `types[i]`.
    types: Vec<TypeId>,
    columns: Vec<Column>,
    entities: Vec<Entity>,
    /// Caché de transiciones al añadir/quitar un tipo (determinista: `BTreeMap`).
    add_edges: BTreeMap<TypeId, usize>,
    remove_edges: BTreeMap<TypeId, usize>,
}

impl Archetype {
    fn new(infos: &[ComponentInfo]) -> Self {
        let mut infos = infos.to_vec();
        infos.sort_by_key(|i| i.type_id);
        Self {
            types: infos.iter().map(|i| i.type_id).collect(),
            columns: infos.into_iter().map(Column::new).collect(),
            entities: Vec::new(),
            add_edges: BTreeMap::new(),
            remove_edges: BTreeMap::new(),
        }
    }

    pub(crate) fn has(&self, type_id: TypeId) -> bool {
        self.types.binary_search(&type_id).is_ok()
    }

    fn column_index(&self, type_id: TypeId) -> Option<usize> {
        self.types.binary_search(&type_id).ok()
    }

    pub(crate) fn column(&self, type_id: TypeId) -> Option<&Column> {
        self.column_index(type_id).and_then(|i| self.columns.get(i))
    }

    pub(crate) fn column_mut(&mut self, type_id: TypeId) -> Option<&mut Column> {
        self.column_index(type_id)
            .and_then(move |i| self.columns.get_mut(i))
    }

    pub(crate) fn get<T: Component>(&self, row: usize) -> Option<&T> {
        self.column(TypeId::of::<T>())?.as_slice::<T>()?.get(row)
    }

    pub(crate) fn get_mut<T: Component>(&mut self, row: usize) -> Option<&mut T> {
        self.column_mut(TypeId::of::<T>())?
            .as_mut_slice::<T>()?
            .get_mut(row)
    }
}

/// Escritor de bundles: añade cada componente a su columna en el arquetipo destino.
pub struct BundleWriter<'a> {
    archetype: &'a mut Archetype,
    written: usize,
}

impl BundleWriter<'_> {
    /// Añade `value` a su columna. Devuelve `false` si el arquetipo no tiene ese tipo.
    pub fn push<T: Component>(&mut self, value: T) -> bool {
        match self.archetype.column_mut(TypeId::of::<T>()) {
            Some(column) => {
                let ok = column.push(value).is_ok();
                self.written += usize::from(ok);
                ok
            }
            None => false,
        }
    }
}

/// Resultado de mover o quitar una fila: la entidad que pasó a ocupar la fila vacía.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RowMove {
    /// Fila en el arquetipo destino (sin sentido en `remove_row`).
    pub(crate) new_row: usize,
    /// Entidad que se movió a la fila liberada en el arquetipo origen, si la hubo.
    pub(crate) swapped: Option<Entity>,
}

// ---------------------------------------------------------------------------------------------
// Recursos
// ---------------------------------------------------------------------------------------------

struct ResourceCell {
    flag: BorrowFlag,
    type_name: &'static str,
    value: UnsafeCell<Box<dyn Any + Send + Sync>>,
}

// SAFETY: el valor es `Send + Sync`. El acceso mutable a través de `&ResourceCell` solo se da
// con una guarda `ResMut`, que tiene el indicador en modo escritura (exclusión mutua con
// cualquier otra guarda), y los getters sin comprobar no coexisten con `Shared`.
unsafe impl Sync for ResourceCell {}

impl ResourceCell {
    fn get<R: 'static>(&self) -> Option<&R> {
        // SAFETY: lectura compartida; no puede haber `ResMut` vivo (ver doc del módulo).
        let boxed = unsafe { &*self.value.get() };
        boxed.downcast_ref::<R>()
    }

    fn get_mut<R: 'static>(&mut self) -> Option<&mut R> {
        self.value.get_mut().downcast_mut::<R>()
    }

    fn try_borrow<R: 'static>(&self) -> Result<Res<'_, R>, EcsError> {
        if !self.flag.try_read() {
            return Err(EcsError::BorrowConflict(self.type_name));
        }
        // SAFETY: indicador en modo lectura: no hay `ResMut` vivo ni puede crearse mientras
        // viva la guarda.
        let boxed = unsafe { &*self.value.get() };
        if let Some(value) = boxed.downcast_ref::<R>() {
            Ok(Res {
                flag: &self.flag,
                value,
            })
        } else {
            self.flag.release_read();
            Err(EcsError::MissingResource(std::any::type_name::<R>()))
        }
    }

    fn try_borrow_mut<R: 'static>(&self) -> Result<ResMut<'_, R>, EcsError> {
        if !self.flag.try_write() {
            return Err(EcsError::BorrowConflict(self.type_name));
        }
        // SAFETY: indicador en modo escritura: acceso exclusivo al contenido de la celda
        // mientras viva la guarda.
        let boxed = unsafe { &mut *self.value.get() };
        if let Some(value) = boxed.downcast_mut::<R>() {
            Ok(ResMut {
                flag: &self.flag,
                value,
            })
        } else {
            self.flag.release_write();
            Err(EcsError::MissingResource(std::any::type_name::<R>()))
        }
    }
}

/// Préstamo dinámico de lectura de un recurso.
pub struct Res<'w, R> {
    flag: &'w BorrowFlag,
    value: &'w R,
}

impl<R> Deref for Res<'_, R> {
    type Target = R;
    fn deref(&self) -> &R {
        self.value
    }
}

impl<R> Drop for Res<'_, R> {
    fn drop(&mut self) {
        self.flag.release_read();
    }
}

/// Préstamo dinámico de escritura de un recurso.
pub struct ResMut<'w, R> {
    flag: &'w BorrowFlag,
    value: &'w mut R,
}

impl<R> Deref for ResMut<'_, R> {
    type Target = R;
    fn deref(&self) -> &R {
        self.value
    }
}

impl<R> DerefMut for ResMut<'_, R> {
    fn deref_mut(&mut self) -> &mut R {
        self.value
    }
}

impl<R> Drop for ResMut<'_, R> {
    fn drop(&mut self) {
        self.flag.release_write();
    }
}

// ---------------------------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------------------------

/// Arquetipos, registro de tipos de componente y recursos.
#[derive(Default)]
pub(crate) struct Storage {
    archetypes: Vec<Archetype>,
    by_types: BTreeMap<Vec<TypeId>, usize>,
    components: BTreeMap<TypeId, ComponentInfo>,
    resources: BTreeMap<TypeId, ResourceCell>,
}

/// Arquetipo 0: sin componentes (entidades de `spawn_empty`).
pub(crate) const EMPTY_ARCHETYPE: usize = 0;

impl Storage {
    pub(crate) fn new() -> Self {
        let mut storage = Self::default();
        storage.archetype_for(&[]);
        storage
    }

    pub(crate) fn register(&mut self, info: ComponentInfo) {
        self.components.entry(info.type_id).or_insert(info);
    }

    pub(crate) fn archetype(&self, id: usize) -> Option<&Archetype> {
        self.archetypes.get(id)
    }

    pub(crate) fn archetype_mut(&mut self, id: usize) -> Option<&mut Archetype> {
        self.archetypes.get_mut(id)
    }

    /// Arquetipo para un conjunto **ordenado y sin duplicados** de tipos ya registrados.
    /// Devuelve `None` si algún tipo no está registrado.
    pub(crate) fn archetype_for(&mut self, types: &[TypeId]) -> Option<usize> {
        if let Some(&id) = self.by_types.get(types) {
            return Some(id);
        }
        let infos = types
            .iter()
            .map(|t| self.components.get(t).copied())
            .collect::<Option<Vec<_>>>()?;
        let id = self.archetypes.len();
        self.archetypes.push(Archetype::new(&infos));
        self.by_types.insert(types.to_vec(), id);
        Some(id)
    }

    /// Arquetipo de `from` más `added` (registrado).
    pub(crate) fn archetype_with(&mut self, from: usize, added: TypeId) -> Option<usize> {
        let src = self.archetypes.get(from)?;
        if let Some(&id) = src.add_edges.get(&added) {
            return Some(id);
        }
        let mut types = src.types.clone();
        if let Err(pos) = types.binary_search(&added) {
            types.insert(pos, added);
        }
        let id = self.archetype_for(&types)?;
        if let Some(src) = self.archetypes.get_mut(from) {
            src.add_edges.insert(added, id);
        }
        Some(id)
    }

    /// Arquetipo de `from` menos `removed`.
    pub(crate) fn archetype_without(&mut self, from: usize, removed: TypeId) -> Option<usize> {
        let src = self.archetypes.get(from)?;
        if let Some(&id) = src.remove_edges.get(&removed) {
            return Some(id);
        }
        let types: Vec<TypeId> = src
            .types
            .iter()
            .copied()
            .filter(|t| *t != removed)
            .collect();
        let id = self.archetype_for(&types)?;
        if let Some(src) = self.archetypes.get_mut(from) {
            src.remove_edges.insert(removed, id);
        }
        Some(id)
    }

    /// Añade `entity` al arquetipo `id` escribiendo sus componentes con `write`.
    /// `write` debe escribir exactamente un valor en cada columna; si no, la fila se deshace
    /// (se destruye lo escrito) y se devuelve `None`.
    pub(crate) fn push_entity(
        &mut self,
        id: usize,
        entity: Entity,
        write: impl FnOnce(&mut BundleWriter<'_>),
    ) -> Option<usize> {
        let archetype = self.archetypes.get_mut(id)?;
        let row = archetype.entities.len();
        let mut writer = BundleWriter {
            archetype,
            written: 0,
        };
        write(&mut writer);
        let written = writer.written;
        if written != archetype.columns.len()
            || archetype.columns.iter().any(|c| c.len() != row + 1)
        {
            // Bundle inconsistente: deshacer para mantener las columnas alineadas.
            for column in &mut archetype.columns {
                if column.len() > row {
                    column.swap_remove_drop(row);
                }
            }
            return None;
        }
        archetype.entities.push(entity);
        Some(row)
    }

    /// Dos arquetipos distintos a la vez.
    fn pair_mut(&mut self, a: usize, b: usize) -> Option<(&mut Archetype, &mut Archetype)> {
        if a == b {
            return None;
        }
        if a < b {
            let (left, right) = self.archetypes.split_at_mut(b);
            Some((left.get_mut(a)?, right.first_mut()?))
        } else {
            let (left, right) = self.archetypes.split_at_mut(a);
            Some((right.first_mut()?, left.get_mut(b)?))
        }
    }

    /// Mueve la fila `row` de `src` a `dst`. Columnas de `src` que no existen en `dst` se
    /// destruyen, salvo `skip` (que el llamador ya retiró de su columna).
    pub(crate) fn move_row(
        &mut self,
        src: usize,
        row: usize,
        dst: usize,
        skip: Option<TypeId>,
    ) -> Option<RowMove> {
        let (from, to) = self.pair_mut(src, dst)?;
        if row >= from.entities.len() {
            return None;
        }
        for column in &mut from.columns {
            let type_id = column.info.type_id;
            if Some(type_id) == skip {
                continue;
            }
            match to.column_mut(type_id) {
                Some(target) => {
                    column.swap_remove_move_to(row, target);
                }
                None => {
                    column.swap_remove_drop(row);
                }
            }
        }
        let entity = from.entities.swap_remove(row);
        let swapped = from.entities.get(row).copied();
        let new_row = to.entities.len();
        to.entities.push(entity);
        Some(RowMove { new_row, swapped })
    }

    /// Destruye la fila `row` del arquetipo `id`.
    pub(crate) fn remove_row(&mut self, id: usize, row: usize) -> Option<RowMove> {
        let archetype = self.archetypes.get_mut(id)?;
        if row >= archetype.entities.len() {
            return None;
        }
        for column in &mut archetype.columns {
            column.swap_remove_drop(row);
        }
        archetype.entities.swap_remove(row);
        Some(RowMove {
            new_row: row,
            swapped: archetype.entities.get(row).copied(),
        })
    }

    // --- recursos (acceso exclusivo/normal) ---

    pub(crate) fn insert_resource<R: Resource>(&mut self, value: R) -> Option<R> {
        let old = self.resources.insert(
            TypeId::of::<R>(),
            ResourceCell {
                flag: BorrowFlag::default(),
                type_name: std::any::type_name::<R>(),
                value: UnsafeCell::new(Box::new(value)),
            },
        );
        old.and_then(|cell| cell.value.into_inner().downcast::<R>().ok())
            .map(|b| *b)
    }

    pub(crate) fn resource<R: Resource>(&self) -> Option<&R> {
        self.resources.get(&TypeId::of::<R>())?.get::<R>()
    }

    pub(crate) fn resource_mut<R: Resource>(&mut self) -> Option<&mut R> {
        self.resources.get_mut(&TypeId::of::<R>())?.get_mut::<R>()
    }

    pub(crate) fn remove_resource<R: Resource>(&mut self) -> Option<R> {
        let cell = self.resources.remove(&TypeId::of::<R>())?;
        cell.value.into_inner().downcast::<R>().ok().map(|b| *b)
    }

    pub(crate) fn has_resource<R: Resource>(&self) -> bool {
        self.resources.contains_key(&TypeId::of::<R>())
    }

    /// Vista compartida con préstamos dinámicos. Toma `&mut self` a propósito: es lo que
    /// garantiza que los getters sin comprobar no coexisten con las guardas.
    pub(crate) fn shared(&mut self) -> Shared<'_> {
        Shared {
            storage: self,
            _not_exclusive: PhantomData,
        }
    }
}

impl std::fmt::Debug for Storage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Storage")
            .field("archetypes", &self.archetypes.len())
            .field("components", &self.components.len())
            .field("resources", &self.resources.len())
            .finish_non_exhaustive()
    }
}

// ---------------------------------------------------------------------------------------------
// Shared: acceso concurrente con préstamos dinámicos
// ---------------------------------------------------------------------------------------------

/// Vista compartida del almacenamiento, derivada de `&'w mut Storage`.
///
/// Solo da acceso a datos mediante guardas con préstamo dinámico. Es `Copy + Send + Sync`.
#[derive(Clone, Copy)]
pub struct Shared<'w> {
    storage: &'w Storage,
    _not_exclusive: PhantomData<&'w ()>,
}

impl<'w> Shared<'w> {
    /// Número de arquetipos.
    #[must_use]
    pub(crate) fn archetype_count(self) -> usize {
        self.storage.archetypes.len()
    }

    /// Vista restringida de un arquetipo.
    #[must_use]
    pub(crate) fn archetype(self, id: usize) -> Option<ArchetypeView<'w>> {
        self.storage
            .archetypes
            .get(id)
            .map(|archetype| ArchetypeView { archetype })
    }

    pub(crate) fn resource<R: Resource>(self) -> Result<Res<'w, R>, EcsError> {
        self.storage
            .resources
            .get(&TypeId::of::<R>())
            .ok_or(EcsError::MissingResource(std::any::type_name::<R>()))?
            .try_borrow::<R>()
    }

    pub(crate) fn resource_mut<R: Resource>(self) -> Result<ResMut<'w, R>, EcsError> {
        self.storage
            .resources
            .get(&TypeId::of::<R>())
            .ok_or(EcsError::MissingResource(std::any::type_name::<R>()))?
            .try_borrow_mut::<R>()
    }
}

/// Vista restringida de un arquetipo: metadatos y préstamos dinámicos de columnas.
#[derive(Clone, Copy)]
pub struct ArchetypeView<'w> {
    archetype: &'w Archetype,
}

impl<'w> ArchetypeView<'w> {
    /// Tipos de componente, ordenados.
    #[must_use]
    pub fn types(self) -> &'w [TypeId] {
        &self.archetype.types
    }

    /// Entidades, en orden de fila.
    #[must_use]
    pub fn entities(self) -> &'w [Entity] {
        &self.archetype.entities
    }

    #[must_use]
    pub fn len(self) -> usize {
        self.archetype.entities.len()
    }

    #[must_use]
    pub fn is_empty(self) -> bool {
        self.archetype.entities.is_empty()
    }

    #[must_use]
    pub fn has<T: Component>(self) -> bool {
        self.archetype.has(TypeId::of::<T>())
    }

    fn column<T: Component>(self) -> Result<&'w Column, EcsError> {
        self.archetype
            .column(TypeId::of::<T>())
            .ok_or(EcsError::MissingComponentType(std::any::type_name::<T>()))
    }

    /// Préstamo de lectura de la columna de `T`.
    ///
    /// # Errors
    /// [`EcsError::MissingComponentType`] si el arquetipo no tiene `T`;
    /// [`EcsError::BorrowConflict`] si la columna está prestada para escritura.
    pub fn borrow<T: Component>(self) -> Result<ColumnRef<'w, T>, EcsError> {
        self.column::<T>()?.try_borrow::<T>()
    }

    /// Préstamo de escritura de la columna de `T`.
    ///
    /// # Errors
    /// [`EcsError::MissingComponentType`] si el arquetipo no tiene `T`;
    /// [`EcsError::BorrowConflict`] si la columna ya está prestada.
    pub fn borrow_mut<T: Component>(self) -> Result<ColumnMut<'w, T>, EcsError> {
        self.column::<T>()?.try_borrow_mut::<T>()
    }

    /// Préstamo de lectura de un único componente.
    pub(crate) fn get<T: Component>(self, row: usize) -> Result<Option<Ref<'w, T>>, EcsError> {
        Ok(self.borrow::<T>()?.into_single(row))
    }

    /// Préstamo de escritura de un único componente.
    pub(crate) fn get_mut<T: Component>(self, row: usize) -> Result<Option<Mut<'w, T>>, EcsError> {
        Ok(self.borrow_mut::<T>()?.into_single(row))
    }
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[derive(Debug)]
    struct Counted(Arc<AtomicUsize>, u64);
    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    #[repr(align(64))]
    struct Aligned(u8);

    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Zst;

    #[test]
    fn column_push_get_swap_remove() {
        let mut col = Column::new(ComponentInfo::of::<u32>());
        for i in 0..100_u32 {
            assert!(col.push(i).is_ok());
        }
        assert!(col.push(1.0_f32).is_err());
        assert_eq!(col.len(), 100);
        assert_eq!(col.swap_remove_take::<u32>(0), Some(0));
        // El último (99) ocupa la fila 0.
        assert_eq!(col.as_slice::<u32>().and_then(|s| s.first()), Some(&99));
        assert_eq!(col.swap_remove_take::<u32>(500), None);
        assert_eq!(col.swap_remove_take::<i32>(0), None);
    }

    #[test]
    fn column_drops_every_element_once() {
        let drops = Arc::new(AtomicUsize::new(0));
        {
            let mut col = Column::new(ComponentInfo::of::<Counted>());
            for i in 0..10 {
                assert!(col.push(Counted(drops.clone(), i)).is_ok());
            }
            assert!(col.swap_remove_drop(3));
            assert_eq!(drops.load(Ordering::SeqCst), 1);
            let taken = col.swap_remove_take::<Counted>(0);
            assert_eq!(drops.load(Ordering::SeqCst), 1);
            drop(taken);
            assert_eq!(drops.load(Ordering::SeqCst), 2);
        }
        assert_eq!(drops.load(Ordering::SeqCst), 10);
    }

    #[test]
    fn column_respects_alignment() {
        let mut col = Column::new(ComponentInfo::of::<Aligned>());
        for i in 0..33 {
            assert!(col.push(Aligned(i)).is_ok());
        }
        let slice = col.as_slice::<Aligned>().unwrap_or(&[]);
        assert_eq!(slice.len(), 33);
        for (i, v) in slice.iter().enumerate() {
            assert_eq!(std::ptr::from_ref(v).addr() % 64, 0);
            assert_eq!(usize::from(v.0), i);
        }
    }

    #[test]
    fn column_zero_sized() {
        let mut col = Column::new(ComponentInfo::of::<Zst>());
        for _ in 0..1000 {
            assert!(col.push(Zst).is_ok());
        }
        assert_eq!(col.len(), 1000);
        assert_eq!(col.swap_remove_take::<Zst>(10), Some(Zst));
        assert_eq!(col.as_slice::<Zst>().map(<[Zst]>::len), Some(999));
    }

    #[test]
    fn move_between_columns() {
        let drops = Arc::new(AtomicUsize::new(0));
        let mut a = Column::new(ComponentInfo::of::<Counted>());
        let mut b = Column::new(ComponentInfo::of::<Counted>());
        let mut wrong = Column::new(ComponentInfo::of::<u8>());
        for i in 0..4 {
            assert!(a.push(Counted(drops.clone(), i)).is_ok());
        }
        assert!(a.swap_remove_move_to(1, &mut b));
        assert!(!a.swap_remove_move_to(0, &mut wrong));
        assert_eq!((a.len(), b.len()), (3, 1));
        assert_eq!(b.as_slice::<Counted>().map(|s| s[0].1), Some(1));
        drop(a);
        drop(b);
        assert_eq!(drops.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn borrow_flags_enforce_aliasing_rules() {
        let mut col = Column::new(ComponentInfo::of::<u32>());
        assert!(col.push(5_u32).is_ok());
        {
            let r1 = col.try_borrow::<u32>();
            let r2 = col.try_borrow::<u32>();
            assert!(r1.is_ok() && r2.is_ok());
            assert!(matches!(
                col.try_borrow_mut::<u32>(),
                Err(EcsError::BorrowConflict(_))
            ));
        }
        {
            let w = col.try_borrow_mut::<u32>();
            assert!(w.is_ok());
            assert!(col.try_borrow::<u32>().is_err());
            assert!(col.try_borrow_mut::<u32>().is_err());
        }
        assert!(col.try_borrow_mut::<u32>().is_ok());
        assert!(col.try_borrow::<f32>().is_err());
    }

    #[test]
    fn single_guards_release_flags() {
        let mut col = Column::new(ComponentInfo::of::<u32>());
        assert!(col.push(5_u32).is_ok());
        let missing = col
            .try_borrow_mut::<u32>()
            .ok()
            .and_then(|g| g.into_single(9));
        assert!(missing.is_none());
        {
            let one = col
                .try_borrow_mut::<u32>()
                .ok()
                .and_then(|g| g.into_single(0));
            assert!(one.is_some());
            assert!(col.try_borrow::<u32>().is_err());
        }
        let read = col.try_borrow::<u32>().ok().and_then(|g| g.into_single(0));
        assert_eq!(read.as_deref(), Some(&5));
    }

    #[test]
    fn resources_guarded() {
        let mut storage = Storage::new();
        assert!(storage.insert_resource(7_u64).is_none());
        assert_eq!(storage.insert_resource(8_u64), Some(7));
        let shared = storage.shared();
        {
            let mut w = shared.resource_mut::<u64>();
            assert!(w.is_ok());
            if let Ok(w) = w.as_mut() {
                **w += 1;
            }
            assert!(shared.resource::<u64>().is_err());
        }
        assert_eq!(shared.resource::<u64>().map(|r| *r).ok(), Some(9));
        assert!(matches!(
            shared.resource::<u8>(),
            Err(EcsError::MissingResource(_))
        ));
        assert_eq!(storage.remove_resource::<u64>(), Some(9));
    }
}
