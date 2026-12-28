//! Names of files as bytes. This is UTF-8, except that Windows allows half of a character that needs two units.

use std::cmp::Ordering;
use std::sync::{Mutex, PoisonError};

/// Adds a name to the end of `out`.
pub fn push(units: &[u16], out: &mut Vec<u8>) {
    for unit in char::decode_utf16(units.iter().copied()) {
        match unit {
            Ok(c) => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            Err(half) => {
                let half = half.unpaired_surrogate();
                let six = |shift: u32| 0x80 | (half >> shift & 0x3f) as u8;
                out.extend([0xe0 | (half >> 12) as u8, six(6), six(0)]);
            }
        }
    }
}

/// As Windows wants it. What makes no sense becomes a question mark.
pub fn wide(mut name: &[u8]) -> Vec<u16> {
    let mut units = vec![];
    while !name.is_empty() {
        let valid = std::str::from_utf8(name)
            .unwrap_or_else(|error| std::str::from_utf8(&name[..error.valid_up_to()]).unwrap_or_default());
        units.extend(valid.encode_utf16());
        name = match &name[valid.len()..] {
            [0xed, high @ 0xa0..=0xbf, low @ 0x80..=0xbf, rest @ ..] => {
                units.push(0xd000 | u16::from(high & 0x3f) << 6 | u16::from(low & 0x3f));
                rest
            }
            [_, rest @ ..] => {
                units.push(char::REPLACEMENT_CHARACTER as u16);
                rest
            }
            [] => break,
        };
    }
    units
}

/// The order of names. Upper and lower case are the same.
pub fn compare(a: &[u8], b: &[u8]) -> Ordering {
    a.iter().map(u8::to_ascii_lowercase).cmp(b.iter().map(u8::to_ascii_lowercase))
}

const SHARDS: usize = 64;

/// Every name only once, however many files have it. Several threads can add to it.
pub struct Names {
    shards: Vec<Mutex<Shard>>,
}

#[derive(Default)]
struct Shard {
    bytes: Vec<u8>,
    /// Where each name ends, which is also where the next one begins.
    ends: Vec<u32>,
    /// Numbers of names plus one, 0 for an empty place. Its length is a power of two.
    table: Vec<u32>,
}

impl Default for Names {
    fn default() -> Self {
        Self { shards: (0..SHARDS).map(|_| Mutex::default()).collect() }
    }
}

fn mix(name: &[u8]) -> u64 {
    // FNV-1a, whose lower bits are the better ones
    let hash = name.iter().fold(0xcbf2_9ce4_8422_2325, |hash: u64, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    });
    hash ^ hash >> 32
}

impl Shard {
    fn name(&self, i: usize) -> &[u8] {
        let start = if i == 0 { 0 } else { self.ends[i - 1] as usize };
        &self.bytes[start..self.ends[i] as usize]
    }

    fn place(&self, name: &[u8], hash: u64) -> usize {
        let mask = self.table.len() - 1;
        let mut place = (hash as usize / SHARDS) & mask;
        while self.table[place] != 0 && self.name(self.table[place] as usize - 1) != name {
            place = (place + 1) & mask;
        }
        place
    }

    fn add(&mut self, name: &[u8], hash: u64) -> usize {
        if self.table.len() < (self.ends.len() + 1) * 2 {
            self.table = vec![0; (self.table.len() * 2).max(64)];
            for i in 0..self.ends.len() {
                let place = self.place(self.name(i), mix(self.name(i)));
                self.table[place] = i as u32 + 1;
            }
        }
        let place = self.place(name, hash);
        if self.table[place] == 0 {
            self.bytes.extend_from_slice(name);
            self.ends.push(self.bytes.len() as u32);
            self.table[place] = self.ends.len() as u32;
        }
        self.table[place] as usize - 1
    }
}

impl Names {
    /// Returns its number, the same one for the same name.
    pub fn add(&self, name: &[u8]) -> u32 {
        let hash = mix(name);
        let shard = hash as usize % SHARDS;
        let number = self.shards[shard].lock().unwrap_or_else(PoisonError::into_inner).add(name, hash);
        (number * SHARDS + shard) as u32
    }

    /// All numbers are smaller than this.
    pub fn end(&mut self) -> usize {
        let names = self.shards.iter_mut().map(|shard| shard.get_mut().map_or(0, |shard| shard.ends.len()));
        names.max().unwrap_or(0) * SHARDS
    }

    pub fn get(&mut self, number: u32) -> &[u8] {
        let (i, shard) = (number as usize / SHARDS, number as usize % SHARDS);
        self.shards[shard].get_mut().unwrap_or_else(PoisonError::into_inner).name(i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_windows_allows_survives() {
        let texts = ["a.txt", "订单 🎉.pdf", "", "é"];
        let halves: [&[u16]; 4] = [&[0xd800], &[0x61, 0xdfff, 0x62], &[0xdc00, 0xd800], &[0xd83c, 0xdf89]];
        for units in texts.map(|text| text.encode_utf16().collect()).into_iter().chain(halves.map(Vec::from))
        {
            let mut name = vec![];
            push(&units, &mut name);
            assert_eq!(wide(&name), units);
        }
        let mut name = vec![];
        push(&"订单".encode_utf16().collect::<Vec<_>>(), &mut name);
        assert_eq!(name, "订单".as_bytes());
    }

    #[test]
    fn nonsense_can_be_read_too() {
        for bytes in [&[0xff][..], &[0xed], &[0xed, 0xa0], &[0x61, 0xe4, 0xb8], &[0x80, 0x61]] {
            assert!(wide(bytes).contains(&0xfffd), "{bytes:x?}");
        }
    }

    #[test]
    fn the_same_name_gets_the_same_number() {
        let mut names = Names::default();
        let numbers: Vec<u32> = (0..5_000).map(|i| names.add(format!("name {i}").as_bytes())).collect();
        for (i, number) in numbers.iter().enumerate() {
            assert_eq!(names.add(format!("name {i}").as_bytes()), *number);
            assert_eq!(names.get(*number), format!("name {i}").as_bytes());
        }
        let mut different = numbers.clone();
        different.sort_unstable();
        different.dedup();
        assert_eq!(different.len(), 5_000);
        assert!((*different.last().unwrap() as usize) < names.end());
    }

    #[test]
    fn threads_agree_on_the_numbers() {
        let names = Names::default();
        let add = || (0..2_000).map(|i| names.add(format!("{i}").as_bytes())).collect::<Vec<_>>();
        std::thread::scope(|scope| {
            let threads = [(); 4].map(|()| scope.spawn(add));
            let numbers = threads.map(|thread| thread.join().unwrap());
            assert!(numbers.iter().all(|other| *other == numbers[0]));
        });
    }
}
