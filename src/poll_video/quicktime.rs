//! Narrow fallback for a raw/JPEG MOV sample-entry PAR lost by discovery (#116).
//! Follow atom boundaries, never search media payload for a `pasp` byte pattern.
//! https://developer.apple.com/documentation/quicktime-file-format/pixel_aspect_ratio

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicBool, Ordering};

use gstreamer::Fraction;

const MAX_ATOMS: usize = 2048;

#[derive(Clone, Copy)]
struct Atom {
    kind: [u8; 4],
    start: u64,
    payload: u64,
    end: u64,
}

struct Reader<'a> {
    file: &'a File,
    remaining: usize,
    cancelled: &'a AtomicBool,
}

impl Reader<'_> {
    fn read<const N: usize>(&self, offset: u64, end: u64) -> Option<[u8; N]> {
        if self.cancelled.load(Ordering::Acquire) || end.checked_sub(offset)? < N as u64 {
            return None;
        }
        let mut bytes = [0; N];
        self.file.read_exact_at(&mut bytes, offset).ok()?;
        Some(bytes)
    }

    fn children(&mut self, mut start: u64, end: u64, terminator: bool) -> Option<Vec<Atom>> {
        let mut atoms = Vec::new();
        while start < end {
            // QuickTime permits exactly four zero bytes after visual extensions.
            if terminator && end - start == 4 && self.read::<4>(start, end)? == [0; 4] {
                break;
            }
            self.remaining = self.remaining.checked_sub(1)?;
            let header = self.read::<8>(start, end)?;
            let short_size = u32::from_be_bytes(header[..4].try_into().ok()?);
            let (size, header_size) = match short_size {
                0 => (end - start, 8),
                1 => (u64::from_be_bytes(self.read::<8>(start + 8, end)?), 16),
                size => (u64::from(size), 8),
            };
            let next = start.checked_add(size)?;
            if size < header_size || next > end {
                return None;
            }
            atoms.push(Atom {
                kind: header[4..].try_into().ok()?,
                start,
                payload: start + header_size,
                end: next,
            });
            start = next;
        }
        Some(atoms)
    }

    fn child(&mut self, parent: Atom, kind: &[u8; 4]) -> Option<Atom> {
        unique(&self.children(parent.payload, parent.end, false)?, kind)
    }
}

fn unique(atoms: &[Atom], kind: &[u8; 4]) -> Option<Atom> {
    let mut matches = atoms.iter().filter(|atom| &atom.kind == kind);
    let atom = *matches.next()?;
    matches.next().is_none().then_some(atom)
}

