#![doc = include_str!("../README.md")]

/// ABI negotiation shared with the native host.
pub mod contract;
pub use contract::*;

/// ClassInfo input preprocessing shared by the host and CoreLibrary.
pub mod type_language;

/// WIT-level access for addons implementing the full parser world.
#[cfg(feature = "guest")]
pub mod bindings {
    wit_bindgen::generate!({
        path: "wit",
        world: "parser-addon",
        generate_unused_types: true,
        pub_export_macro: true,
    });
}

#[cfg(feature = "guest")]
mod guest;
#[cfg(feature = "guest")]
pub mod analysis;
#[cfg(feature = "guest")]
pub mod inputs;
#[cfg(feature = "guest")]
mod registration;
#[cfg(feature = "guest")]
pub use bindings::nlaocs::skript_parser_addon::types as wit;
#[cfg(feature = "guest")]
pub use guest::{Addon, HostProfile};
#[cfg(feature = "guest")]
pub use registration::{ActiveBindings, Bindings, Handler, syntax_handler};

/// Export an [Addon] or a complete implementation of the generated guest traits.
#[cfg(feature = "guest")]
#[macro_export]
macro_rules! export {
    ($addon:ident) => {
        $crate::bindings::export!($addon with_types_in $crate::bindings);
    };
}
