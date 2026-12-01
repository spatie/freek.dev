use laravel::config::{Config, cache::StoreConfig};

pub fn configure(config: &mut Config) {
    // Native cache values and expiration timestamps are not PHP cache records.
    for store in config.cache.stores.values_mut() {
        if let StoreConfig::Database(store) = store {
            store.table = "rust_cache".into();
            store.lock_table = "rust_cache_locks".into();
        }
    }
}
