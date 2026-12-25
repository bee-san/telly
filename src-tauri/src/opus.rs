//! Opus sound in an MKV, as WebView2 needs it described. Most rips pack
//! several Opus frames in a block ("lacing") and don't say how long a frame
//! lasts, as they do for other audio. Since version 159, WebView2 plays those
//! frames at the wrong times: speech sounds sped up. So Telly hands the player
//! the rip's track list with the length written in. The rip isn't changed.

use std::ops::Range;

/// How much of a rip's start is looked through for its track list.
pub const HEAD: u64 = 1 << 20;

const SEGMENT: u64 = 0x1853_8067;
const TRACKS: u64 = 0x1654_AE6B;
const TRACK: u64 = 0xAE;
const CODEC: u64 = 0x86;
const DEFAULT_DURATION: u64 = 0x23_E383;
/// What a track plays without, making room for the length: padding, its name, its ID and its warm-up after a seek.
const SPARE: [u64; 4] = [0xEC, 0x536E, 0x73C5, 0x56BB];
/// "A frame lasts 20 ms" (in nanoseconds), as Opus encoders make them.
const LENGTH: [u8; 8] = [0x23, 0xE3, 0x83, 0x84, 0x01, 0x31, 0x2D, 0x00];

/// A number at `at` in an MKV and where it ends: an element's ID (with its length marker kept) or a size.
fn number(b: &[u8], at: usize, id: bool) -> Option<(u64, usize)> {
    let first = *b.get(at)?;
    let length = first.leading_zeros() as usize + 1;
    if length > 8 {
        return None;
    }
    let mut n = if id { first as u64 } else { first as u64 & ((1 << (8 - length)) - 1) };
    for &next in b.get(at + 1..at + length)? {
        n = n << 8 | next as u64;
    }
    Some((n, at + length))
}

/// The elements in `within`: each one's ID, where it starts, and where what's in it is.
fn elements(b: &[u8], within: Range<usize>) -> impl Iterator<Item = (u64, usize, Range<usize>)> + '_ {
    let mut at = within.start;
    std::iter::from_fn(move || {
        if at >= within.end {
            return None;
        }
        let start = at;
        let (id, size_at) = number(b, at, true)?;
        let (size, from) = number(b, size_at, false)?;
        at = from.saturating_add(size as usize);
        Some((id, start, from..at))
    })
}

