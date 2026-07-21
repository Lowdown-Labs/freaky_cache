use crate::dump::DumpRecord;
use crate::{CountMinSketch, Entry};
use bytes::Bytes;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

const ENTRY_OVERHEAD: usize = 48;
const AGE_EVERY: u64 = 10_000;

const VAL_PREFIX: usize = 63;

pub struct Pending {
    pub key: Box<[u8]>,
    pub val_prefix: Vec<u8>,
    pub gen: u64,
}

#[derive(Default)]
struct FxHasher {
    hash: u64,
}
const FXK: u64 = 0x51_7c_c1_b7_27_22_0a_95;
impl Hasher for FxHasher {
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.hash;
        let mut chunks = bytes.chunks_exact(8);
        for c in &mut chunks {
            let mut b = [0u8; 8];
            b.copy_from_slice(c);
            h = (h.rotate_left(5) ^ u64::from_le_bytes(b)).wrapping_mul(FXK);
        }
        let rem = chunks.remainder();
        if !rem.is_empty() {
            let mut b = [0u8; 8];
            b[..rem.len()].copy_from_slice(rem);
            h = (h.rotate_left(5) ^ u64::from_le_bytes(b)).wrapping_mul(FXK);
        }
        self.hash = h;
    }
    fn finish(&self) -> u64 {
        self.hash
    }
}
type FxBuild = BuildHasherDefault<FxHasher>;

pub struct Shard {
    map: HashMap<Box<[u8]>, Entry, FxBuild>,
    budget: usize,
    used: usize,
    clock: u64,
    sketch: CountMinSketch,
    rng: u64,
    writes: u64,
    write_gen_counter: u64,
}

