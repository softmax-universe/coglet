//! Read events and write arguments in place, for guests that run many times a
//! second. `Event` and `Action` build value trees and check them against the
//! schemas on both sides of every step, which costs more than most policies.
//!
//! The host has already checked the events it sends, and it checks every action it
//! receives, so a guest that skips its own checks gives up only early errors. `events`
//! accepts an empty batch and leaves missing fields empty; no host sends either.
use crate::HostError;

type Result<T> = std::result::Result<T, HostError>;

/// A cursor over one CBOR item after another. Copies nothing.
#[derive(Clone, Copy, Debug)]
pub struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The encoded items still to be read.
    pub fn as_bytes(&self) -> &'a [u8] {
        self.0
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let (head, rest) = self
            .0
            .split_at_checked(len)
            .ok_or(HostError::InvalidArgument)?;
        self.0 = rest;
        Ok(head)
    }

    #[inline]
    fn head(&mut self) -> Result<(u8, u64)> {
        let first = self.take(1)?[0];
        let value = match first & 31 {
            small @ 0..=23 => small.into(),
            size @ 24..=27 => self
                .take(1 << (size - 24))?
                .iter()
                .fold(0, |value, byte| value << 8 | u64::from(*byte)),
            _ => return Err(HostError::InvalidArgument),
        };
        Ok((first >> 5, value))
    }

    fn expect(&mut self, major: u8) -> Result<u64> {
        match self.head()? {
            (found, value) if found == major => Ok(value),
            _ => Err(HostError::InvalidArgument),
        }
    }

    /// Enter an array: this many items follow.
    pub fn array(&mut self) -> Result<u64> {
        self.expect(4)
    }

    /// Enter a map: this many keys follow, each with its value after it.
    pub fn map(&mut self) -> Result<u64> {
        self.expect(5)
    }

    pub fn text(&mut self) -> Result<&'a str> {
        let len = self.expect(3)?;
        let len = usize::try_from(len).map_err(|_| HostError::InvalidArgument)?;
        std::str::from_utf8(self.take(len)?).map_err(|_| HostError::InvalidArgument)
    }

    pub fn uint(&mut self) -> Result<u64> {
        self.expect(0)
    }

    #[inline]
    pub fn int(&mut self) -> Result<i64> {
        let (major, value) = self.head()?;
        let value = i64::try_from(value).map_err(|_| HostError::InvalidArgument)?;
        match major {
            0 => Ok(value),
            1 => Ok(!value),
            _ => Err(HostError::InvalidArgument),
        }
    }

    pub fn bool(&mut self) -> Result<bool> {
        match self.expect(7)? {
            20 => Ok(false),
            21 => Ok(true),
            _ => Err(HostError::InvalidArgument),
        }
    }

    /// Step over one item and return a reader of just that item.
    pub fn item(&mut self) -> Result<Reader<'a>> {
        let start = self.0;
        // Items still to pass, so that nesting needs no recursion.
        let mut left = 1u64;
        while left > 0 {
            left -= 1;
            let (major, value) = self.head()?;
            match major {
                3 => {
                    self.take(usize::try_from(value).map_err(|_| HostError::InvalidArgument)?)?;
                }
                4 | 5 => {
                    left = value
                        .checked_mul(u64::from(major) - 3)
                        .and_then(|items| left.checked_add(items))
                        .ok_or(HostError::InvalidArgument)?;
                }
                // Byte strings and tags, which no event contains.
                2 | 6 => return Err(HostError::InvalidArgument),
                _ => {}
            }
        }
        Ok(Reader(&start[..start.len() - self.0.len()]))
    }

    /// The value of `key` in the map this reader is at, if it is there.
    pub fn get(mut self, key: &str) -> Result<Option<Reader<'a>>> {
        for _ in 0..self.map()? {
            let found = self.text()? == key;
            let value = self.item()?;
            if found {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }
}

/// One event of a step, with its payload unread.
#[derive(Clone, Copy, Debug)]
pub struct RawEvent<'a> {
    pub kind: &'a str,
    pub source: &'a str,
    pub correlation_id: &'a str,
    pub logical_time: u64,
    pub payload: Reader<'a>,
}

/// The events of a step, for a `#[coglet(raw)]` function.
pub fn events(bytes: &[u8]) -> impl Iterator<Item = Result<RawEvent<'_>>> {
    let mut reader = Reader::new(bytes);
    let mut left = reader.array();
    std::iter::from_fn(move || match &mut left {
        Ok(0) => None,
        Ok(count) => {
            *count -= 1;
            let event = reader.item().and_then(event);
            if event.is_err() {
                left = Ok(0);
            }
            Some(event)
        }
        Err(_) => Some(Err(std::mem::replace(&mut left, Ok(0)).unwrap_err())),
    })
}

fn event(mut fields: Reader<'_>) -> Result<RawEvent<'_>> {
    let mut event = RawEvent {
        kind: "",
        source: "",
        correlation_id: "",
        logical_time: 0,
        payload: Reader::new(&[]),
    };
    for _ in 0..fields.map()? {
        match fields.text()? {
            "kind" => event.kind = fields.text()?,
            "source" => event.source = fields.text()?,
            "correlation_id" => event.correlation_id = fields.text()?,
            "logical_time" => event.logical_time = fields.uint()?,
            "payload" => event.payload = fields.item()?,
            _ => {
                fields.item()?;
            }
        }
    }
    Ok(event)
}

/// Appends items in the order they are written. A map's keys must be written
/// shortest first and then alphabetically, or the host refuses the result.
#[derive(Clone, Debug, Default)]
pub struct Writer(Vec<u8>);

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }

    fn head(&mut self, major: u8, value: u64) -> &mut Self {
        let bytes = value.to_be_bytes();
        let (info, skip) = match value {
            0..=23 => (value as u8, 8),
            24..=0xff => (24, 7),
            0x100..=0xffff => (25, 6),
            0x1_0000..=0xffff_ffff => (26, 4),
            _ => (27, 0),
        };
        self.0.push(major << 5 | info);
        self.0.extend_from_slice(&bytes[skip..]);
        self
    }

    /// Start an array of exactly `len` items.
    pub fn array(&mut self, len: usize) -> &mut Self {
        self.head(4, len as u64)
    }

    /// Start a map of exactly `len` keys, each followed by its value.
    pub fn map(&mut self, len: usize) -> &mut Self {
        self.head(5, len as u64)
    }

    pub fn text(&mut self, text: &str) -> &mut Self {
        self.head(3, text.len() as u64);
        self.0.extend_from_slice(text.as_bytes());
        self
    }

    pub fn uint(&mut self, value: u64) -> &mut Self {
        self.head(0, value)
    }

    pub fn int(&mut self, value: i64) -> &mut Self {
        if value < 0 {
            self.head(1, !value as u64)
        } else {
            self.head(0, value as u64)
        }
    }

    pub fn bool(&mut self, value: bool) -> &mut Self {
        self.head(7, 20 + u64::from(value))
    }

    /// Items that are already encoded.
    pub fn raw(&mut self, items: &[u8]) -> &mut Self {
        self.0.extend_from_slice(items);
        self
    }
}
