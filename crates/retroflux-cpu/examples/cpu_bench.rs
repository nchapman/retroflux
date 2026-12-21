//! Synthetic CPU workloads. Each SDK benchmark frame is one batch of dependent steps.

use std::hint::black_box;
use std::time::Instant;

use retroflux_cpu::{Word, decoder};

#[decoder(8, specialize)]
fn specialized(acc: u32, op: u8) -> u32 {
    match op {
        Set("00 bit:u3 ...") => acc | (1 << bit),
        Clear("01 bit:u3 ...") => acc & !(1 << bit),
        Rotate("10 count:u3 ...") => acc.rotate_left(count),
        Add("11 imm:s6") => acc.wrapping_add(imm),
    }
}

#[decoder(8)]
fn irregular(acc: u32, op: u8) -> u32 {
    match op {
        Swap(0xcb) => acc.swap_bytes(),
        Negate(0x2f) => !acc,
        Increment("00 reg:u3 100") => acc.wrapping_add(1 << reg),
        Shift("11 count:u3 111") => acc >> count,
        Add("10000 src:u3") => acc.wrapping_add(src),
        Xor("10101 src:u3") => acc ^ src,
        _ => acc.rotate_left(1),
    }
}

#[decoder(16, group = 2)]
fn grouped(acc: u32, op: u16) -> u32 {
    match op {
        Shift("000 count:u5 ........") => acc << count,
        Add("001 ..... imm:u8") => acc.wrapping_add(imm),
        Load("010 . base:u4 offset:u8") => acc ^ (base + offset),
        Store("011 offset:u5 ........") => acc.wrapping_sub(offset << 2),
        Mask("10 bits:u14") => acc & bits,
        Branch("110 .. offset:s11") => acc.wrapping_add(offset << 1),
        Rotate("111 ........ count:u5") => acc.rotate_right(count),
    }
}

#[decoder(32)]
fn sparse(acc: u32, op: u32) -> u32 {
    match op {
        Exchange(".... 000100101111111111110001 reg:u4") => acc ^ reg,
        Multiply(".... 0000000. ........ src:u4 1001 ....") => acc.wrapping_mul(src),
        Add(".... 0010100. ........ rot:u4 imm:u8") => acc.wrapping_add(imm.rotate_right(rot * 2)),
        Transfer(".... 010 . up:bool ... ........ offset:u12") => {
            if up {
                acc.wrapping_add(offset)
            } else {
                acc.wrapping_sub(offset)
            }
        }
        Branch(".... 101 . offset:s24") => acc.wrapping_add(offset << 2),
        _ => acc.rotate_right(1),
    }
}

// Feed the result and carry/borrow into the next step; retain both other flags.
fn arithmetic(acc: u32, op: u16) -> u32 {
    let input = acc & 0x100 != 0;
    let (value, carry, low, overflow) = if op & 0x100 == 0 {
        let s = (acc as u8).add_flags(op as u8, input, 15);
        (s.value, s.carry, s.low_carry, s.overflow)
    } else {
        let d = (acc as u8).sub_flags(op as u8, input, 15);
        (d.value, d.borrow, d.low_borrow, d.overflow)
    };
    u32::from(value) | (u32::from(carry) << 8) | (u32::from(low) << 9) | (u32::from(overflow) << 10)
}

fn main() {
    bench("specialized-byte", |x| x as u8, specialized);
    bench(
        "irregular-byte",
        |x| {
            let hot = [0xcb, 0x2f, 0x04, 0x3c, 0xd7, 0x81, 0x85, 0xae];
            if x >> 30 == 0 {
                x as u8
            } else {
                hot[x as usize & 7]
            }
        },
        irregular,
    );
    bench("grouped-16", |x| x as u16, grouped);
    bench(
        "sparse-32",
        |x| match x >> 29 {
            0 => 0xe12f_ff10 | (x & 15),
            1 => 0xe000_0090 | (x & 0x000f_ff0f),
            2 | 3 => 0xe280_0000 | (x & 0xfffff),
            4 | 5 => 0xe400_0000 | (x & 0x01ff_ffff),
            6 => 0xea00_0000 | (x & 0xffffff),
            _ => x,
        },
        sparse,
    );
    bench("carry-borrow", |x| x as u16, arithmetic);
}

