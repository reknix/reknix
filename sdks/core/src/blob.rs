//! The saved state. Little endian:
//!
//! `"RKNX"`, version, flags, player id (16), session id (16), session start and
//! end (f64), the platform and versions as length (u16) and JSON members, then
//! every event as length (u32) and JSON, then a checksum (u32) of everything
//! before it. Damaged or cut-off bytes fail the checksum. Since version 3, the
//! number of the last event (u32) is before the platform and versions, and since
//! version 2 there are platform and versions. Older versions are still read.

const MAGIC: &[u8; 4] = b"RKNX";
const VERSION: u8 = 3;
const CONSENT: u8 = 1;
const PLAYER: u8 = 2;
const SESSION: u8 = 4;
const HEADER: usize = 4 + 1 + 1 + 16 + 16 + 8 + 8;

pub type Session = ([u8; 16], f64, f64);

pub struct State<'a> {
    pub consent: bool,
    pub player: Option<[u8; 16]>,
    pub session: Option<Session>,
    /// The number of the last event of the session. 0 before version 3.
    pub seq: u32,
    /// The platform and versions of the run that saved. Empty in version 1.
    pub versions: &'a [u8],
    events: &'a [u8],
}

impl<'a> State<'a> {
    /// The saved events, oldest first.
    pub fn events(&self) -> impl Iterator<Item = &'a [u8]> {
        let mut rest = self.events;
        std::iter::from_fn(move || {
            let len = u32::from_le_bytes(array(rest, 0)?) as usize;
            let event = rest.get(4..len.checked_add(4)?)?;
            rest = &rest[4 + len..];
            Some(event)
        })
    }
}

fn array<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at + N)?.try_into().ok()
}

/// FNV-1a
fn checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5, |sum, &byte| {
        (sum ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

pub fn read(blob: &[u8]) -> Option<State<'_>> {
    let (data, sum) = blob.split_at(blob.len().checked_sub(4)?);
    if data.len() < HEADER
        || !data.starts_with(MAGIC)
        || !(1..=VERSION).contains(&data[4])
        || checksum(data) != u32::from_le_bytes(array(sum, 0)?)
    {
        return None;
    }
    let flags = data[5];
    let mut events = &data[HEADER..];
    let mut versions: &[u8] = &[];
    let mut seq = 0;
    if data[4] > 2 {
        seq = u32::from_le_bytes(array(events, 0)?);
        events = &events[4..];
    }
    if data[4] > 1 {
        let len = usize::from(u16::from_le_bytes(array(events, 0)?));
        versions = events.get(2..2 + len)?;
        events = &events[2 + len..];
    }
    Some(State {
        consent: flags & CONSENT != 0,
        player: (flags & PLAYER != 0).then_some(array(data, 6)?),
        session: (flags & SESSION != 0).then_some((
            array(data, 22)?,
            f64::from_le_bytes(array(data, 38)?),
            f64::from_le_bytes(array(data, 46)?),
        )),
        seq,
        versions,
        events,
    })
}

pub struct Writer<'a>(&'a mut Vec<u8>);

impl<'a> Writer<'a> {
    pub fn new(
        out: &'a mut Vec<u8>,
        consent: bool,
        player: Option<[u8; 16]>,
        session: Option<Session>,
        seq: u32,
        versions: &[u8],
    ) -> Self {
        out.clear();
        out.extend_from_slice(MAGIC);
        out.push(VERSION);
        let mut flags = if consent { CONSENT } else { 0 };
        flags |= if player.is_some() { PLAYER } else { 0 };
        flags |= if session.is_some() { SESSION } else { 0 };
        out.push(flags);
        let (id, start, end) = session.unwrap_or_default();
        out.extend_from_slice(&player.unwrap_or_default());
        out.extend_from_slice(&id);
        out.extend_from_slice(&start.to_le_bytes());
        out.extend_from_slice(&end.to_le_bytes());
        out.extend_from_slice(&seq.to_le_bytes());
        // At most a few hundred bytes: the three texts are cut.
        out.extend_from_slice(&(versions.len() as u16).to_le_bytes());
        out.extend_from_slice(versions);
        Writer(out)
    }

    /// An event in two parts, as it lies in the ring.
    pub fn event(&mut self, first: &[u8], rest: &[u8]) {
        let len = (first.len() + rest.len()) as u32;
        self.0.extend_from_slice(&len.to_le_bytes());
        self.0.extend_from_slice(first);
        self.0.extend_from_slice(rest);
    }

    pub fn finish(self) {
        let sum = checksum(self.0);
        self.0.extend_from_slice(&sum.to_le_bytes());
    }
}
