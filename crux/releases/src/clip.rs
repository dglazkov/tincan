//! What an MP4 says of itself, as far as a clip is held to it.

/// How long a film is, and what it is of.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Film {
    /// Its length, in the units of which there are `scale` a second.
    pub length: u64,
    pub scale: u32,
    pub sound: bool,
}

impl Film {
    /// Whether it is longer than so many seconds.
    pub fn over(&self, seconds: u64) -> bool {
        u128::from(self.length) > u128::from(seconds) * u128::from(self.scale)
    }

    /// Its length in seconds, to a tenth and never less than it is, so that one over a limit says so.
    pub fn seconds(&self) -> f64 {
        (self.length as f64 / f64::from(self.scale) * 10.0).ceil() / 10.0
    }
}

/// What `bytes` say of the film in them: none where they are no MP4 with a picture, or don't say its length.
pub fn film(bytes: &[u8]) -> Option<Film> {
    let moov = inside(bytes, b"moov")?;
    // Its length is where the film's header has it. One written a fragment at a time has 0 there.
    let header = inside(moov, b"mvhd")?;
    let (scale, length) = match header.first()? {
        0 => (number(header, 12, 4)?, number(header, 16, 4)?),
        _ => (number(header, 20, 4)?, number(header, 24, 8)?),
    };
    let unknown = matches!(length, 0 | 0xffff_ffff | u64::MAX);
    let kinds: Vec<&[u8]> = boxes(moov)
        .filter(|(kind, _)| *kind == b"trak")
        .filter_map(|(_, track)| inside(inside(track, b"mdia")?, b"hdlr")?.get(8..12))
        .collect();
    let film = Film {
        length,
        scale: scale as u32,
        sound: kinds.contains(&&b"soun"[..]),
    };
    (scale > 0 && !unknown && kinds.contains(&&b"vide"[..])).then_some(film)
}

/// What is in the first box of this kind.
fn inside<'a>(bytes: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(bytes)
        .find(|(this, _)| *this == kind)
        .map(|(_, body)| body)
}

/// Each box in `bytes`, its kind and what is in it, up to the first that isn't whole.
fn boxes(bytes: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut rest = bytes;
    std::iter::from_fn(move || {
        let (head, size) = match number(rest, 0, 4)? {
            0 => (8, rest.len() as u64),
            1 => (16, number(rest, 8, 8)?),
            size => (8, size),
        };
        let size = usize::try_from(size).ok()?;
        let (kind, body) = (rest.get(4..8)?, rest.get(head..size)?);
        rest = &rest[size..];
        Some((kind, body))
    })
}

/// The number in the `of` bytes at `at`, its largest byte first.
fn number(bytes: &[u8], at: usize, of: usize) -> Option<u64> {
    let bytes = bytes.get(at..at + of)?;
    Some(bytes.iter().fold(0, |n, &b| n << 8 | u64::from(b)))
}
