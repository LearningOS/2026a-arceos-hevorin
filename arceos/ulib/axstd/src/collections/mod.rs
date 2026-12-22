//! Collection types.
//!
//! This mirrors [`alloc::collections`] and additionally provides [`HashMap`],
//! which `alloc` itself does not offer: a std-style hash map seeds its hasher
//! from OS entropy, and a kernel has no such source.

#[doc(no_inline)]
pub use alloc::collections::*;

mod hashmap;

pub use self::hashmap::{DefaultHashBuilder, HashMap, Iter};