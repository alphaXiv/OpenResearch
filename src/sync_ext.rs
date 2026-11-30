use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Takes a std lock whether or not a holder panicked: one panic while holding
/// a lock must not fail every later use in a process that owns every chat.
pub(crate) trait LockExt<T: ?Sized> {
    fn lock_or_recover(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> LockExt<T> for Mutex<T> {
    fn lock_or_recover(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) trait RwLockExt<T: ?Sized> {
    fn read_or_recover(&self) -> RwLockReadGuard<'_, T>;
    fn write_or_recover(&self) -> RwLockWriteGuard<'_, T>;
}

impl<T: ?Sized> RwLockExt<T> for RwLock<T> {
    fn read_or_recover(&self) -> RwLockReadGuard<'_, T> {
        self.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write_or_recover(&self) -> RwLockWriteGuard<'_, T> {
        self.write().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_poisoned_lock_still_yields_its_data() {
        let mutex = Arc::new(Mutex::new(1));
        let rwlock = Arc::new(RwLock::new(2));
        let (held_mutex, held_rwlock) = (mutex.clone(), rwlock.clone());
        std::thread::spawn(move || {
            let _mutex = held_mutex.lock().unwrap();
            let _rwlock = held_rwlock.write().unwrap();
            panic!("poison both locks");
        })
        .join()
        .unwrap_err();
        assert!(mutex.is_poisoned() && rwlock.is_poisoned());

        *mutex.lock_or_recover() += 1;
        *rwlock.write_or_recover() += 1;
        assert_eq!(*mutex.lock_or_recover(), 2);
        assert_eq!(*rwlock.read_or_recover(), 3);
    }
}
