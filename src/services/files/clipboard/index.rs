use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

use super::entry::{ContentDigest, Entry, EntryId};

#[derive(Clone, Copy, PartialEq)]
pub struct Limits {
    pub entry_count: usize,
    pub total_bytes: u64,
    pub entry_bytes: u64,
}

impl Limits {
    pub fn cap(self, other: Limits) -> Limits {
        Limits {
            entry_count: self.entry_count.min(other.entry_count),
            total_bytes: self.total_bytes.min(other.total_bytes),
            entry_bytes: self.entry_bytes.min(other.entry_bytes),
        }
    }
}

#[derive(Default)]
pub struct Index {
    pub entries: Vec<Entry>,
}

impl Index {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(bytes).ok()?;
        let entries = value["entries"]
            .as_array()?
            .iter()
            .map(Entry::from_json)
            .collect::<Option<_>>()?;
        Some(Index { entries })
    }

    pub fn serialize(&self) -> Vec<u8> {
        let entries: Vec<Value> = self.entries.iter().map(Entry::to_json).collect();
        json!({ "entries": entries }).to_string().into_bytes()
    }

    pub fn add(&mut self, entry: Entry) -> Vec<EntryId> {
        let (equal_entries, other_entries) = std::mem::take(&mut self.entries)
            .into_iter()
            .partition::<Vec<Entry>, _>(|other_entry| {
                other_entry.digest == entry.digest || other_entry.id == entry.id
            });
        self.entries = other_entries;
        let mut entries = equal_entries;
        entries.push(entry);
        entries.sort_by_key(|entry| entry.time_ms);
        let Some(newest_entry) = entries.pop() else {
            return Vec::new();
        };
        let index = self
            .entries
            .partition_point(|other_entry| other_entry.time_ms > newest_entry.time_ms);
        let newest_id = newest_entry.id.clone();
        self.entries.insert(index, newest_entry);
        entries
            .into_iter()
            .map(|entry| entry.id)
            .filter(|id| *id != newest_id)
            .collect()
    }

    pub fn find_content(&self, digest: &ContentDigest) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| entry.digest == *digest)
    }

    pub fn compute_free_bytes(&self, limits: &Limits) -> u64 {
        if self.entries.len() >= limits.entry_count {
            return 0;
        }
        let stored_bytes: u64 = self
            .entries
            .iter()
            .map(|entry| entry.size_bytes)
            .filter(|size_bytes| *size_bytes <= limits.total_bytes)
            .sum();
        limits.total_bytes.saturating_sub(stored_bytes)
    }

    pub fn evict(&mut self, limits: &Limits) -> Vec<EntryId> {
        let mut total_bytes = 0;
        let mut evicted_ids = Vec::new();
        for (position, entry) in std::mem::take(&mut self.entries).into_iter().enumerate() {
            let is_kept = if entry.size_bytes > limits.total_bytes {
                position == 0
            } else {
                total_bytes += entry.size_bytes;
                total_bytes <= limits.total_bytes && self.entries.len() < limits.entry_count
            };
            if is_kept {
                self.entries.push(entry);
            } else {
                evicted_ids.push(entry.id);
            }
        }
        evicted_ids
    }

    pub fn compute_next_time(&self) -> u64 {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as u64);
        let newest_ms = self.entries.first().map_or(0, |entry| entry.time_ms);
        now_ms.max(newest_ms + 1)
    }
}
