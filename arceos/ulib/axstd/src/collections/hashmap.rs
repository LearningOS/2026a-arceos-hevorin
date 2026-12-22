//! A minimal hash map for `no_std` environments.
//!
//! This is an open-addressing map with linear probing. It exists because
//! `alloc` cannot provide `HashMap`: a std-style map seeds its hasher from OS
//! entropy, which a kernel does not have. The hasher used here is `SipHasher13`
//! with a fixed key, so hashing is deterministic across runs.

use alloc::vec::Vec;
use core::borrow::Borrow;
use core::hash::{BuildHasher, Hash, Hasher};

/// The state of a slot in the backing table.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotState {
    /// Never written; probing stops here when the key is absent.
    Empty,
    /// Written and then removed; probing must continue past it.
    Deleted,
    /// Holds a live key-value pair.
    Occupied,
}

/// A hash map with a default hasher suitable for `no_std` use.
pub struct HashMap<K, V, S = DefaultHashBuilder> {
    /// Backing table. A slot not marked `Occupied` holds `None`.
    table: Vec<Option<(K, V)>>,
    /// Per-slot state, parallel to `table`.
    states: Vec<SlotState>,
    /// Number of live entries.
    len: usize,
    /// Builds the hasher used for every lookup.
    hasher: S,
}

impl<K, V> HashMap<K, V, DefaultHashBuilder> {
    /// Creates an empty map.
    pub fn new() -> Self {
        Self::with_hasher(DefaultHashBuilder)
    }

    /// Creates an empty map with room for at least `capacity` entries.
    pub fn with_capacity(capacity: usize) -> Self {
        Self::with_capacity_and_hasher(capacity, DefaultHashBuilder)
    }
}

impl<K, V, S> HashMap<K, V, S> {
    /// Creates an empty map using the given hasher.
    pub const fn with_hasher(hasher: S) -> Self {
        Self {
            table: Vec::new(),
            states: Vec::new(),
            len: 0,
            hasher,
        }
    }

    /// Creates an empty map with the given capacity and hasher.
    pub fn with_capacity_and_hasher(capacity: usize, hasher: S) -> Self {
        let mut map = Self::with_hasher(hasher);
        map.init_table(capacity);
        map
    }

    /// Returns the number of entries.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if the map holds no entries.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Removes all entries, keeping the backing allocation.
    pub fn clear(&mut self) {
        self.table.clear();
        self.states.clear();
        self.len = 0;
    }

    /// Iterates over the entries in unspecified order.
    pub fn iter(&self) -> Iter<'_, K, V> {
        Iter {
            inner: self.table.iter(),
            remaining: self.len,
        }
    }

    /// Allocates a table able to hold `capacity` entries.
    ///
    /// This only reserves slots; no key is ever hashed, so it does not require
    /// `K: Hash + Eq`.
    fn init_table(&mut self, capacity: usize) {
        if capacity == 0 {
            return;
        }
        // Keep the load factor at or below 3/4 so probe chains stay short.
        let required_slots = capacity * 4 / 3 + 1;
        let mut slots = 8;
        while slots < required_slots {
            slots *= 2;
        }
        self.table.resize_with(slots, || None);
        self.states.resize(slots, SlotState::Empty);
    }
}

impl<K: Hash + Eq, V, S: BuildHasher> HashMap<K, V, S> {
    /// Returns the number of slots in the backing table.
    fn slot_count(&self) -> usize {
        self.states.len()
    }

    /// Hashes `key` into an unmodded hash value.
    fn hash_key<Q: Hash + ?Sized>(&self, key: &Q) -> usize {
        let mut h = self.hasher.build_hasher();
        key.hash(&mut h);
        h.finish() as usize
    }

    /// Finds the slot holding `key`, or the first slot usable for inserting it.
    ///
    /// Returns `(index, found)`.
    fn probe<Q>(&self, key: &Q, table_len: usize) -> (usize, bool)
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        if table_len == 0 {
            return (0, false);
        }
        let mut idx = self.hash_key(key) % table_len;
        for _ in 0..table_len {
            match self.states[idx] {
                // An empty slot ends the search for a missing key. A deleted
                // slot does not: the key may sit further along the chain.
                SlotState::Empty => return (idx, false),
                SlotState::Deleted => {}
                SlotState::Occupied => {
                    if let Some((k, _)) = &self.table[idx] {
                        if k.borrow() == key {
                            return (idx, true);
                        }
                    }
                }
            }
            idx = (idx + 1) % table_len;
        }
        (idx, false)
    }

    /// Grows the table so it can hold at least `additional` more entries.
    fn reserve(&mut self, additional: usize) {
        let needed = self.len + additional;
        if needed == 0 {
            return;
        }
        // Keep the load factor at or below 3/4 so probe chains stay short.
        let required_slots = needed * 4 / 3 + 1;
        if self.slot_count() >= required_slots {
            return;
        }
        let mut new_slots = 8;
        while new_slots < required_slots {
            new_slots *= 2;
        }
        self.rehash(new_slots);
    }

    /// Rebuilds the table with `new_slots` slots, dropping tombstones.
    fn rehash(&mut self, new_slots: usize) {
        let old_table = core::mem::take(&mut self.table);
        let old_states = core::mem::take(&mut self.states);
        self.table.resize_with(new_slots, || None);
        self.states.resize(new_slots, SlotState::Empty);

        for (slot, state) in old_table.into_iter().zip(old_states) {
            if state == SlotState::Occupied {
                if let Some((k, v)) = slot {
                    // Keys are unique here, and the table already fits, so this
                    // cannot recurse into `reserve`.
                    self.insert_unique(k, v);
                }
            }
        }
    }

    /// Inserts an entry known to be absent, without growing the table.
    fn insert_unique(&mut self, key: K, value: V) {
        let n = self.slot_count();
        debug_assert!(n > 0);
        let (idx, _) = self.probe(&key, n);
        self.states[idx] = SlotState::Occupied;
        self.table[idx] = Some((key, value));
        self.len += 1;
    }
}