/// Writes how long a frame lasts into each Opus track that doesn't say, in the
/// first bytes of an MKV (`head`). Nothing after a track moves.
pub fn say_length(head: &mut [u8]) {
    let mut changes: Vec<(usize, Vec<u8>)> = Vec::new();
    let b = &*head;
    let Some((_, _, segment)) = elements(b, 0..b.len()).find(|e| e.0 == SEGMENT) else { return };
    let Some((_, _, tracks)) = elements(b, segment.start..b.len()).find(|e| e.0 == TRACKS) else { return };
    // Subtitle tracks can take the list past the end of `head`; the tracks that are whole are done all the same.
    for (_, _, track) in elements(b, tracks).filter(|e| e.0 == TRACK && e.2.end <= b.len()) {
        let parts: Vec<_> = elements(b, track.clone()).collect();
        let opus = parts.iter().any(|(id, _, r)| *id == CODEC && b.get(r.clone()) == Some(b"A_OPUS"));
        if !opus || parts.iter().any(|p| p.0 == DEFAULT_DURATION) || parts.last().is_none_or(|p| p.2.end != track.end) {
            continue;
        }
        for spared in 1..=SPARE.len() {
            let mut body = LENGTH.to_vec();
            for (_, start, r) in parts.iter().filter(|p| !SPARE[..spared].contains(&p.0)) {
                body.extend(&b[*start..r.end]);
            }
            // What's left over is padding, which takes 2 bytes at least.
            match track.len().checked_sub(body.len()) {
                None | Some(1) => continue,
                Some(0) => {}
                Some(room @ 2..=128) => {
                    body.extend([0xEC, 0x80 | (room - 2) as u8]);
                    body.resize(track.len(), 0);
                }
                Some(room) => {
                    body.push(0xEC);
                    body.extend((0x1000_0000 | (room - 5) as u32).to_be_bytes());
                    body.resize(track.len(), 0);
                }
            }
            changes.push((track.start, body));
            break;
        }
    }
    for (at, body) in changes {
        head[at..at + body.len()].copy_from_slice(&body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(id: &[u8], body: &[u8]) -> Vec<u8> {
        [id, &(0x4000 | body.len() as u16).to_be_bytes(), body].concat()
    }

    fn mkv(tracks: &[Vec<u8>]) -> Vec<u8> {
        let tracks: Vec<u8> = tracks.iter().flat_map(|t| element(&[0xAE], t)).collect();
        let segment = [element(&[0x16, 0x54, 0xAE, 0x6B], &tracks), element(&[0x1F, 0x43, 0xB6, 0x75], b"the sound")].concat();
        [element(&[0x1A, 0x45, 0xDF, 0xA3], b"matroska"), element(&[0x18, 0x53, 0x80, 0x67], &segment)].concat()
    }

    fn track(codec: &str, name: &str) -> Vec<u8> {
        [element(&[0xD7], &[2]), element(&[0x73, 0xC5], &[7; 8]), element(&[0x53, 0x6E], name.as_bytes()), element(&[0x86], codec.as_bytes())].concat()
    }

    /// The parts of each track, as (ID, what's in it).
    fn tracks(b: &[u8]) -> Vec<Vec<(u64, Vec<u8>)>> {
        let segment = elements(b, 0..b.len()).find(|e| e.0 == SEGMENT).unwrap().2;
        let list = elements(b, segment).find(|e| e.0 == TRACKS).unwrap().2;
        elements(b, list).map(|t| elements(b, t.2).map(|p| (p.0, b[p.2].to_vec())).collect()).collect()
    }

    #[test]
    fn an_opus_track_says_how_long_its_frames_last_and_nothing_moves() {
        for name in ["", "Japanese", "[Judas] Japanese Stereo (Opus 112Kbps)", &"a long name ".repeat(20)] {
            let rip = mkv(&[track("A_AAC", name), track("A_OPUS", name)]);
            let mut served = rip.clone();
            say_length(&mut served);
            assert_eq!(served.len(), rip.len());
            assert!(served.ends_with(b"the sound"));
            let (before, after) = (tracks(&rip), tracks(&served));
            assert_eq!(after[0], before[0]);
            assert!(after[1].contains(&(DEFAULT_DURATION, 20_000_000u32.to_be_bytes().to_vec())), "{name}");
            assert!(after[1].contains(&(0xD7, vec![2])) && after[1].contains(&(CODEC, b"A_OPUS".to_vec())));
            // Said already: left as it is.
            let mut again = served.clone();
            say_length(&mut again);
            assert_eq!(again, served);
        }
    }

    #[test]
    fn a_track_is_done_when_the_ones_after_it_run_past_what_was_read() {
        let rip = mkv(&[track("A_OPUS", "Japanese"), track("S_TEXT/ASS", &"a long style ".repeat(50))]);
        let mut head = rip[..200].to_vec();
        say_length(&mut head);
        assert!(head.windows(LENGTH.len()).any(|w| w == LENGTH));
        assert_eq!(head[150..], rip[150..200]);
    }

    #[test]
    fn a_file_that_is_cut_short_or_no_mkv_is_left_as_it_is() {
        let rip = mkv(&[track("A_OPUS", "Japanese")]);
        for length in 0..60 {
            let mut cut = rip[..length].to_vec();
            say_length(&mut cut);
            assert_eq!(cut, rip[..length]);
        }
        let mut other = vec![0; 100];
        say_length(&mut other);
        assert_eq!(other, vec![0; 100]);
    }
}
