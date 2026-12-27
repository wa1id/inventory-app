//! A small type map for shared kernel services (an event hub, the identity
//! service, a file store). Areas insert theirs during [`boot`](crate::boot);
//! request handlers read them from the API state with [`Services::get`].
//!
//! This keeps each area's state in the area's own files: nobody adds fields to
//! a shared struct.

use std::any::{Any, TypeId, type_name};
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use crate::error::Error;

type Entry = (Arc<dyn Any + Send + Sync>, &'static str);

/// Collects services during start-up.
#[derive(Default)]
pub struct ServicesBuilder {
    map: HashMap<TypeId, Entry>,
}

impl fmt::Debug for ServicesBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.map.values().map(|(_, name)| name))
            .finish()
    }
}

impl ServicesBuilder {
    /// An empty builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds (or replaces) the service of type `T`.
    pub fn insert<T: Send + Sync + 'static>(&mut self, service: T) -> &mut Self {
        self.map
            .insert(TypeId::of::<T>(), (Arc::new(service), type_name::<T>()));
        self
    }

    /// A service inserted earlier in start-up (areas start in a fixed order,
    /// see [`boot::start`](crate::boot::start)).
    pub fn get<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        get(&self.map)
    }

    /// Freezes the map.
    pub fn build(self) -> Services {
        Services {
            map: Arc::new(self.map),
        }
    }
}

/// Read-only services, cheap to clone.
#[derive(Clone, Default)]
pub struct Services {
    map: Arc<HashMap<TypeId, Entry>>,
}

impl fmt::Debug for Services {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.map.values().map(|(_, name)| name))
            .finish()
    }
}

impl Services {
    /// The service of type `T`, if an area registered one.
    pub fn get<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        get(&self.map)
    }

    /// The service of type `T`, or an internal error naming it.
    pub fn require<T: Send + Sync + 'static>(&self) -> Result<Arc<T>, Error> {
        self.get::<T>().ok_or_else(|| {
            Error::internal(format!("service {} was not registered", type_name::<T>()))
        })
    }
}

fn get<T: Send + Sync + 'static>(map: &HashMap<TypeId, Entry>) -> Option<Arc<T>> {
    map.get(&TypeId::of::<T>())
        .and_then(|(any, _)| Arc::clone(any).downcast::<T>().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    struct Hub(u8);

    #[test]
    fn stores_by_type() {
        let mut b = ServicesBuilder::new();
        b.insert(Hub(7));
        assert_eq!(*b.get::<Hub>().unwrap(), Hub(7));
        let s = b.build();
        assert_eq!(*s.require::<Hub>().unwrap(), Hub(7));
        assert!(s.get::<String>().is_none());
        assert!(s.require::<String>().is_err());
    }
}