impl<K: Hash + Eq, V, S: BuildHasher> HashMap<K, V, S> {
    /// Inserts a key-value pair, returning the previous value if the key existed.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        if self.slot_count() == 0 {
            self.rehash(8);
        }
        let n = self.slot_count();
        let (idx, found) = self.probe(&key, n);
        if found {
            let slot = self.table[idx].as_mut().expect("occupied slot holds a pair");
            return Some(core::mem::replace(&mut slot.1, value));
        }
        // Grow before inserting if this entry would push past the load factor.
        if (self.len + 1) * 4 > n * 3 {
            self.reserve(1);
            self.insert_unique(key, value);
            return None;
        }
        self.states[idx] = SlotState::Occupied;
        self.table[idx] = Some((key, value));
        self.len += 1;
        None
    }

    /// Returns a reference to the value stored for `key`.
    pub fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let (idx, found) = self.probe(key, self.slot_count());
        if found {
            self.table[idx].as_ref().map(|(_, v)| v)
        } else {
            None
        }
    }

    /// Returns a mutable reference to the value stored for `key`.
    pub fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let (idx, found) = self.probe(key, self.slot_count());
        if found {
            self.table[idx].as_mut().map(|(_, v)| v)
        } else {
            None
        }
    }

    /// Returns `true` if the map contains `key`.
    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.probe(key, self.slot_count()).1
    }

    /// Removes `key`, returning its value if it was present.
    pub fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let (idx, found) = self.probe(key, self.slot_count());
        if !found {
            return None;
        }
        let pair = self.table[idx].take();
        // Leave a tombstone: marking the slot `Empty` would cut a probe chain
        // and hide keys that collide past this point.
        self.states[idx] = SlotState::Deleted;
        self.len -= 1;
        pair.map(|(_, v)| v)
    }
}

impl<K, V, S> HashMap<K, V, S> {
    /// Iterates over the keys in unspecified order.
    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.iter().map(|(k, _)| k)
    }

    /// Iterates over the values in unspecified order.
    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.iter().map(|(_, v)| v)
    }
}

impl<K, V> Default for HashMap<K, V, DefaultHashBuilder> {
    fn default() -> Self {
        Self::new()
    }
}

/// Iterator over the entries of a [`HashMap`].
pub struct Iter<'a, K, V> {
    inner: core::slice::Iter<'a, Option<(K, V)>>,
    remaining: usize,
}

impl<'a, K, V> Iterator for Iter<'a, K, V> {
    type Item = (&'a K, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        for slot in self.inner.by_ref() {
            if let Some((k, v)) = slot {
                self.remaining -= 1;
                return Some((k, v));
            }
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl<K, V> ExactSizeIterator for Iter<'_, K, V> {}

impl<'a, K, V, S> IntoIterator for &'a HashMap<K, V, S> {
    type Item = (&'a K, &'a V);
    type IntoIter = Iter<'a, K, V>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<K: Hash + Eq, V, S: BuildHasher> Extend<(K, V)> for HashMap<K, V, S> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
        let iter = iter.into_iter();
        self.reserve(iter.size_hint().0);
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
}

impl<K: Hash + Eq, V, S: BuildHasher + Default> FromIterator<(K, V)> for HashMap<K, V, S> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let iter = iter.into_iter();
        let mut map = Self::with_capacity_and_hasher(iter.size_hint().0, S::default());
        map.extend(iter);
        map
    }
}

/// The hasher [`HashMap`] uses when no other hasher is supplied.
///
/// This is FNV-1a, a small non-cryptographic hash. SipHash is not used because
/// `SipHasher13` lives in `std` (it needs OS entropy for its key) and
/// `core::hash::SipHasher` is deprecated. FNV-1a is dependency-free and has
/// good distribution for the short string keys typical of an in-kernel map.
///
/// It is **not** resistant to hash-flooding: do not expose a map keyed by
/// untrusted input without switching to a randomised hasher.
#[derive(Clone, Copy, Default)]
pub struct DefaultHashBuilder;

impl BuildHasher for DefaultHashBuilder {
    type Hasher = FnvHasher;

    fn build_hasher(&self) -> Self::Hasher {
        FnvHasher::default()
    }
}

/// FNV-1a 64-bit hasher.
#[derive(Clone, Copy)]
pub struct FnvHasher {
    state: u64,
}

impl Default for FnvHasher {
    fn default() -> Self {
        Self {
            // FNV offset basis for 64-bit.
            state: 0xcbf2_9ce4_8422_2325,
        }
    }
}

impl Hasher for FnvHasher {
    fn finish(&self) -> u64 {
        self.state
    }

    fn write(&mut self, bytes: &[u8]) {
        // FNV-1a: xor the byte in first, then multiply by the prime.
        for b in bytes {
            self.state ^= *b as u64;
            self.state = self.state.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}