//! [`Services`]: what modules offer each other at startup, found by
//! interface (a trait), like COM's `QueryInterface`.
//!
//! ```ignore
//! // the winit module, in configure:
//! cx.provide::<dyn NativeWindowProvider>(Arc::new(provider))?;
//! // the render module, configured after it:
//! let windows = cx.query::<dyn NativeWindowProvider>();
//! ```
//!
//! - **Keyed by the interface's type.** `TypeId::of::<dyn Trait>()` is a
//!   valid key: a trait object is a type like any other. `T: ?Sized` is what
//!   allows `T` to be a `dyn Trait` (unsized: its size depends on what's
//!   behind it).
//! - **Stored as `Arc<T>`**, boxed as `dyn Any` so one map holds every
//!   interface; `query` downcasts back (a checked cast: the key guarantees
//!   it succeeds). `Arc<dyn Trait>` is Rust's interface pointer: shared,
//!   reference counted, calls through a vtable.
//! - **The interface is defined where both sides can see it** (as a C++
//!   header both include): a crate both depend on, e.g. enso-engine's
//!   [`window`](crate::window) module.
//! - Modules provide in [`configure`](crate::Module::configure), so a
//!   module sees services of the modules listed *before* it.

use std::{
    any::{Any, TypeId, type_name},
    collections::HashMap,
    sync::Arc,
};

/// Services by interface. See the [module docs](self).
#[derive(Default)]
pub struct Services {
    /// `TypeId::of::<T>()` → `Box<Arc<T>>`, plus who provided it.
    map: HashMap<TypeId, Entry>,
}

struct Entry {
    service: Box<dyn Any + Send + Sync>,
    provider: String,
}

/// [`Services::provide`] for an interface someone already provides.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{interface} is already provided by {provider:?}")]
pub struct AlreadyProvided {
    pub interface: &'static str,
    pub provider: String,
}

impl Services {
    pub fn new() -> Self {
        Self::default()
    }

    /// Offer `service` as interface `T` (usually `dyn SomeTrait`). The first
    /// provider of an interface keeps it: a second is an error, not a
    /// silent replacement.
    pub fn provide<T>(&mut self, provider: &str, service: Arc<T>) -> Result<(), AlreadyProvided>
    where
        T: ?Sized + Send + Sync + 'static,
    {
        if let Some(entry) = self.map.get(&TypeId::of::<T>()) {
            return Err(AlreadyProvided { interface: type_name::<T>(), provider: entry.provider.clone() });
        }
        let entry = Entry { service: Box::new(service), provider: provider.to_owned() };
        self.map.insert(TypeId::of::<T>(), entry);
        Ok(())
    }

    /// The service offered as interface `T`, if any.
    pub fn query<T>(&self) -> Option<Arc<T>>
    where
        T: ?Sized + Send + Sync + 'static,
    {
        self.map.get(&TypeId::of::<T>())?.service.downcast_ref::<Arc<T>>().cloned()
    }

    /// Who provides interface `T` (a module's name).
    pub fn provider<T>(&self) -> Option<&str>
    where
        T: ?Sized + 'static,
    {
        self.map.get(&TypeId::of::<T>()).map(|entry| entry.provider.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    trait Greeter: Send + Sync {
        fn greet(&self) -> String;
    }

    trait Counter: Send + Sync {
        fn count(&self) -> u32;
    }

    struct English;
    impl Greeter for English {
        fn greet(&self) -> String {
            "hello".into()
        }
    }

    /// One object, two interfaces.
    struct Both;
    impl Greeter for Both {
        fn greet(&self) -> String {
            "both".into()
        }
    }
    impl Counter for Both {
        fn count(&self) -> u32 {
            2
        }
    }

    #[test]
    fn query_finds_what_was_provided_by_interface() {
        let mut services = Services::new();
        assert!(services.query::<dyn Greeter>().is_none());
        services.provide::<dyn Greeter>("en", Arc::new(English)).unwrap();
        assert_eq!(services.query::<dyn Greeter>().unwrap().greet(), "hello");
        assert_eq!(services.provider::<dyn Greeter>(), Some("en"));
        assert!(services.query::<dyn Counter>().is_none());
    }

    #[test]
    fn one_object_can_provide_several_interfaces() {
        let mut services = Services::new();
        let both = Arc::new(Both);
        services.provide::<dyn Greeter>("both", both.clone()).unwrap();
        services.provide::<dyn Counter>("both", both).unwrap();
        assert_eq!(services.query::<dyn Greeter>().unwrap().greet(), "both");
        assert_eq!(services.query::<dyn Counter>().unwrap().count(), 2);
    }

    #[test]
    fn the_first_provider_keeps_an_interface() {
        let mut services = Services::new();
        services.provide::<dyn Greeter>("first", Arc::new(English)).unwrap();
        let err = services.provide::<dyn Greeter>("second", Arc::new(Both)).unwrap_err();
        assert_eq!(err.provider, "first");
        assert!(err.interface.contains("Greeter"), "{}", err.interface);
        assert_eq!(services.query::<dyn Greeter>().unwrap().greet(), "hello");
    }

    #[test]
    fn concrete_types_work_too() {
        let mut services = Services::new();
        services.provide::<u32>("n", Arc::new(7)).unwrap();
        assert_eq!(*services.query::<u32>().unwrap(), 7);
    }
}
