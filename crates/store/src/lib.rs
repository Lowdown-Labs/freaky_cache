#![forbid(unsafe_code)]

pub mod dump;
mod entry;
mod shard;
mod sketch;

pub use entry::Entry;
pub use shard::Shard;
pub use sketch::CountMinSketch;

use bytes::Bytes;
use dump::{DumpHeader, DumpRecord, DumpStats};
use std::fs::File;
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bgsave {
    Started,
    AlreadyRunning,
}

struct FlagGuard {
    flag: Arc<AtomicBool>,
    armed: bool,
}
impl FlagGuard {
    fn new(flag: Arc<AtomicBool>) -> Self {
        FlagGuard { flag, armed: true }
    }
    fn disarm(mut self) {
        self.armed = false;
    }
}
impl Drop for FlagGuard {
    fn drop(&mut self) {
        if self.armed {
            self.flag.store(false, std::sync::atomic::Ordering::Release);
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn shard_hash(key: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for &b in key {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub struct Store {
    shards: Vec<Mutex<Shard>>,
    mask: usize,
    budget_bytes: usize,
    default_dump_path: PathBuf,
    hits: std::sync::atomic::AtomicU64,
    misses: std::sync::atomic::AtomicU64,
    sets: std::sync::atomic::AtomicU64,
    dump_in_progress: Arc<AtomicBool>,
}

impl Store {
    pub fn new(total_budget_bytes: usize, shard_count: usize) -> Store {
        let n = shard_count.next_power_of_two().max(1);
        let per = (total_budget_bytes / n).max(1);
        let shards = (0..n).map(|_| Mutex::new(Shard::new(per))).collect();
        Store {
            shards,
            mask: n - 1,
            budget_bytes: total_budget_bytes,
            default_dump_path: PathBuf::from("freaky.felakv"),
            hits: std::sync::atomic::AtomicU64::new(0),
            misses: std::sync::atomic::AtomicU64::new(0),
            sets: std::sync::atomic::AtomicU64::new(0),
            dump_in_progress: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn set_default_dump_path(&mut self, path: PathBuf) {
        self.default_dump_path = path;
    }

    pub fn default_dump_path(&self) -> &Path {
        &self.default_dump_path
    }

    fn shard_for(&self, key: &[u8]) -> &Mutex<Shard> {
        let idx = (shard_hash(key) as usize) & self.mask;
        &self.shards[idx]
    }

    pub fn get(&self, key: &[u8]) -> Option<Bytes> {
        use std::sync::atomic::Ordering::Relaxed;
        let r = self.shard_for(key).lock().unwrap().get(key, now_ms());
        if r.is_some() {
            self.hits.fetch_add(1, Relaxed);
        } else {
            self.misses.fetch_add(1, Relaxed);
        }
        r
    }

    pub fn info(&self) -> String {
        use std::sync::atomic::Ordering::Relaxed;
        let (mut keys, mut bytes) = (0u64, 0u64);
        for sh in &self.shards {
            let g = sh.lock().unwrap();
            keys += g.len() as u64;
            bytes += g.used_bytes() as u64;
        }
        let h = self.hits.load(Relaxed);
        let m = self.misses.load(Relaxed);
        let s = self.sets.load(Relaxed);
        let hit_rate = if h + m > 0 {
            h as f64 / (h + m) as f64
        } else {
            0.0
        };
        format!(
            "# Stats\r\nkeyspace_hits:{h}\r\nkeyspace_misses:{m}\r\nsets:{s}\r\nhit_rate:{hit_rate:.4}\r\nkeys:{keys}\r\nused_memory:{bytes}\r\nshards:{}\r\n",
            self.shards.len()
        )
    }

    pub fn set(&self, key: &[u8], val: Bytes, ttl_ms: Option<u64>) {
        self.sets.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let exp = ttl_ms.map(|t| now_ms() + t);
        self.shard_for(key)
            .lock()
            .unwrap()
            .set(key, val, exp, now_ms());
    }

    pub fn del(&self, key: &[u8]) -> bool {
        self.shard_for(key).lock().unwrap().del(key)
    }

    pub fn exists(&self, key: &[u8]) -> bool {
        self.shard_for(key).lock().unwrap().exists(key, now_ms())
    }

    #[allow(clippy::result_unit_err)]
    pub fn incr(&self, key: &[u8]) -> Result<i64, ()> {
        self.shard_for(key).lock().unwrap().incr(key, now_ms())
    }

    pub fn expire(&self, key: &[u8], ttl_ms: u64) -> bool {
        let mut sh = self.shard_for(key).lock().unwrap();
        let now = now_ms();
        match sh.get(key, now) {
            Some(v) => {
                sh.set(key, v, Some(now + ttl_ms), now);
                true
            }
            None => false,
        }
    }

    pub fn refresh_keep_scores_cached<Comb, Score>(
        &self,
        combine: &Comb,
        content: Option<&Score>,
        budget_per_shard: usize,
    ) where
        Comb: Fn(u64, u64, f32) -> f32,
        Score: Fn(&[u8], &[u8]) -> f32,
    {
        let want_content = content.is_some();
        let budget = if want_content { budget_per_shard } else { 0 };
        for shard in &self.shards {
            let pending = {
                let mut sh = shard.lock().unwrap();
                sh.recompute_keep_scores_collect_uncached(combine, want_content, budget)
            };

            let (Some(score_fn), false) = (content, pending.is_empty()) else {
                continue;
            };
            let scored: Vec<(Box<[u8]>, u64, f32)> = pending
                .into_iter()
                .map(|p| {
                    let s = score_fn(&p.key, &p.val_prefix);
                    (p.key, p.gen, s)
                })
                .collect();

            shard.lock().unwrap().apply_content_scores(&scored, combine);
        }
    }

    pub fn ttl_ms(&self, key: &[u8]) -> Option<i64> {
        let mut sh = self.shard_for(key).lock().unwrap();
        let now = now_ms();
        sh.get(key, now)?;
        match sh.expire_at_of(key) {
            Some(t) => Some((t as i64 - now as i64).max(0)),
            None => Some(-1),
        }
    }

    pub fn snapshot(&self) -> (DumpHeader, Vec<DumpRecord>) {
        let now = now_ms();
        let mut records = Vec::new();
        for shard in &self.shards {
            shard.lock().unwrap().snapshot_into(now, &mut records);
        }
        let header = DumpHeader {
            version: dump::FORMAT_VERSION,
            created_ms: now,
            budget_bytes: self.budget_bytes as u64,
            shard_count: self.shards.len() as u32,
        };
        (header, records)
    }

    pub fn begin_bgsave(&self, path: PathBuf) -> Bgsave {
        use std::sync::atomic::Ordering::{AcqRel, Release};
        if self.dump_in_progress.swap(true, AcqRel) {
            return Bgsave::AlreadyRunning;
        }

        let guard = FlagGuard::new(self.dump_in_progress.clone());
        let (header, records) = self.snapshot();
        let flag = self.dump_in_progress.clone();
        std::thread::spawn(move || {
            let result = write_snapshot_atomic(&header, &records, &path);
            flag.store(false, Release);
            match result {
                Ok(stats) => println!(
                    "freakyd: background save complete: {} ({} keys, {} value bytes)",
                    path.display(),
                    stats.records,
                    stats.value_bytes
                ),
                Err(e) => {
                    eprintln!("freakyd: background save to {} failed: {e}", path.display())
                }
            }
        });

        guard.disarm();
        Bgsave::Started
    }

    pub fn save(&self, path: &Path) -> io::Result<DumpStats> {
        use std::sync::atomic::Ordering::AcqRel;
        if self.dump_in_progress.swap(true, AcqRel) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "a background save is already in progress",
            ));
        }

        let _guard = FlagGuard::new(self.dump_in_progress.clone());
        let (header, records) = self.snapshot();
        write_snapshot_atomic(&header, &records, path)
    }
}

fn write_snapshot_atomic(
    header: &DumpHeader,
    records: &[DumpRecord],
    path: &Path,
) -> io::Result<DumpStats> {
    let mut tmp = path.to_path_buf().into_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);

    let file = File::create(&tmp)?;
    let mut w = BufWriter::new(file);
    let stats = dump::write_snapshot(header, records, &mut w)?;
    let file = w.into_inner().map_err(|e| e.into_error())?;
    file.sync_all()?;
    std::fs::rename(&tmp, path)?;

    if let Some(parent) = path.parent() {
        let dir = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
    }
    Ok(stats)
}

#[cfg(test)]
mod store_tests {
    use super::*;
    use bytes::Bytes;

    fn store() -> Store {
        Store::new(1 << 20, 8)
    }

    #[test]
    fn set_get_del_across_shards() {
        let s = store();
        s.set(b"alpha", Bytes::from_static(b"1"), None);
        s.set(b"beta", Bytes::from_static(b"2"), None);
        assert_eq!(s.get(b"alpha"), Some(Bytes::from_static(b"1")));
        assert_eq!(s.get(b"beta"), Some(Bytes::from_static(b"2")));
        assert!(s.del(b"alpha"));
        assert_eq!(s.get(b"alpha"), None);
    }

    #[test]
    fn incr_starts_at_zero_and_counts() {
        let s = store();
        assert_eq!(s.incr(b"c"), Ok(1));
        assert_eq!(s.incr(b"c"), Ok(2));
        assert_eq!(s.get(b"c"), Some(Bytes::from_static(b"2")));
    }

    #[test]
    fn incr_on_non_integer_errors() {
        let s = store();
        s.set(b"x", Bytes::from_static(b"abc"), None);
        assert_eq!(s.incr(b"x"), Err(()));
    }

    #[test]
    fn ttl_reports_state() {
        let s = store();
        assert_eq!(s.ttl_ms(b"missing"), None);
        s.set(b"k", Bytes::from_static(b"v"), None);
        assert_eq!(s.ttl_ms(b"k"), Some(-1), "no expiry");
        assert!(s.expire(b"k", 50_000));
        let t = s.ttl_ms(b"k").unwrap();
        assert!(t > 0 && t <= 50_000, "remaining ttl in range, got {t}");
    }

    #[test]
    fn incr_preserves_existing_ttl() {
        let s = store();
        s.set(b"c", Bytes::from_static(b"5"), Some(50_000));
        assert_eq!(s.incr(b"c"), Ok(6));
        let t = s.ttl_ms(b"c").unwrap();
        assert!(t > 0 && t <= 50_000, "ttl preserved through incr, got {t}");
    }

    #[test]
    fn incr_overflow_is_error() {
        let s = store();
        s.set(b"c", Bytes::from(i64::MAX.to_string()), None);
        assert_eq!(s.incr(b"c"), Err(()));
    }

    #[test]
    fn cached_refresh_scores_off_lock_and_protects_high_content_key() {
        let s = Store::new(800, 1);
        for i in 0..10u32 {
            s.set(
                format!("key{i}").as_bytes(),
                Bytes::from(vec![b'x'; 16]),
                None,
            );
        }

        let combine = |_dt: u64, _freq: u64, cs: f32| -> f32 { cs };
        let content = |key: &[u8], _v: &[u8]| -> f32 {
            if key == b"key0" {
                100.0
            } else {
                0.0
            }
        };

        s.refresh_keep_scores_cached(&combine, Some(&content), usize::MAX);

        for i in 10..200u32 {
            s.set(
                format!("key{i}").as_bytes(),
                Bytes::from(vec![b'x'; 16]),
                None,
            );
        }
        assert!(
            s.get(b"key0").is_some(),
            "key0's cached high content score must protect it from eviction"
        );
    }

    #[test]
    fn snapshot_captures_live_entries_and_skips_expired() {
        let s = Store::new(1 << 20, 4);
        s.set(b"a", Bytes::from_static(b"1"), None);
        s.set(b"b", Bytes::from_static(b"22"), Some(50_000));
        s.set(b"gone", Bytes::from_static(b"x"), Some(1));
        std::thread::sleep(std::time::Duration::from_millis(5));
        let (header, records) = s.snapshot();
        assert_eq!(header.shard_count, 4);
        let keys: std::collections::HashSet<&[u8]> =
            records.iter().map(|r| r.key.as_ref()).collect();
        assert!(keys.contains(b"a".as_slice()));
        assert!(keys.contains(b"b".as_slice()));
        assert!(!keys.contains(b"gone".as_slice()), "expired entry excluded");
    }

    #[test]
    fn save_then_read_back_matches_store() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("freaky_test_{}.felakv", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let s = Store::new(1 << 20, 4);
        s.set(b"k1", Bytes::from_static(b"v1"), None);
        s.set(b"k2", Bytes::from_static(b"v2"), Some(60_000));
        let stats = s.save(&path).unwrap();
        assert_eq!(stats.records, 2);

        let f = std::fs::File::open(&path).unwrap();
        let mut rd = dump::SnapshotReader::open(f).unwrap();
        let mut got = std::collections::HashMap::new();
        while let Some(r) = rd.next_record().unwrap() {
            got.insert(r.key.to_vec(), r.value.to_vec());
        }
        assert_eq!(got.get(b"k1".as_slice()).unwrap(), b"v1");
        assert_eq!(got.get(b"k2".as_slice()).unwrap(), b"v2");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn save_is_single_flight() {
        use std::sync::atomic::Ordering::Release;
        let s = Store::new(1 << 20, 4);

        s.dump_in_progress.store(true, Release);
        assert_eq!(
            s.begin_bgsave(std::env::temp_dir().join("nope.felakv")),
            Bgsave::AlreadyRunning
        );
        assert!(
            matches!(
                s.save(std::path::Path::new("/nope.felakv"))
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::WouldBlock
            ),
            "sync save also respects the guard"
        );
    }

    #[test]
    fn cached_refresh_hazard_only_when_no_content_model() {
        let s = Store::new(1 << 20, 4);
        s.set(b"k", Bytes::from_static(b"v"), None);
        let combine = |_dt: u64, freq: u64, _cs: f32| -> f32 { freq as f32 };
        s.refresh_keep_scores_cached(&combine, None::<&fn(&[u8], &[u8]) -> f32>, 256);
        assert_eq!(s.get(b"k"), Some(Bytes::from_static(b"v")));
    }
}