fn bench<T: Copy>(name: &str, encode: impl Fn(u32) -> T, step: impl Fn(u32, T) -> u32) {
    const BATCH: usize = 32_768;
    let mut seed = 0x1234_5678_u32;
    let ops: Vec<_> = (0..8 * BATCH)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            encode(seed)
        })
        .collect();
    let mut acc = 1;
    let mut digest = [0_u64; 4];
    let mut times = [0_u128; 256];
    let batches = ops.as_chunks::<BATCH>().0.iter().cycle();
    for (i, (time, batch)) in times.iter_mut().zip(batches).enumerate() {
        let start = Instant::now();
        let mut trace = 0_u64;
        for &op in black_box(batch) {
            acc = step(acc, op);
            trace = trace.rotate_left(7).wrapping_add(u64::from(acc));
        }
        black_box(trace);
        *time = start.elapsed().as_nanos();
        // Non-cryptographic, order-sensitive fingerprint of batch outputs only.
        let lane = &mut digest[i % 4];
        *lane = lane.rotate_left(13).wrapping_mul(0x100000001b3) ^ trace;
    }
    let digest = digest.map(|v| format!("{v:016x}")).concat();
    let frames = times.len();
    let elapsed: u128 = times.iter().sum();
    let (mut first, mut slowest) = (0, 0);
    for (i, window) in times.windows(60).enumerate() {
        let ns = window.iter().sum();
        if ns > slowest {
            (first, slowest) = (i + 1, ns);
        }
    }
    times.sort_unstable();
    let percentile = |rank: usize| times[(frames * rank).div_ceil(100) - 1];
    println!(
        r#"{{"name":"{name}","frames":{frames},"elapsed_ns":{elapsed},"digest":"{digest}","p50_ns":{},"p95_ns":{},"p99_ns":{},"slowest_start":{first},"slowest_ns":{slowest}}}"#,
        percentile(50),
        percentile(95),
        percentile(99)
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_families_and_holes() {
        assert_eq!(specialized(0, 0x3f), 128);
        assert_eq!(specialized(255, 0x48), 253);
        assert_eq!(specialized(3, 0x90), 12);
        assert_eq!(specialized(1, 0xff), 0);
        assert_eq!(irregular(1, 0xcb), 0x0100_0000);
        assert_eq!(irregular(0, 0x2f), u32::MAX);
        assert_eq!(irregular(1, 0x3c), 129);
        assert_eq!(irregular(16, 0xd7), 4);
        assert_eq!(irregular(8, 0x85), 13);
        assert_eq!(irregular(8, 0xae), 14);
        assert_eq!(irregular(8, 0), 16);
    }

    #[test]
    fn grouped_prefixes_and_signed_branch() {
        assert_eq!(grouped(1, 0x0300), 8);
        assert_eq!(grouped(1, 0x20fe), 255);
        assert_eq!(grouped(8, 0x4302), 13);
        assert_eq!(grouped(12, 0x6200), 4);
        assert_eq!(grouped(31, 0x800f), 15);
        assert_eq!(grouped(10, 0xcffe), 6);
        assert_eq!(grouped(16, 0xe003), 2);
    }

    #[test]
    fn sparse_encodings_and_fallback() {
        assert_eq!(sparse(1, 0xe12f_ff1e), 15);
        assert_eq!(sparse(3, 0xe000_0491), 12);
        assert_eq!(sparse(1, 0xe280_0104), 2);
        assert_eq!(sparse(5, 0xe590_0003), 8);
        assert_eq!(sparse(5, 0xe510_0003), 2);
        assert_eq!(sparse(10, 0xeaff_fffe), 2);
        assert_eq!(sparse(4, 0xe12f_ff0e), 2);
    }

    #[test]
    fn packed_result_carry_half_carry_and_overflow() {
        assert_eq!(arithmetic(0x1ff, 0), 0x300);
        assert_eq!(arithmetic(0x17f, 0), 0x680);
        assert_eq!(arithmetic(0x100, 0x100), 0x3ff);
        assert_eq!(arithmetic(0x180, 0x100), 0x67f);
    }
}