fn hash_key(key: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for &b in key {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

impl Shard {
    pub fn new(budget_bytes: usize) -> Shard {
        Shard {
            map: HashMap::default(),
            budget: budget_bytes,
            used: 0,
            clock: 0,
            sketch: CountMinSketch::new(1024, 4),
            rng: 0x2545F4914F6CDD1D,
            writes: 0,
            write_gen_counter: 0,
        }
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    fn next_write_gen(&mut self) -> u64 {
        self.write_gen_counter = self.write_gen_counter.wrapping_add(1);
        self.write_gen_counter
    }

    fn next_rand(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }

    fn cost(key: &[u8], e: &Entry) -> usize {
        key.len() + e.size as usize + ENTRY_OVERHEAD
    }

    fn is_expired(e: &Entry, now_ms: u64) -> bool {
        matches!(e.expire_at, Some(t) if now_ms >= t)
    }

    fn admit(&self, new_key: &[u8], victim_key: &[u8]) -> bool {
        self.sketch.estimate(hash_key(new_key)) >= self.sketch.estimate(hash_key(victim_key))
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn used_bytes(&self) -> usize {
        self.used
    }

    pub fn expire_at_of(&self, key: &[u8]) -> Option<u64> {
        self.map.get(key).and_then(|e| e.expire_at)
    }

    pub fn budget(&self) -> usize {
        self.budget
    }

    pub fn snapshot_into(&self, now_ms: u64, out: &mut Vec<DumpRecord>) {
        out.reserve(self.map.len());
        for (k, e) in self.map.iter() {
            if Self::is_expired(e, now_ms) {
                continue;
            }
            out.push(DumpRecord {
                key: k.clone(),
                value: e.value.clone(),
                expire_at: e.expire_at,
                last_access: e.last_access,
                keep_score: e.keep_score,
                content_score: e.content_score,
                freq: self.sketch.estimate(hash_key(k)),
            });
        }
    }

    pub fn get(&mut self, key: &[u8], now_ms: u64) -> Option<Bytes> {
        let t = self.tick();
        self.sketch.increment(hash_key(key));

        let expired = match self.map.get_mut(key) {
            None => return None,
            Some(e) if Self::is_expired(e, now_ms) => true,
            Some(e) => {
                e.last_access = t;
                return Some(e.value.clone());
            }
        };
        if expired {
            self.del(key);
        }
        None
    }

    #[allow(clippy::result_unit_err)]
    pub fn incr(&mut self, key: &[u8], now_ms: u64) -> Result<i64, ()> {
        let t = self.tick();
        self.sketch.increment(hash_key(key));
        self.writes += 1;
        if self.writes.is_multiple_of(AGE_EVERY) {
            self.sketch.reset_halve();
        }
        let expired = self
            .map
            .get(key)
            .map(|e| Self::is_expired(e, now_ms))
            .unwrap_or(false);
        if expired {
            self.del(key);
        }

        let gen = self.next_write_gen();

        let existing = if let Some(e) = self.map.get_mut(key) {
            let n = std::str::from_utf8(&e.value)
                .ok()
                .and_then(|s| s.parse::<i64>().ok())
                .ok_or(())?;
            let next = n.checked_add(1).ok_or(())?;
            let nv = Bytes::from(next.to_string());
            let old_size = e.size as usize;
            let new_size = nv.len();
            e.value = nv;
            e.size = new_size as u32;
            e.last_access = t;

            e.content_score = f32::NAN;
            e.write_gen = gen;
            self.used = self.used + new_size - old_size;
            Some(next)
        } else {
            None
        };
        let next = match existing {
            Some(n) => n,
            None => {
                let mut e = Entry::new(Bytes::from_static(b"1"), t);
                e.write_gen = gen;
                self.used += Self::cost(key, &e);
                self.map.insert(key.to_vec().into_boxed_slice(), e);
                1
            }
        };
        self.evict_if_needed();
        Ok(next)
    }

    pub fn exists(&mut self, key: &[u8], now_ms: u64) -> bool {
        self.get(key, now_ms).is_some()
    }

    pub fn set(&mut self, key: &[u8], val: Bytes, expire_at: Option<u64>, now_ms: u64) {
        let t = self.tick();
        let khash = hash_key(key);
        self.sketch.increment(khash);
        self.writes += 1;
        if self.writes.is_multiple_of(AGE_EVERY) {
            self.sketch.reset_halve();
        }
        let _ = now_ms;

        let gen = self.next_write_gen();

        if let Some(old) = self.map.get(key) {
            let old_cost = Self::cost(key, old);
            let mut e = Entry::new(val, t);
            e.expire_at = expire_at;
            e.write_gen = gen;
            let new_cost = Self::cost(key, &e);
            self.used = self.used - old_cost + new_cost;
            self.map.insert(key.to_vec().into_boxed_slice(), e);
            self.evict_if_needed();
            return;
        }

        let mut e = Entry::new(val, t);
        e.expire_at = expire_at;
        e.write_gen = gen;
        let incoming_cost = Self::cost(key, &e);
        let mut victim_to_evict: Option<Box<[u8]>> = None;
        if self.used + incoming_cost > self.budget {
            if let Some(victim) = self.sample_victim() {
                if !self.admit(key, &victim) {
                    return;
                }
                victim_to_evict = Some(victim);
            }
        }

        if let Some(victim) = victim_to_evict {
            self.del(&victim);
        }
        self.used += incoming_cost;
        self.map.insert(key.to_vec().into_boxed_slice(), e);
        self.evict_if_needed();
    }

    fn sample_victim(&mut self) -> Option<Box<[u8]>> {
        const SAMPLE: usize = 5;
        let n = self.map.len();
        if n == 0 {
            return None;
        }
        let mut picks = Vec::with_capacity(SAMPLE);
        for _ in 0..SAMPLE.min(n) {
            let idx = (self.next_rand() as usize) % n;
            if let Some(k) = self.map.keys().nth(idx) {
                picks.push(k.clone());
            }
        }
        picks.into_iter().min_by(|a, b| {
            let ea = &self.map[a];
            let eb = &self.map[b];
            ea.keep_score
                .partial_cmp(&eb.keep_score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(ea.last_access.cmp(&eb.last_access))
        })
    }

    pub fn del(&mut self, key: &[u8]) -> bool {
        if let Some(old) = self.map.remove(key) {
            self.used -= Self::cost(key, &old);
            true
        } else {
            false
        }
    }

    pub fn recompute_keep_scores_collect_uncached<F: Fn(u64, u64, f32) -> f32>(
        &mut self,
        combine: &F,
        want_content: bool,
        budget: usize,
    ) -> Vec<Pending> {
        let now = self.clock;
        let mut updates: Vec<(Box<[u8]>, f32)> = Vec::with_capacity(self.map.len());
        let mut pending: Vec<Pending> = Vec::new();
        for (k, e) in self.map.iter() {
            let freq = self.sketch.estimate(hash_key(k)) as u64;
            let dt = now.saturating_sub(e.last_access);
            let cached = if e.content_score.is_nan() {
                0.0
            } else {
                e.content_score
            };
            updates.push((k.clone(), combine(dt, freq, cached)));
            if want_content && e.content_score.is_nan() && pending.len() < budget {
                let vp = &e.value[..e.value.len().min(VAL_PREFIX)];
                pending.push(Pending {
                    key: k.clone(),
                    val_prefix: vp.to_vec(),
                    gen: e.write_gen,
                });
            }
        }
        for (k, score) in updates {
            if let Some(e) = self.map.get_mut(&k) {
                e.keep_score = score;
            }
        }
        pending
    }

    pub fn apply_content_scores<F: Fn(u64, u64, f32) -> f32>(
        &mut self,
        scored: &[(Box<[u8]>, u64, f32)],
        combine: &F,
    ) {
        let now = self.clock;
        for (k, gen, score) in scored {
            let freq = self.sketch.estimate(hash_key(k)) as u64;
            if let Some(e) = self.map.get_mut(k) {
                if e.write_gen == *gen {
                    let dt = now.saturating_sub(e.last_access);
                    e.content_score = *score;
                    e.keep_score = combine(dt, freq, *score);
                }
            }
        }
    }

    fn evict_if_needed(&mut self) {
        const SAMPLE: usize = 5;
        while self.used > self.budget && !self.map.is_empty() {
            let keys: Vec<Box<[u8]>> = {
                let n = self.map.len();
                let mut picks = Vec::with_capacity(SAMPLE);
                for _ in 0..SAMPLE.min(n) {
                    let idx = (self.next_rand() as usize) % n;
                    if let Some(k) = self.map.keys().nth(idx) {
                        picks.push(k.clone());
                    }
                }
                picks
            };

            let victim = keys.into_iter().min_by(|a, b| {
                let ea = &self.map[a];
                let eb = &self.map[b];
                ea.keep_score
                    .partial_cmp(&eb.keep_score)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(ea.last_access.cmp(&eb.last_access))
            });
            match victim {
                Some(k) => {
                    self.del(&k);
                }
                None => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;

    #[test]
    fn set_then_get_returns_value() {
        let mut sh = Shard::new(1 << 20);
        sh.set(b"k", Bytes::from_static(b"v"), None, 1000);
        assert_eq!(sh.get(b"k", 1001), Some(Bytes::from_static(b"v")));
    }

    #[test]
    fn miss_returns_none() {
        let mut sh = Shard::new(1 << 20);
        assert_eq!(sh.get(b"nope", 1), None);
    }

    #[test]
    fn del_removes_and_frees_bytes() {
        let mut sh = Shard::new(1 << 20);
        sh.set(b"k", Bytes::from_static(b"value"), None, 1);
        let before = sh.used_bytes();
        assert!(before > 0);
        assert!(sh.del(b"k"));
        assert_eq!(sh.used_bytes(), 0);
        assert_eq!(sh.get(b"k", 2), None);
    }

    #[test]
    fn expired_key_reads_as_miss() {
        let mut sh = Shard::new(1 << 20);
        sh.set(b"k", Bytes::from_static(b"v"), Some(100), 1);
        assert_eq!(sh.get(b"k", 200), None, "past expiry = miss");
    }

    #[test]
    fn eviction_keeps_used_bytes_within_budget() {
        let mut sh = Shard::new(200);
        for i in 0..100u32 {
            let k = format!("key{i}");
            sh.set(k.as_bytes(), Bytes::from(vec![b'x'; 16]), None, i as u64);
        }
        assert!(
            sh.used_bytes() <= 200,
            "eviction enforces the budget, got {}",
            sh.used_bytes()
        );
        assert!(!sh.is_empty(), "not everything evicted");
    }

    #[test]
    fn new_entry_is_unscored_with_a_stamped_gen() {
        let mut sh = Shard::new(1 << 20);
        sh.set(b"k", Bytes::from_static(b"v"), None, 1);
        let e = sh.map.get(b"k".as_slice()).unwrap();
        assert!(e.content_score.is_nan(), "fresh entry is unscored (NaN)");
        assert_eq!(e.write_gen, 1, "first write in a fresh shard stamps gen 1");
    }

    #[test]
    fn overwrite_resets_score_and_bumps_gen() {
        let mut sh = Shard::new(1 << 20);
        sh.set(b"k", Bytes::from_static(b"v1"), None, 1);
        sh.map.get_mut(b"k".as_slice()).unwrap().content_score = 3.5;
        sh.set(b"k", Bytes::from_static(b"v2"), None, 2);
        let e = sh.map.get(b"k".as_slice()).unwrap();
        assert!(
            e.content_score.is_nan(),
            "overwrite invalidates cached score"
        );
        assert_eq!(e.write_gen, 2, "overwrite stamps a fresh gen");
    }

    #[test]
    fn incr_resets_score_and_bumps_gen() {
        let mut sh = Shard::new(1 << 20);
        sh.set(b"c", Bytes::from_static(b"5"), None, 1);
        sh.map.get_mut(b"c".as_slice()).unwrap().content_score = 2.0;
        assert_eq!(sh.incr(b"c", 2), Ok(6));
        let e = sh.map.get(b"c".as_slice()).unwrap();
        assert!(e.content_score.is_nan(), "incr invalidates cached score");
        assert_eq!(e.write_gen, 2, "incr stamps a fresh gen");
    }

    #[test]
    fn stale_score_rejected_after_delete_and_reinsert() {
        let mut sh = Shard::new(1 << 20);
        sh.set(b"k", Bytes::from_static(b"v1"), None, 1);
        let combine = |_dt: u64, _freq: u64, cs: f32| -> f32 { cs };
        let pending = sh.recompute_keep_scores_collect_uncached(&combine, true, 10);
        let captured_gen = pending[0].gen;
        assert!(sh.del(b"k"));
        sh.set(b"k", Bytes::from_static(b"v2-totally-different"), None, 2);
        let scored = vec![(
            pending.into_iter().next().unwrap().key,
            captured_gen,
            99.0f32,
        )];
        sh.apply_content_scores(&scored, &combine);
        let e = sh.map.get(b"k".as_slice()).unwrap();
        assert!(
            e.content_score.is_nan(),
            "stale score for the deleted value must NOT attach to the reinserted value"
        );
    }

    #[test]
    fn tinylfu_rejects_cold_newcomer_against_hot_victim() {
        let mut sh = Shard::new(140);

        for _ in 0..20 {
            sh.set(b"hot", Bytes::from(vec![b'h'; 16]), None, 1);
            let _ = sh.get(b"hot", 1);
        }
        sh.set(b"warm", Bytes::from(vec![b'w'; 16]), None, 1);

        sh.set(b"cold", Bytes::from(vec![b'c'; 16]), None, 1);
        assert!(
            sh.get(b"hot", 2).is_some(),
            "hot key survives admission filter"
        );
    }

    #[test]
    fn refresh_keep_scores_drives_eviction_toward_high_scored_key() {
        let mut sh = Shard::new(800);
        for i in 0..10u32 {
            let k = format!("key{i}");
            sh.set(k.as_bytes(), Bytes::from(vec![b'x'; 16]), None, i as u64);
        }
        assert!(
            sh.get(b"key0", 100).is_some(),
            "key0 present before refresh"
        );

        let combine = |_dt: u64, _freq: u64, cs: f32| -> f32 { cs };
        let pending = sh.recompute_keep_scores_collect_uncached(&combine, true, usize::MAX);
        let scored: Vec<(Box<[u8]>, u64, f32)> = pending
            .into_iter()
            .map(|p| {
                let score = if p.key.as_ref() == b"key0" {
                    100.0
                } else {
                    0.0
                };
                (p.key, p.gen, score)
            })
            .collect();
        sh.apply_content_scores(&scored, &combine);

        for i in 10..200u32 {
            let k = format!("key{i}");
            sh.set(k.as_bytes(), Bytes::from(vec![b'x'; 16]), None, i as u64);
        }

        assert!(
            sh.used_bytes() <= 800,
            "budget still enforced, got {}",
            sh.used_bytes()
        );
        assert!(
            sh.get(b"key0", 300).is_some(),
            "key0's high keep_score must protect it from eviction"
        );

        assert!(
            sh.get(b"key1", 300).is_none(),
            "low keep_score key1 should have been evicted"
        );
    }

    #[test]
    fn collect_respects_budget_and_recomputes_all_hazard() {
        let mut sh = Shard::new(1 << 20);
        for i in 0..10u32 {
            sh.set(
                format!("k{i}").as_bytes(),
                Bytes::from_static(b"v"),
                None,
                i as u64,
            );
        }

        let combine = |_dt: u64, _freq: u64, _cs: f32| -> f32 { 7.0 };
        let pending = sh.recompute_keep_scores_collect_uncached(&combine, true, 3);
        assert_eq!(pending.len(), 3, "budget caps the off-lock work list");
        for i in 0..10u32 {
            let e = sh.map.get(format!("k{i}").as_bytes()).unwrap();
            assert_eq!(e.keep_score, 7.0, "every entry's keep_score is recomputed");
        }
    }

    #[test]
    fn cached_score_is_reused_and_not_recollected() {
        let mut sh = Shard::new(1 << 20);
        sh.set(b"k", Bytes::from_static(b"v"), None, 1);
        let combine = |_dt: u64, _freq: u64, cs: f32| -> f32 { cs };

        let p = sh.recompute_keep_scores_collect_uncached(&combine, true, 10);
        assert_eq!(p.len(), 1);
        let scored: Vec<_> = p.into_iter().map(|p| (p.key, p.gen, 4.0f32)).collect();
        sh.apply_content_scores(&scored, &combine);
        assert_eq!(sh.map.get(b"k".as_slice()).unwrap().content_score, 4.0);

        let p2 = sh.recompute_keep_scores_collect_uncached(&combine, true, 10);
        assert!(p2.is_empty(), "cached entry is not re-collected");
        assert_eq!(sh.map.get(b"k".as_slice()).unwrap().keep_score, 4.0);
    }

    #[test]
    fn stale_score_rejected_on_gen_mismatch() {
        let mut sh = Shard::new(1 << 20);
        sh.set(b"k", Bytes::from_static(b"v1"), None, 1);
        let combine = |_dt: u64, _freq: u64, cs: f32| -> f32 { cs };
        let p = sh.recompute_keep_scores_collect_uncached(&combine, true, 10);
        let gen0 = p[0].gen;

        sh.set(b"k", Bytes::from_static(b"v2"), None, 2);
        let scored = vec![(p.into_iter().next().unwrap().key, gen0, 9.0f32)];
        sh.apply_content_scores(&scored, &combine);
        let e = sh.map.get(b"k".as_slice()).unwrap();
        assert!(
            e.content_score.is_nan(),
            "stale score for old value is dropped"
        );
    }

    #[test]
    fn want_content_false_collects_nothing_but_recomputes_hazard() {
        let mut sh = Shard::new(1 << 20);
        sh.set(b"k", Bytes::from_static(b"v"), None, 1);
        let combine = |_dt: u64, _freq: u64, _cs: f32| -> f32 { 2.5 };
        let p = sh.recompute_keep_scores_collect_uncached(&combine, false, 10);
        assert!(p.is_empty(), "no content wanted -> no off-lock work");
        assert_eq!(sh.map.get(b"k".as_slice()).unwrap().keep_score, 2.5);
    }
}