/// Only unambiguous, version-0 raw RGB/JPEG descriptions are interpreted.
/// Unsupported/malformed metadata leaves the ordinary discovery result intact.
/// All reads are bounded headers on the existing immutable upload snapshot.
pub(super) fn pixel_aspect_ratio(
    file: &File,
    width: u32,
    height: u32,
    cancelled: &AtomicBool,
) -> Option<Fraction> {
    let mut reader = Reader {
        file,
        remaining: MAX_ATOMS,
        cancelled,
    };
    let roots = reader.children(0, file.metadata().ok()?.len(), false)?;
    let moov = unique(&roots, b"moov")?;
    let tracks = reader.children(moov.payload, moov.end, false)?;
    let mut video = None;
    for track in tracks.into_iter().filter(|atom| &atom.kind == b"trak") {
        let mdia = reader.child(track, b"mdia")?;
        let handler = reader.child(mdia, b"hdlr")?;
        if &reader.read::<4>(handler.payload.checked_add(8)?, handler.end)? == b"vide"
            && video.replace(mdia).is_some()
        {
            return None;
        }
    }
    let minf = reader.child(video?, b"minf")?;
    let stbl = reader.child(minf, b"stbl")?;
    let stsd = reader.child(stbl, b"stsd")?;
    let description = reader.read::<8>(stsd.payload, stsd.end)?;
    // A changing sample description or a second video track needs stream/track
    // selection beyond this fallback's scope; do not choose one by its size.
    if description[0] != 0 || description[4..] != 1u32.to_be_bytes() {
        return None;
    }
    let entries = reader.children(stsd.payload + 8, stsd.end, false)?;
    if entries.len() != 1 {
        return None;
    }
    let entry = entries[0];
    if ![*b"raw ", *b"jpeg"].contains(&entry.kind) || entry.payload - entry.start != 8 {
        return None;
    }
    let header = reader.read::<86>(entry.start, entry.end)?;
    let encoded_width = u32::from(u16::from_be_bytes(header[32..34].try_into().ok()?));
    let encoded_height = u32::from(u16::from_be_bytes(header[34..36].try_into().ok()?));
    let depth = u16::from_be_bytes(header[82..84].try_into().ok()?);
    if header[16..18] != [0; 2]
        || (encoded_width, encoded_height) != (width, height)
        || (entry.kind == *b"raw " && !matches!(depth, 24 | 32))
    {
        return None;
    }
    let extensions = reader.children(entry.start + 86, entry.end, true)?;
    let pasp = unique(&extensions, b"pasp")?;
    if pasp.end - pasp.payload != 8 {
        return None;
    }
    let spacing = reader.read::<8>(pasp.payload, pasp.end)?;
    let numerator = u32::from_be_bytes(spacing[..4].try_into().ok()?);
    let denominator = u32::from_be_bytes(spacing[4..].try_into().ok()?);
    if numerator == 0 || denominator == 0 {
        return None;
    }
    let (mut a, mut b) = (numerator, denominator);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    Some(Fraction::new(
        i32::try_from(numerator / a).ok()?,
        i32::try_from(denominator / a).ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};

    fn atom(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut bytes = u32::try_from(data.len() + 8)
            .unwrap()
            .to_be_bytes()
            .to_vec();
        bytes.extend(kind);
        bytes.extend(data);
        bytes
    }

    fn entry(kind: &[u8; 4], numerator: u32, denominator: u32) -> Vec<u8> {
        // QTFF version-0 VisualSampleEntry: 78 bytes after the atom header.
        let mut description = vec![0; 78];
        description[6..8].copy_from_slice(&1u16.to_be_bytes());
        description[24..26].copy_from_slice(&160u16.to_be_bytes());
        description[26..28].copy_from_slice(&96u16.to_be_bytes());
        description[74..76].copy_from_slice(&24u16.to_be_bytes());
        description[76..78].copy_from_slice(&u16::MAX.to_be_bytes());
        let mut spacing = numerator.to_be_bytes().to_vec();
        spacing.extend(denominator.to_be_bytes());
        description.extend(atom(b"pasp", &spacing));
        atom(kind, &description)
    }

    fn track(handler: &[u8; 4], entries: &[Vec<u8>]) -> Vec<u8> {
        let mut description = vec![0; 4];
        description.extend(u32::try_from(entries.len()).unwrap().to_be_bytes());
        description.extend(entries.concat());
        let stbl = atom(b"stbl", &atom(b"stsd", &description));
        let minf = atom(b"minf", &stbl);
        let mut hdlr = vec![0; 8];
        hdlr.extend(handler);
        hdlr.extend([0; 12]);
        let mut mdia = atom(b"hdlr", &hdlr);
        mdia.extend(minf);
        atom(b"trak", &atom(b"mdia", &mdia))
    }

    fn movie(entries: &[Vec<u8>]) -> Vec<u8> {
        atom(b"moov", &track(b"vide", entries))
    }

    fn parse(bytes: &[u8]) -> Option<Fraction> {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        pixel_aspect_ratio(&file, 160, 96, &AtomicBool::new(false))
    }

    #[test]
    fn reads_raw_and_jpeg_spacing_and_optional_extension_terminator() {
        for codec in [b"raw ", b"jpeg"] {
            assert_eq!(
                parse(&movie(&[entry(codec, 6, 5)])),
                Some(Fraction::new(6, 5))
            );
            assert_eq!(
                parse(&movie(&[entry(codec, u32::MAX, u32::MAX)])),
                Some(Fraction::new(1, 1))
            );
            let mut terminated = entry(codec, 6, 5);
            terminated.extend([0; 4]);
            let length = u32::try_from(terminated.len()).unwrap().to_be_bytes();
            terminated[..4].copy_from_slice(&length);
            assert_eq!(parse(&movie(&[terminated])), Some(Fraction::new(6, 5)));
        }
    }

    #[test]
    fn matches_the_only_video_description_and_never_uses_audio_or_payload_bytes() {
        let raw = entry(b"raw ", 6, 5);
        let mut tracks = track(b"soun", &[entry(b"raw ", 9, 1)]);
        tracks.extend(track(b"vide", std::slice::from_ref(&raw)));
        assert_eq!(parse(&atom(b"moov", &tracks)), Some(Fraction::new(6, 5)));
        assert_eq!(
            parse(&atom(b"moov", &track(b"soun", std::slice::from_ref(&raw)))),
            None
        );
        let mut bytes = atom(b"mdat", &movie(&[entry(b"raw ", 9, 1)]));
        assert_eq!(parse(&bytes), None);
        bytes.extend(movie(std::slice::from_ref(&raw)));
        assert_eq!(parse(&bytes), Some(Fraction::new(6, 5)));
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&bytes).unwrap();
        assert_eq!(
            pixel_aspect_ratio(&file, 96, 160, &AtomicBool::new(false)),
            None
        );
        assert_eq!(parse(&movie(&[raw.clone(), raw.clone()])), None);
        let mut tracks = track(b"vide", std::slice::from_ref(&raw));
        tracks.extend(track(b"vide", &[raw]));
        assert_eq!(parse(&atom(b"moov", &tracks)), None);
    }

    #[test]
    fn declines_invalid_ratios_ambiguous_extensions_and_unsupported_descriptions() {
        for (numerator, denominator) in [(0, 5), (6, 0), (u32::MAX, 1)] {
            assert_eq!(
                parse(&movie(&[entry(b"raw ", numerator, denominator)])),
                None
            );
        }
        assert_eq!(parse(&movie(&[entry(b"avc1", 6, 5)])), None);
        let mut raw = entry(b"raw ", 6, 5);
        raw[16..18].copy_from_slice(&1u16.to_be_bytes());
        assert_eq!(parse(&movie(&[raw])), None);
        let mut indexed = entry(b"raw ", 6, 5);
        indexed[82..84].copy_from_slice(&8u16.to_be_bytes());
        assert_eq!(parse(&movie(&[indexed])), None);
        let mut duplicated = entry(b"raw ", 6, 5);
        duplicated.extend(atom(b"pasp", &[0; 8]));
        let length = u32::try_from(duplicated.len()).unwrap().to_be_bytes();
        duplicated[..4].copy_from_slice(&length);
        assert_eq!(parse(&movie(&[duplicated])), None);
    }

    #[test]
    fn bounds_atom_sizes_counts_and_cancelled_reads() {
        let valid = movie(&[entry(b"raw ", 6, 5)]);
        for length in 0..valid.len() {
            assert_eq!(parse(&valid[..length]), None, "Truncation at {length}");
        }
        let mut overflowing = 1u32.to_be_bytes().to_vec();
        overflowing.extend(b"moov");
        overflowing.extend(u64::MAX.to_be_bytes());
        assert_eq!(parse(&overflowing), None);
        for size in [4, u32::MAX] {
            let mut bad_entry = entry(b"raw ", 6, 5);
            bad_entry[..4].copy_from_slice(&size.to_be_bytes());
            assert_eq!(parse(&movie(&[bad_entry])), None);
        }
        let mut bad_extension = entry(b"raw ", 6, 5);
        bad_extension[86..90].copy_from_slice(&24u32.to_be_bytes());
        assert_eq!(parse(&movie(&[bad_extension])), None);
        let mut to_end = valid.clone();
        to_end[..4].fill(0);
        assert_eq!(parse(&to_end), Some(Fraction::new(6, 5)));
        let mut large_header = 1u32.to_be_bytes().to_vec();
        large_header.extend(b"moov");
        large_header.extend(u64::try_from(valid.len() + 8).unwrap().to_be_bytes());
        large_header.extend(&valid[8..]);
        assert_eq!(parse(&large_header), Some(Fraction::new(6, 5)));
        let mut bytes = atom(b"free", &[]).repeat(MAX_ATOMS);
        bytes.extend(&valid);
        assert_eq!(parse(&bytes), None);
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&valid).unwrap();
        assert_eq!(
            pixel_aspect_ratio(&file, 160, 96, &AtomicBool::new(true)),
            None
        );
    }

    #[test]
    fn skips_large_media_atoms_without_changing_the_snapshot_reader_offset() {
        let mut file = tempfile::tempfile().unwrap();
        let media_size = 64 * 1024 * 1024u64;
        file.write_all(&1u32.to_be_bytes()).unwrap();
        file.write_all(b"mdat").unwrap();
        file.write_all(&media_size.to_be_bytes()).unwrap();
        file.seek(SeekFrom::Start(media_size)).unwrap();
        file.write_all(&movie(&[entry(b"raw ", 6, 5)])).unwrap();
        file.seek(SeekFrom::Start(3)).unwrap();
        assert_eq!(
            pixel_aspect_ratio(&file, 160, 96, &AtomicBool::new(false)),
            Some(Fraction::new(6, 5))
        );
        assert_eq!(file.stream_position().unwrap(), 3);
    }
}
