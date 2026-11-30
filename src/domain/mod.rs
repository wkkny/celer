//! The pure core: data and rules with no GPUI, no SQLite and no
//! whatsapp-rust. Everything else depends on this module, never the reverse.

pub mod ids;
pub mod model;
pub mod protocol;
pub mod session;
