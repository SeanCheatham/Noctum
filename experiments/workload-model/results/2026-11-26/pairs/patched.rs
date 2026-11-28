//! The number `equal_pairs` returns is what the tests check.

/// Number of ordered pairs `(i, j)` with `data[i] == data[j]`, including `i == j`.
#[inline(never)]
pub fn equal_pairs(data: &[u8]) -> u64 {
    let mut count = 0u64;
    let mut i = 0;
    while i < data.len() {
        let mut j = 0;
        while j < data.len() {
            if data[i] == data[j] {
                count = count.wrapping_add(1);
            }
            j += 1;
        }
        i += 1;
    }
    count
}

#[cfg(test)]
fn pattern(seed: u8) -> [u8; 64] {
    let mut data = [0u8; 64];
    let mut index = 0;
    while index < data.len() {
        data[index] = seed.wrapping_mul(index as u8).wrapping_add(3);
        index += 1;
    }
    data
}

#[test]
fn encode_batch() {
    let mut total = 0u64;
    for seed in 0..32u8 {
        let data = pattern(seed);
        total = total.wrapping_add(equal_pairs(&data));
    }
    assert_eq!(total, 6400);
}

#[test]
fn tiny_assert() {
    assert_eq!(equal_pairs(b""), 0);
    assert_eq!(equal_pairs(b"a"), 1);
    assert_eq!(equal_pairs(b"aa"), 4);
}

#[cfg(test)]
mod equal_pairs_tests {
    use super::equal_pairs;
    use std::hint::black_box;

    #[test]
    fn empty_input() {
        assert_eq!(black_box(equal_pairs(black_box(b""))), 0);
    }

    #[test]
    fn single_and_repeated_inputs() {
        assert_eq!(black_box(equal_pairs(black_box(b"a"))), 1);
        assert_eq!(black_box(equal_pairs(black_box(b"aa"))), 4);
    }

    #[test]
    fn all_same_large_input() {
        let data = [7u8; 256];
        assert_eq!(black_box(equal_pairs(black_box(&data))), 65536);
    }

    #[test]
    fn all_distinct_input() {
        let data: [u8; 256] = core::array::from_fn(|index| index as u8);
        assert_eq!(black_box(equal_pairs(black_box(&data))), 256);
    }

    #[test]
    fn fixed_performance_workload() {
        let mut total = 0u64;
        for _ in 0..8 {
            let data = [3u8; 128];
            total = total.wrapping_add(black_box(equal_pairs(black_box(&data))));
        }
        assert_eq!(total, 131072);
    }
}
