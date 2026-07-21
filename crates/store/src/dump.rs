use bytes::Bytes;
use std::io::{self, Read, Write};

const MAGIC: &[u8; 8] = b"FELAKV1\0";
const REC_TAG: u8 = 0x01;
const END_TAG: u8 = 0x00;
pub const FORMAT_VERSION: u32 = 1;

const MAX_BLOB_LEN: usize = 512 * 1024 * 1024 + 64 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct DumpHeader {
    pub version: u32,
    pub created_ms: u64,
    pub budget_bytes: u64,
    pub shard_count: u32,
}

#[derive(Debug, Clone)]
pub struct DumpRecord {
    pub key: Box<[u8]>,
    pub value: Bytes,
    pub expire_at: Option<u64>,
    pub last_access: u64,
    pub keep_score: f32,
    pub content_score: f32,
    pub freq: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DumpStats {
    pub records: u64,
    pub value_bytes: u64,
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

struct Fnv(u64);
impl Fnv {
    fn new() -> Self {
        Fnv(0xcbf29ce484222325)
    }
    fn update(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        self.0 = h;
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

struct HashWriter<W> {
    inner: W,
    fnv: Fnv,
}
impl<W: Write> HashWriter<W> {
    fn new(inner: W) -> Self {
        HashWriter {
            inner,
            fnv: Fnv::new(),
        }
    }
    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.fnv.update(bytes);
        self.inner.write_all(bytes)
    }
}

struct HashReader<R> {
    inner: R,
    fnv: Fnv,
}
impl<R: Read> HashReader<R> {
    fn new(inner: R) -> Self {
        HashReader {
            inner,
            fnv: Fnv::new(),
        }
    }
    fn hashed_read(&mut self, buf: &mut [u8]) -> io::Result<()> {
        self.inner.read_exact(buf)?;
        self.fnv.update(buf);
        Ok(())
    }
    fn u32(&mut self) -> io::Result<u32> {
        let mut b = [0u8; 4];
        self.hashed_read(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }
    fn u64(&mut self) -> io::Result<u64> {
        let mut b = [0u8; 8];
        self.hashed_read(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }
    fn i64(&mut self) -> io::Result<i64> {
        let mut b = [0u8; 8];
        self.hashed_read(&mut b)?;
        Ok(i64::from_le_bytes(b))
    }
    fn f32(&mut self) -> io::Result<f32> {
        let mut b = [0u8; 4];
        self.hashed_read(&mut b)?;
        Ok(f32::from_le_bytes(b))
    }
    fn blob(&mut self) -> io::Result<Vec<u8>> {
        let n = self.u32()? as usize;

        if n > MAX_BLOB_LEN {
            return Err(invalid(&format!(
                "field length {n} exceeds max {MAX_BLOB_LEN} (corrupt snapshot?)"
            )));
        }
        let mut v = Vec::new();
        let read = (&mut self.inner).take(n as u64).read_to_end(&mut v)?;
        if read != n {
            return Err(invalid("unexpected EOF reading a length-prefixed field"));
        }
        self.fnv.update(&v);
        Ok(v)
    }
}

pub fn write_snapshot<W: Write>(
    header: &DumpHeader,
    records: &[DumpRecord],
    w: W,
) -> io::Result<DumpStats> {
    let mut hw = HashWriter::new(w);
    hw.put(MAGIC)?;
    hw.put(&header.version.to_le_bytes())?;
    hw.put(&header.created_ms.to_le_bytes())?;
    hw.put(&header.budget_bytes.to_le_bytes())?;
    hw.put(&header.shard_count.to_le_bytes())?;

    let mut value_bytes = 0u64;
    for r in records {
        hw.put(&[REC_TAG])?;
        hw.put(&(r.key.len() as u32).to_le_bytes())?;
        hw.put(&r.key)?;
        hw.put(&(r.value.len() as u32).to_le_bytes())?;
        hw.put(&r.value)?;
        let exp = r.expire_at.map(|v| v as i64).unwrap_or(-1);
        hw.put(&exp.to_le_bytes())?;
        hw.put(&r.last_access.to_le_bytes())?;
        hw.put(&r.keep_score.to_le_bytes())?;
        hw.put(&r.content_score.to_le_bytes())?;
        hw.put(&r.freq.to_le_bytes())?;
        value_bytes += r.value.len() as u64;
    }
    hw.put(&[END_TAG])?;
    let count = records.len() as u64;
    hw.put(&count.to_le_bytes())?;

    let checksum = hw.fnv.finish();
    hw.inner.write_all(&checksum.to_le_bytes())?;
    hw.inner.flush()?;
    Ok(DumpStats {
        records: count,
        value_bytes,
    })
}

pub struct SnapshotReader<R: Read> {
    r: HashReader<R>,
    pub header: DumpHeader,
    seen: u64,
    done: bool,
}

impl<R: Read> SnapshotReader<R> {
    pub fn open(inner: R) -> io::Result<Self> {
        let mut r = HashReader::new(inner);
        let mut magic = [0u8; 8];
        r.hashed_read(&mut magic)?;
        if &magic != MAGIC {
            return Err(invalid("not a .felakv snapshot (bad magic)"));
        }
        let version = r.u32()?;
        if version != FORMAT_VERSION {
            return Err(invalid(&format!(
                "unsupported .felakv version {version} (this build reads {FORMAT_VERSION})"
            )));
        }
        let created_ms = r.u64()?;
        let budget_bytes = r.u64()?;
        let shard_count = r.u32()?;
        Ok(SnapshotReader {
            header: DumpHeader {
                version,
                created_ms,
                budget_bytes,
                shard_count,
            },
            r,
            seen: 0,
            done: false,
        })
    }

    pub fn next_record(&mut self) -> io::Result<Option<DumpRecord>> {
        if self.done {
            return Ok(None);
        }
        let mut tag = [0u8; 1];
        self.r.hashed_read(&mut tag)?;
        match tag[0] {
            REC_TAG => {
                let key = self.r.blob()?.into_boxed_slice();
                let value = Bytes::from(self.r.blob()?);
                let exp = self.r.i64()?;
                let expire_at = if exp < 0 { None } else { Some(exp as u64) };
                let last_access = self.r.u64()?;
                let keep_score = self.r.f32()?;
                let content_score = self.r.f32()?;
                let freq = self.r.u32()?;
                self.seen += 1;
                Ok(Some(DumpRecord {
                    key,
                    value,
                    expire_at,
                    last_access,
                    keep_score,
                    content_score,
                    freq,
                }))
            }
            END_TAG => {
                let count = self.r.u64()?;
                let computed = self.r.fnv.finish();

                let mut cbuf = [0u8; 8];
                self.r.inner.read_exact(&mut cbuf)?;
                let stored = u64::from_le_bytes(cbuf);
                self.done = true;
                if count != self.seen {
                    return Err(invalid(&format!(
                        "record count mismatch: header says {count}, read {}",
                        self.seen
                    )));
                }
                if computed != stored {
                    return Err(invalid("checksum mismatch - snapshot is corrupt"));
                }
                Ok(None)
            }
            other => Err(invalid(&format!("bad record tag 0x{other:02x}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (DumpHeader, Vec<DumpRecord>) {
        let header = DumpHeader {
            version: FORMAT_VERSION,
            created_ms: 1_700_000_000_000,
            budget_bytes: 1 << 20,
            shard_count: 4,
        };
        let records = vec![
            DumpRecord {
                key: b"user:1".to_vec().into_boxed_slice(),
                value: Bytes::from_static(b"{\"n\":1}"),
                expire_at: Some(1_700_000_030_000),
                last_access: 42,
                keep_score: 2.5,
                content_score: 1.25,
                freq: 8,
            },
            DumpRecord {
                key: b"img:9".to_vec().into_boxed_slice(),
                value: Bytes::from_static(&[0xff, 0x00, 0x01]),
                expire_at: None,
                last_access: 7,
                keep_score: 0.1,
                content_score: f32::NAN,
                freq: 1,
            },
        ];
        (header, records)
    }

    fn read_all(bytes: &[u8]) -> io::Result<(DumpHeader, Vec<DumpRecord>)> {
        let mut rd = SnapshotReader::open(bytes)?;
        let header = rd.header.clone();
        let mut out = Vec::new();
        while let Some(rec) = rd.next_record()? {
            out.push(rec);
        }
        Ok((header, out))
    }

    #[test]
    fn roundtrip_header_and_records() {
        let (header, records) = sample();
        let mut buf = Vec::new();
        let stats = write_snapshot(&header, &records, &mut buf).unwrap();
        assert_eq!(stats.records, 2);

        let (h2, r2) = read_all(&buf).unwrap();
        assert_eq!(h2, header);
        assert_eq!(r2.len(), 2);
        assert_eq!(r2[0].key.as_ref(), b"user:1");
        assert_eq!(r2[0].value.as_ref(), b"{\"n\":1}");
        assert_eq!(r2[0].expire_at, Some(1_700_000_030_000));
        assert_eq!(r2[0].keep_score, 2.5);
        assert_eq!(r2[0].content_score, 1.25);
        assert_eq!(r2[0].freq, 8);
        assert_eq!(r2[1].value.as_ref(), &[0xff, 0x00, 0x01]);
        assert!(r2[1].content_score.is_nan(), "NaN content score survives");
        assert_eq!(r2[1].expire_at, None);
    }

    #[test]
    fn checksum_detects_corruption() {
        let (header, records) = sample();
        let mut buf = Vec::new();
        write_snapshot(&header, &records, &mut buf).unwrap();

        let pos = buf.windows(7).position(|w| w == b"{\"n\":1}").unwrap();
        buf[pos] ^= 0xff;
        let err = read_all(&buf).unwrap_err();
        assert!(err.to_string().contains("checksum"), "got: {err}");
    }

    #[test]
    fn truncated_blob_errors() {
        let (header, records) = sample();
        let mut buf = Vec::new();
        write_snapshot(&header, &records, &mut buf).unwrap();
        buf.truncate(buf.len() - 20);
        assert!(read_all(&buf).is_err(), "truncation must not read as clean");
    }

    #[test]
    fn bad_magic_errors() {
        let mut buf = Vec::new();
        write_snapshot(&sample().0, &sample().1, &mut buf).unwrap();
        buf[0] = b'X';
        let err = SnapshotReader::open(&buf[..]).err().unwrap();
        assert!(err.to_string().contains("magic"), "got: {err}");
    }

    #[test]
    fn wrong_version_errors() {
        let (header, records) = sample();
        let mut buf = Vec::new();
        write_snapshot(&header, &records, &mut buf).unwrap();

        buf[8] = 99;
        let err = SnapshotReader::open(&buf[..]).err().unwrap();
        assert!(err.to_string().contains("version"), "got: {err}");
    }

    #[test]
    fn hostile_length_field_errors_instead_of_allocating() {
        let mut buf = Vec::new();
        buf.extend_from_slice(MAGIC);
        buf.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        buf.extend_from_slice(&0u64.to_le_bytes());
        buf.extend_from_slice(&0u64.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.push(REC_TAG);
        buf.extend_from_slice(&u32::MAX.to_le_bytes());
        buf.extend_from_slice(b"only a few bytes actually follow");
        let mut rd = SnapshotReader::open(&buf[..]).unwrap();
        let err = rd.next_record().err().unwrap();
        assert!(
            err.to_string().contains("exceeds max"),
            "should reject the absurd length, got: {err}"
        );
    }

    #[test]
    fn empty_snapshot_roundtrips() {
        let header = DumpHeader {
            version: FORMAT_VERSION,
            created_ms: 1,
            budget_bytes: 1,
            shard_count: 1,
        };
        let mut buf = Vec::new();
        write_snapshot(&header, &[], &mut buf).unwrap();
        let (_h, recs) = read_all(&buf).unwrap();
        assert!(recs.is_empty());
    }
}
