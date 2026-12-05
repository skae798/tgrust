use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use anyhow::{Result, ensure};

const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_ITEMS: usize = 16;
type Entry = (String, Arc<Vec<u8>>);

/// Session-local image capabilities. The protocol never accepts local file paths.
#[derive(Default, Clone)]
pub struct MediaStore(Arc<Mutex<VecDeque<Entry>>>);

impl MediaStore {
    pub fn insert(&self, bytes: Vec<u8>) -> Result<String> {
        ensure!(bytes.len() <= MAX_BYTES / 2, "Предпросмотр слишком большой");
        let mut random = [0_u8; 24];
        getrandom::fill(&mut random)
            .map_err(|_| anyhow::anyhow!("Нет источника случайных чисел"))?;
        let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut entries = self.0.lock().unwrap_or_else(|error| error.into_inner());
        while entries.len() >= MAX_ITEMS
            || entries.iter().map(|(_, data)| data.len()).sum::<usize>() + bytes.len() > MAX_BYTES
        {
            entries.pop_front();
        }
        entries.push_back((token.clone(), Arc::new(bytes)));
        Ok(token)
    }

    pub fn get(&self, token: &str) -> Option<Arc<Vec<u8>>> {
        if token.len() != 48 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        self.0
            .lock()
            .ok()?
            .iter()
            .find(|(key, _)| key == token)
            .map(|(_, data)| data.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn images_are_bounded_capabilities_and_paths_are_rejected() {
        let store = MediaStore::default();
        let first = store.insert(vec![1]).unwrap();
        assert_eq!(store.get(&first).unwrap().as_slice(), &[1]);
        assert!(store.get("../../etc/passwd").is_none());
        for _ in 0..MAX_ITEMS {
            store.insert(vec![2]).unwrap();
        }
        assert!(store.get(&first).is_none());
        assert!(store.insert(vec![0; MAX_BYTES]).is_err());
    }
}
