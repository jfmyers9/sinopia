//! A thread-local in-memory Keychain for all unit tests. No OS access.
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};
thread_local! {
    static ITEMS:RefCell<HashMap<String,Vec<u8>>> = RefCell::new(HashMap::new());
    static NEXT:Cell<u128> = const {Cell::new(0)};
    pub(super) static LOCKED:Cell<bool> = const {Cell::new(false)};
}

pub fn new_id() -> Option<[u8; 16]> {
    NEXT.set(NEXT.get() + 1);
    Some(NEXT.get().to_be_bytes())
}
pub fn read(id: &str, output: &mut [u8]) -> Option<usize> {
    if LOCKED.get() {
        return None;
    }
    ITEMS.with_borrow(|items| {
        let record = items.get(id)?;
        output.get_mut(..record.len())?.copy_from_slice(record);
        Some(record.len())
    })
}
pub fn save(id: &str, input: &[u8], update: bool) -> bool {
    ITEMS.with_borrow_mut(|items| {
        if LOCKED.get() || items.contains_key(id) != update {
            return false;
        }
        items.insert(id.to_owned(), input.to_vec());
        true
    })
}
pub fn delete(id: &str) -> bool {
    if LOCKED.get() {
        return false;
    }
    ITEMS.with_borrow_mut(|items| {
        items.remove(id);
    });
    true
}
