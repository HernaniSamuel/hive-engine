//! The bytes every save file is made of: the header, records with their
//! checksum, and the primitive values (see the crate docs for the layout).

/// The first four bytes of every save file.
pub(crate) const MAGIC: [u8; 4] = *b"HIVE";
/// The version this crate writes, and the newest it reads.
pub(crate) const VERSION: u16 = 1;

/// File kind of `world.hive`.
pub(crate) const KIND_WORLD: u8 = 0;
/// File kind of a region file.
pub(crate) const KIND_REGION: u8 = 1;

pub(crate) const TAG_END: u8 = 0;
pub(crate) const TAG_STATE: u8 = 1;
pub(crate) const TAG_PARAM: u8 = 2;
pub(crate) const TAG_REGION: u8 = 16;
pub(crate) const TAG_NAMES: u8 = 17;
pub(crate) const TAG_CHUNK: u8 = 18;
pub(crate) const TAG_TERRAIN: u8 = 19;

/// The bytes of a record before its payload: tag, length, checksum.
pub(crate) const RECORD_HEADER: usize = 1 + 4 + 4;

/// Why bytes could not be read, for [`SaveError::Damaged`](crate::SaveError).
pub(crate) type Reason = &'static str;

/// The table of the CRC-32 of IEEE 802.3 (reflected polynomial `0xEDB8_8320`,
/// the one of zip and PNG), a byte at a time. A chunk record is about 1.4 KB
/// (ADR 0030), so nothing faster is needed.
const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 == 1 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
};

/// The CRC-32 of `tag` followed by `payload`.
pub(crate) fn crc32(tag: u8, payload: &[u8]) -> u32 {
    let step = |c: u32, &byte: &u8| CRC_TABLE[((c ^ u32::from(byte)) & 0xFF) as usize] ^ (c >> 8);
    let start = step(!0, &tag);
    !payload.iter().fold(start, step)
}

/// Appends the header of a file of `kind`.
pub(crate) fn header(out: &mut Vec<u8>, kind: u8) {
    out.extend_from_slice(&MAGIC);
    out.push(kind);
    out.extend_from_slice(&VERSION.to_le_bytes());
}

/// Appends a record of `tag`, whose payload `payload` writes.
///
/// # Panics
///
/// If the payload is longer than `u32::MAX` bytes.
pub(crate) fn record(out: &mut Vec<u8>, tag: u8, payload: impl FnOnce(&mut Vec<u8>)) {
    let start = out.len();
    out.extend_from_slice(&[0; RECORD_HEADER]);
    payload(out);
    let body = start + RECORD_HEADER;
    let len = u32::try_from(out.len() - body).expect("a record's payload fits a u32 length");
    let crc = crc32(tag, &out[body..]);
    out[start] = tag;
    out[start + 1..start + 5].copy_from_slice(&len.to_le_bytes());
    out[start + 5..body].copy_from_slice(&crc.to_le_bytes());
}

/// Appends a string: its length as a `u16`, then its bytes.
///
/// # Panics
///
/// If it is longer than `u16::MAX` bytes.
pub(crate) fn string(out: &mut Vec<u8>, text: &str) {
    count(out, text.len(), "a string of at most 65535 bytes");
    out.extend_from_slice(text.as_bytes());
}

/// Appends a count as a `u16`.
///
/// # Panics
///
/// With `expected` if `n` is above `u16::MAX`.
pub(crate) fn count(out: &mut Vec<u8>, n: usize, expected: &str) {
    let n = u16::try_from(n).expect(expected);
    out.extend_from_slice(&n.to_le_bytes());
}

/// Appends an unsigned LEB128 number.
pub(crate) fn varint(out: &mut Vec<u8>, mut value: u32) {
    while value >= 0x80 {
        out.push((value & 0x7F) as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Reads values off the front of some bytes. Every read checks the length, so
/// no input can make it panic.
#[derive(Clone, Copy)]
pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    pub(crate) fn len(&self) -> usize {
        self.bytes.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// The next `n` bytes.
    pub(crate) fn take(&mut self, n: usize) -> Result<&'a [u8], Reason> {
        let (head, tail) = self.bytes.split_at_checked(n).ok_or("ends too soon")?;
        self.bytes = tail;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Reason> {
        let (head, tail) = self.bytes.split_first_chunk().ok_or("ends too soon")?;
        self.bytes = tail;
        Ok(*head)
    }

    pub(crate) fn u8(&mut self) -> Result<u8, Reason> {
        Ok(u8::from_le_bytes(self.array()?))
    }

    pub(crate) fn u16(&mut self) -> Result<u16, Reason> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    pub(crate) fn u32(&mut self) -> Result<u32, Reason> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    pub(crate) fn u64(&mut self) -> Result<u64, Reason> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    pub(crate) fn i64(&mut self) -> Result<i64, Reason> {
        Ok(i64::from_le_bytes(self.array()?))
    }

    pub(crate) fn f32(&mut self) -> Result<f32, Reason> {
        Ok(f32::from_le_bytes(self.array()?))
    }

    pub(crate) fn string(&mut self) -> Result<&'a str, Reason> {
        let len = usize::from(self.u16()?);
        std::str::from_utf8(self.take(len)?).map_err(|_| "a string is not UTF-8")
    }

    pub(crate) fn varint(&mut self) -> Result<u32, Reason> {
        let mut value = 0;
        for shift in [0, 7, 14, 21, 28] {
            let byte = self.u8()?;
            let bits = u32::from(byte & 0x7F);
            // The fifth byte holds the four bits that are left of 32.
            if shift == 28 && byte > 0x0F {
                break;
            }
            value |= bits << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err("a varint does not fit 32 bits")
    }

    /// Fails if anything is left.
    pub(crate) fn end(&self) -> Result<(), Reason> {
        if self.is_empty() {
            Ok(())
        } else {
            Err("bytes left over in a record")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_is_the_ieee_one() {
        // The check value of CRC-32/ISO-HDLC, for "123456789".
        assert_eq!(crc32(b'1', b"23456789"), 0xCBF4_3926);
    }

    #[test]
    fn varints_round_trip_and_overflow_is_refused() {
        for value in [0, 1, 127, 128, 16_383, 16_384, 32_768, u32::MAX] {
            let mut bytes = Vec::new();
            varint(&mut bytes, value);
            let mut reader = Reader::new(&bytes);
            assert_eq!(reader.varint(), Ok(value));
            assert!(reader.is_empty());
        }
        for bad in [
            &[0xFF, 0xFF, 0xFF, 0xFF, 0x10][..],
            &[0x80, 0x80, 0x80, 0x80, 0x80, 0x00],
            &[0x80],
        ] {
            assert!(Reader::new(bad).varint().is_err(), "{bad:?}");
        }
    }
}
