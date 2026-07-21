use bytes::Bytes;

#[derive(Debug, Clone)]
pub struct Entry {
    pub value: Bytes,
    pub size: u32,
    pub last_access: u64,
    pub keep_score: f32,
    pub expire_at: Option<u64>,
    pub content_score: f32,
    pub write_gen: u64,
}

impl Entry {
    pub fn new(value: Bytes, now_tick: u64) -> Self {
        let size = value.len() as u32;
        Entry {
            value,
            size,
            last_access: now_tick,
            keep_score: 0.0,
            expire_at: None,
            content_score: f32::NAN,
            write_gen: 0,
        }
    }
}
