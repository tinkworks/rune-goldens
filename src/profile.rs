//! Which functions of an app ran: the raw profile LLVM's runtime writes when a program built with `FLAGS` ends.
//!
//! Every function has one counter, a byte that is 0xFF until the function is entered and 0 from then on. The profile
//! names functions by the first 8 bytes of the MD5 of their name; the names are taken from the objects (`crate::code`).

use std::collections::HashSet;

use md5::{Digest, Md5};

/// For rustc. The profile goes to `/dev/null` unless `LLVM_PROFILE_FILE` says otherwise, so that no program built with
/// these leaves files about. The names are not compressed, so that they can be read without zlib.
pub(crate) const FLAGS: [&str; 3] =
    ["-Cprofile-generate=/dev/null", "-Cllvm-args=-pgo-function-entry-coverage", "-Cllvm-args=-enable-name-compression=false"];

/// The largest profile read. A small app with Rune in a debug build has one of 85 MB.
pub(crate) const MAX_BYTES: u64 = 1 << 30;

/// `\xFFlprofr\x81`, of a 64-bit little-endian program.
const MAGIC: u64 = 0xff6c_7072_6f66_7281;
/// Of rustc 1.100 and 1.101 (LLVM 23). The layout changes with the version, so another one is refused.
const VERSION: u64 = 11;
/// One byte for each function, set when it is entered: what `FLAGS` ask for.
const ENTRY_BYTES: u64 = (1 << 60) | (1 << 61);
const HEADER_WORDS: usize = 19;
const RECORD: usize = 72;

/// A function's name in a profile.
pub(crate) fn id(name: &[u8]) -> u64 {
    let digest = Md5::digest(name);
    digest.iter().take(8).rev().fold(0, |id, byte| (id << 8) | u64::from(*byte))
}

fn word(bytes: &[u8], at: usize) -> Option<u64> {
    let bytes = bytes.get(at..at.checked_add(8)?)?;
    Some(u64::from_le_bytes(bytes.try_into().ok()?))
}

/// The functions that ran.
pub(crate) fn ran(bytes: &[u8]) -> Result<HashSet<u64>, String> {
    let short = || "its profile is cut off".to_owned();
    let mut header = [0; HEADER_WORDS];
    for (i, field) in header.iter_mut().enumerate() {
        *field = word(bytes, i * 8).ok_or_else(short)?;
    }
    let [magic, version, ids, records, pad_before, counters, pad_after, bitmap, pad_bitmap, more @ ..] = header;
    if magic != MAGIC {
        return Err("its profile is not one of LLVM's, or of another kind of processor".to_owned());
    }
    if version & 0xffff_ffff != VERSION {
        return Err(format!("its profile has version {}, only {VERSION} (rustc 1.100, 1.101) can be read", version & 0xffff_ffff));
    }
    if version & ENTRY_BYTES != ENTRY_BYTES {
        return Err("its profile doesn't have one byte for each function".to_owned());
    }
    let [uniform, pad_uniform, _, names, delta, ..] = more;
    if [bitmap, pad_bitmap, uniform, pad_uniform] != [0; 4] {
        return Err("its profile has parts that are not known".to_owned());
    }
    let size = |n: u64| usize::try_from(n).map_err(|_| short());
    let table = size(ids)?.checked_add(HEADER_WORDS * 8).ok_or_else(short)?;
    let table_end = size(records)?.checked_mul(RECORD).and_then(|n| n.checked_add(table)).ok_or_else(short)?;
    let first = table_end.checked_add(size(pad_before)?).ok_or_else(short)?;
    let last = first.checked_add(size(counters)?).ok_or_else(short)?;
    // The names come last. They are not needed, but without them the program was stopped while it wrote.
    let end = last.checked_add(size(pad_after)?).and_then(|n| n.checked_add(usize::try_from(names).ok()?)).ok_or_else(short)?;
    let (Some(table), Some(counts), true) = (bytes.get(table..table_end), bytes.get(first..last), end <= bytes.len()) else {
        return Err(short());
    };
    let mut ran = HashSet::new();
    let mut position = 0u64;
    for record in table.as_chunks::<RECORD>().0 {
        let (Some(name), Some(pointer)) = (word(record, 0), word(record, 16)) else { return Err(short()) };
        // `pointer` is the way from this record to its counter, `delta` the way from the first record to the first counter.
        let at = pointer.wrapping_sub(delta).wrapping_add(position);
        let count = usize::try_from(at).ok().and_then(|at| counts.get(at));
        match count {
            Some(0) => drop(ran.insert(name)),
            Some(0xff) => {}
            _ => return Err("its profile names a counter that isn't there".to_owned()),
        }
        position = position.wrapping_add(RECORD as u64);
    }
    Ok(ran)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A profile of functions by name, and whether each ran.
    pub(crate) fn profile(functions: &[(&str, bool)]) -> Vec<u8> {
        let (records, names) = (functions.len() as u64, 5u64);
        let delta = 1000u64;
        let header = [MAGIC, VERSION | ENTRY_BYTES | (1 << 56), 8, records, 0, records, 0, 0, 0, 0, 0, 0, names, delta, 0, 0, 0, 0, 2];
        let mut bytes: Vec<u8> = header.iter().flat_map(|w| w.to_le_bytes()).collect();
        bytes.extend([7; 8]);
        for (i, (name, _)) in functions.iter().enumerate() {
            let mut record = [0; RECORD];
            record[..8].copy_from_slice(&id(name.as_bytes()).to_le_bytes());
            // Its counter is the i-th, and the record is i records after the first.
            record[16..24].copy_from_slice(&(delta + i as u64).wrapping_sub((i * RECORD) as u64).to_le_bytes());
            bytes.extend(record);
        }
        bytes.extend(functions.iter().map(|(_, ran)| if *ran { 0 } else { 0xff }));
        bytes.extend(b"names");
        bytes
    }

    #[test]
    fn reads_which_functions_ran() {
        let bytes = profile(&[("a", true), ("b", false), ("c;d", true)]);
        assert_eq!(ran(&bytes).unwrap(), HashSet::from([id(b"a"), id(b"c;d")]));
        // printf a | md5sum: 0cc175b9c0f1b6a8...
        assert_eq!(id(b"a"), 0xa8b6_f1c0_b975_c10c);
    }

    #[test]
    fn a_profile_cut_off_anywhere_is_refused() {
        let bytes = profile(&[("a", true), ("b", false)]);
        for end in 0..bytes.len() {
            assert!(ran(&bytes[..end]).is_err(), "{end}");
        }
    }

    #[test]
    fn another_version_or_kind_is_refused() {
        let good = profile(&[("a", true)]);
        for (at, value, why) in
            [(0, 0, "not one of LLVM's"), (8, 10, "version 10"), (15, 0, "one byte"), (56, 1, "not known"), (104, 0, "counter")]
        {
            let mut bad = good.clone();
            bad[at] = value;
            let e = ran(&bad).unwrap_err();
            assert!(e.contains(why), "{at}: {e}");
        }
    }
}
