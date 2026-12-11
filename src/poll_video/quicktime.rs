//! Narrow fallback for a raw/JPEG MOV sample-entry PAR lost by discovery (#116).
//! Follow atom boundaries, never search media payload for a `pasp` byte pattern.
//! https://developer.apple.com/documentation/quicktime-file-format/pixel_aspect_ratio

use crate::platform::ReadAt;
use std::fs::File;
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
    let metadata = metadata(&mut Reader {
        file,
        remaining: MAX_ATOMS,
        cancelled,
    })?;
    (metadata.encoded == (width, height)).then_some(metadata.par)
}

struct Metadata {
    track: Atom,
    encoded: (u32, u32),
    par: Fraction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlaybackGeometry {
    pub coded_display: (i32, i32),
    pub corrected_display: (i32, i32),
}

/// A correction is used only if the decoder reports the known coded size.
/// Already-correct or otherwise transformed decoder geometry is left intact.
impl PlaybackGeometry {
    pub fn correction(self, decoded: (i32, i32)) -> Option<(i32, i32)> {
        let (width, height) = self.corrected_display;
        let ratio = f64::from(width) / f64::from(height);
        // GtkAspectFrame's supported ratio range; never silently clamp geometry.
        (width > 0
            && height > 0
            && (0.0001..=10_000.0).contains(&ratio)
            && decoded == self.coded_display
            && decoded != self.corrected_display)
            .then_some(self.corrected_display)
    }
}

pub(crate) async fn inspect_playback(file: &File) -> Option<PlaybackGeometry> {
    let file = file.try_clone().ok()?;
    let cancelled = std::sync::Arc::new(AtomicBool::new(false));
    struct Cancel(std::sync::Arc<AtomicBool>);
    impl Drop for Cancel {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    let _cancel = Cancel(cancelled.clone());
    tokio::task::spawn_blocking(move || playback_geometry(&file, &cancelled))
        .await
        .ok()
        .flatten()
}

/// Only a single raw/JPEG description and a version-0 orthogonal track matrix.
/// Read the existing complete file, never a remote/streaming source or payload.
pub(crate) fn playback_geometry(file: &File, cancelled: &AtomicBool) -> Option<PlaybackGeometry> {
    let mut reader = Reader {
        file,
        remaining: MAX_ATOMS,
        cancelled,
    };
    let metadata = metadata(&mut reader)?;
    if metadata.par == Fraction::new(1, 1) {
        return None;
    }
    // QTFF tkhd version 0: 40 bytes before its 36-byte matrix.
    // https://developer.apple.com/documentation/quicktime-file-format/track_header_atom
    let track = reader.child(metadata.track, b"tkhd")?;
    let header = reader.read::<84>(track.payload, track.end)?;
    if header[0] != 0
        || header[76..80] != (metadata.encoded.0 << 16).to_be_bytes()
        || header[80..84] != (metadata.encoded.1 << 16).to_be_bytes()
    {
        return None;
    }
    let matrix: [[u8; 4]; 9] = header[40..76].as_chunks::<4>().0.try_into().ok()?;
    let matrix = matrix.map(i32::from_be_bytes);
    if matrix[2] != 0 || matrix[5] != 0 || matrix[8] != 1 << 30 {
        return None;
    }
    let unit: i32 = 1 << 16;
    let axis = |value: i32| value == unit || value == -unit;
    let swapped = if axis(matrix[0]) && axis(matrix[4]) && matrix[1] == 0 && matrix[3] == 0 {
        false
    } else if matrix[0] == 0 && matrix[4] == 0 && axis(matrix[1]) && axis(matrix[3]) {
        true
    } else {
        return None;
    };
    let orientation = swapped.then_some("rotate-90");
    Some(PlaybackGeometry {
        coded_display: super::display_dimensions(
            metadata.encoded.0,
            metadata.encoded.1,
            Fraction::new(1, 1),
            orientation,
        )
        .ok()?,
        corrected_display: super::display_dimensions(
            metadata.encoded.0,
            metadata.encoded.1,
            metadata.par,
            orientation,
        )
        .ok()?,
    })
}

fn metadata(reader: &mut Reader<'_>) -> Option<Metadata> {
    let roots = reader.children(0, reader.file.metadata().ok()?.len(), false)?;
    let moov = unique(&roots, b"moov")?;
    let tracks = reader.children(moov.payload, moov.end, false)?;
    let mut video = None;
    for track in tracks.into_iter().filter(|atom| &atom.kind == b"trak") {
        let mdia = reader.child(track, b"mdia")?;
        let handler = reader.child(mdia, b"hdlr")?;
        if &reader.read::<4>(handler.payload.checked_add(8)?, handler.end)? == b"vide"
            && video.replace((track, mdia)).is_some()
        {
            return None;
        }
    }
    let (track, mdia) = video?;
    let minf = reader.child(mdia, b"minf")?;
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
        || encoded_width == 0
        || encoded_height == 0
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
    let par = Fraction::new(
        i32::try_from(numerator / a).ok()?,
        i32::try_from(denominator / a).ok()?,
    );
    Some(Metadata {
        track,
        encoded: (encoded_width, encoded_height),
        par,
    })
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
        let mut file = crate::storage::temporary_file("test-fixtures").unwrap();
        file.write_all(bytes).unwrap();
        pixel_aspect_ratio(&file, 160, 96, &AtomicBool::new(false))
    }

    fn playback_movie(matrix: [i32; 9], version: u8) -> Vec<u8> {
        let mut header = vec![0; 84];
        header[0] = version;
        for (slot, value) in header[40..76].as_chunks_mut::<4>().0.iter_mut().zip(matrix) {
            slot.copy_from_slice(&value.to_be_bytes());
        }
        header[76..80].copy_from_slice(&(160u32 << 16).to_be_bytes());
        header[80..84].copy_from_slice(&(96u32 << 16).to_be_bytes());
        let mut payload = track(b"vide", &[entry(b"raw ", 6, 5)])[8..].to_vec();
        payload.extend(atom(b"tkhd", &header));
        atom(b"moov", &atom(b"trak", &payload))
    }

    fn playback(bytes: &[u8]) -> Option<PlaybackGeometry> {
        let mut file = crate::storage::temporary_file("test-fixtures").unwrap();
        file.write_all(bytes).unwrap();
        playback_geometry(&file, &AtomicBool::new(false))
    }

    #[test]
    fn playback_geometry_accepts_only_orthogonal_unambiguous_tracks() {
        let unit = 1 << 16;
        let identity = [unit, 0, 0, 0, unit, 0, 0, 0, 1 << 30];
        let plain = playback(&playback_movie(identity, 0)).unwrap();
        assert_eq!(plain.correction((160, 96)), Some((192, 96)));
        assert_eq!(plain.correction((192, 96)), None);
        assert_eq!(plain.correction((320, 192)), None);
        for (a, b) in [(unit, unit), (unit, -unit), (-unit, unit), (-unit, -unit)] {
            let matrix = [0, a, 0, b, 0, 0, 96 * unit, 0, 1 << 30];
            let rotated = playback(&playback_movie(matrix, 0)).unwrap();
            assert_eq!(rotated.correction((96, 160)), Some((96, 192)));
            assert_eq!(rotated.correction((96, 192)), None);
        }
        for (index, value) in [(0, unit * 2), (1, unit / 2), (2, 1), (5, 1), (8, 1)] {
            let mut matrix = identity;
            matrix[index] = value;
            assert!(playback(&playback_movie(matrix, 0)).is_none());
        }
        assert!(playback(&playback_movie(identity, 1)).is_none());
        let bytes = playback_movie(identity, 0);
        for end in 0..bytes.len() {
            assert!(
                playback(&bytes[..end]).is_none(),
                "Accepted truncated header at {end}"
            );
        }
        assert!(
            playback(&movie(&[entry(b"raw ", 6, 5)])).is_none(),
            "Missing track matrix"
        );
        assert!(
            playback(&movie(&[entry(b"avc1", 6, 5)])).is_none(),
            "Unsupported codec"
        );
    }

    #[test]
    fn playback_probe_preserves_the_file_cursor_and_honors_cancellation() {
        let unit = 1 << 16;
        let mut file = crate::storage::temporary_file("test-fixtures").unwrap();
        file.write_all(&playback_movie([unit, 0, 0, 0, unit, 0, 0, 0, 1 << 30], 0))
            .unwrap();
        file.seek(SeekFrom::Start(7)).unwrap();
        assert!(playback_geometry(&file, &AtomicBool::new(false)).is_some());
        assert_eq!(file.stream_position().unwrap(), 7);
        assert!(playback_geometry(&file, &AtomicBool::new(true)).is_none());
        assert_eq!(file.stream_position().unwrap(), 7);
        for corrected_display in [(0, 1), (1, 0), (-1, 2), (1, 100_001), (100_001, 1)] {
            let geometry = PlaybackGeometry {
                coded_display: (160, 96),
                corrected_display,
            };
            assert!(geometry.correction((160, 96)).is_none());
        }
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
        let mut file = crate::storage::temporary_file("test-fixtures").unwrap();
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
        let mut file = crate::storage::temporary_file("test-fixtures").unwrap();
        file.write_all(&valid).unwrap();
        assert_eq!(
            pixel_aspect_ratio(&file, 160, 96, &AtomicBool::new(true)),
            None
        );
    }

    #[test]
    fn skips_large_media_atoms_without_changing_the_snapshot_reader_offset() {
        let mut file = crate::storage::temporary_file("test-fixtures").unwrap();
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
