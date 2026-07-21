#![forbid(unsafe_code)]

use bytes::{Buf, Bytes, BytesMut};

const MAX_BULK_LEN: i64 = 512 * 1024 * 1024;
const MAX_MULTIBULK_LEN: i64 = 1024 * 1024;
const MAX_DEPTH: usize = 128;

#[derive(Debug, Clone, PartialEq)]
pub enum RespValue {
    Simple(String),
    Error(String),
    Integer(i64),
    Bulk(Bytes),
    Null,
    Array(Vec<RespValue>),
    NullArray,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProtoError {
    Incomplete,
    Malformed(String),
}

fn find_crlf(b: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    while i + 1 < b.len() {
        if b[i] == b'\r' && b[i + 1] == b'\n' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn read_line(b: &[u8], from: usize) -> Result<(&[u8], usize), ProtoError> {
    match find_crlf(b, from) {
        Some(cr) => Ok((&b[from..cr], cr + 2)),
        None => Err(ProtoError::Incomplete),
    }
}

fn parse_int(line: &[u8]) -> Result<i64, ProtoError> {
    std::str::from_utf8(line)
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
        .ok_or_else(|| ProtoError::Malformed("bad integer".into()))
}

fn parse_at(b: &[u8], pos: usize, depth: usize) -> Result<(RespValue, usize), ProtoError> {
    if depth > MAX_DEPTH {
        return Err(ProtoError::Malformed("nesting too deep".into()));
    }
    if pos >= b.len() {
        return Err(ProtoError::Incomplete);
    }
    let kind = b[pos];
    let (line, mut next) = read_line(b, pos + 1)?;
    match kind {
        b'+' => Ok((
            RespValue::Simple(String::from_utf8_lossy(line).into_owned()),
            next,
        )),
        b'-' => Ok((
            RespValue::Error(String::from_utf8_lossy(line).into_owned()),
            next,
        )),
        b':' => Ok((RespValue::Integer(parse_int(line)?), next)),
        b'$' => {
            let n = parse_int(line)?;
            if n < 0 {
                return Ok((RespValue::Null, next));
            }
            if n > MAX_BULK_LEN {
                return Err(ProtoError::Malformed("bulk length too large".into()));
            }
            let n = n as usize;
            if next + n + 2 > b.len() {
                return Err(ProtoError::Incomplete);
            }
            let data = Bytes::copy_from_slice(&b[next..next + n]);
            next += n + 2;
            Ok((RespValue::Bulk(data), next))
        }
        b'*' => {
            let n = parse_int(line)?;
            if n < 0 {
                return Ok((RespValue::NullArray, next));
            }
            if n > MAX_MULTIBULK_LEN {
                return Err(ProtoError::Malformed("multibulk length too large".into()));
            }
            let mut items = Vec::with_capacity((n as usize).min(1024));
            for _ in 0..n {
                let (v, np) = parse_at(b, next, depth + 1)?;
                items.push(v);
                next = np;
            }
            Ok((RespValue::Array(items), next))
        }
        other => Err(ProtoError::Malformed(format!(
            "unknown type byte {other:#x}"
        ))),
    }
}

pub fn parse(buf: &mut BytesMut) -> Result<Option<RespValue>, ProtoError> {
    match parse_at(&buf[..], 0, 0) {
        Ok((v, consumed)) => {
            buf.advance(consumed);
            Ok(Some(v))
        }
        Err(ProtoError::Incomplete) => Ok(None),
        Err(e) => Err(e),
    }
}

use bytes::BufMut;

pub fn encode(v: &RespValue, out: &mut BytesMut) {
    match v {
        RespValue::Simple(s) => {
            out.put_u8(b'+');
            out.put_slice(s.as_bytes());
            out.put_slice(b"\r\n");
        }
        RespValue::Error(s) => {
            out.put_u8(b'-');
            out.put_slice(s.as_bytes());
            out.put_slice(b"\r\n");
        }
        RespValue::Integer(n) => {
            out.put_u8(b':');
            out.put_slice(n.to_string().as_bytes());
            out.put_slice(b"\r\n");
        }
        RespValue::Bulk(b) => {
            out.put_u8(b'$');
            out.put_slice(b.len().to_string().as_bytes());
            out.put_slice(b"\r\n");
            out.put_slice(b);
            out.put_slice(b"\r\n");
        }
        RespValue::Null => out.put_slice(b"$-1\r\n"),
        RespValue::NullArray => out.put_slice(b"*-1\r\n"),
        RespValue::Array(items) => {
            out.put_u8(b'*');
            out.put_slice(items.len().to_string().as_bytes());
            out.put_slice(b"\r\n");
            for it in items {
                encode(it, out);
            }
        }
    }
}

#[cfg(test)]
mod parse_tests {
    use super::*;
    use bytes::{Bytes, BytesMut};

    #[test]
    fn parses_command_array_of_bulk_strings() {
        let mut buf = BytesMut::from(&b"*2\r\n$3\r\nGET\r\n$3\r\nfoo\r\n"[..]);
        let v = parse(&mut buf).unwrap().unwrap();
        assert_eq!(
            v,
            RespValue::Array(vec![
                RespValue::Bulk(Bytes::from_static(b"GET")),
                RespValue::Bulk(Bytes::from_static(b"foo")),
            ])
        );
        assert!(buf.is_empty(), "consumed bytes");
    }

    #[test]
    fn returns_none_on_partial_frame() {
        let mut buf = BytesMut::from(&b"*2\r\n$3\r\nGE"[..]);
        assert_eq!(parse(&mut buf).unwrap(), None);
        assert_eq!(buf.len(), 10, "no bytes consumed on incomplete");
    }

    #[test]
    fn parses_null_bulk() {
        let mut buf = BytesMut::from(&b"$-1\r\n"[..]);
        assert_eq!(parse(&mut buf).unwrap().unwrap(), RespValue::Null);
    }

    #[test]
    fn parses_integer_and_simple_and_error() {
        let mut buf = BytesMut::from(&b":42\r\n+OK\r\n-ERR bad\r\n"[..]);
        assert_eq!(parse(&mut buf).unwrap().unwrap(), RespValue::Integer(42));
        assert_eq!(
            parse(&mut buf).unwrap().unwrap(),
            RespValue::Simple("OK".into())
        );
        assert_eq!(
            parse(&mut buf).unwrap().unwrap(),
            RespValue::Error("ERR bad".into())
        );
    }

    #[test]
    fn rejects_oversized_array_header() {
        let mut buf = BytesMut::from(&b"*1000000000000\r\n"[..]);
        assert!(matches!(parse(&mut buf), Err(ProtoError::Malformed(_))));
    }

    #[test]
    fn rejects_oversized_bulk_header() {
        let mut buf = BytesMut::from(&b"$999999999999\r\n"[..]);
        assert!(matches!(parse(&mut buf), Err(ProtoError::Malformed(_))));
    }

    #[test]
    fn rejects_deeply_nested_arrays() {
        let mut s = Vec::new();
        for _ in 0..200 {
            s.extend_from_slice(b"*1\r\n");
        }
        s.extend_from_slice(b":1\r\n");
        let mut buf = BytesMut::from(&s[..]);
        assert!(matches!(parse(&mut buf), Err(ProtoError::Malformed(_))));
    }
}

#[cfg(test)]
mod encode_tests {
    use super::*;
    use bytes::{Bytes, BytesMut};

    fn enc(v: &RespValue) -> Vec<u8> {
        let mut out = BytesMut::new();
        encode(v, &mut out);
        out.to_vec()
    }

    #[test]
    fn encodes_null_bulk_as_dollar_minus_one() {
        assert_eq!(enc(&RespValue::Null), b"$-1\r\n");
    }

    #[test]
    fn encodes_bulk_integer_simple() {
        assert_eq!(
            enc(&RespValue::Bulk(Bytes::from_static(b"bar"))),
            b"$3\r\nbar\r\n"
        );
        assert_eq!(enc(&RespValue::Integer(7)), b":7\r\n");
        assert_eq!(enc(&RespValue::Simple("OK".into())), b"+OK\r\n");
    }

    #[test]
    fn roundtrips_through_parse() {
        let v = RespValue::Array(vec![
            RespValue::Bulk(Bytes::from_static(b"a")),
            RespValue::Null,
            RespValue::Integer(-3),
        ]);
        let mut out = BytesMut::new();
        encode(&v, &mut out);
        assert_eq!(parse(&mut out).unwrap().unwrap(), v);
    }
}
