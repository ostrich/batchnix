//! Microsoft CRT quicksort ordering for records with equal comparison keys.

use std::cmp::Ordering;

pub(super) fn sort<T>(records: &mut [T], compare: impl Fn(&T, &T) -> Ordering) {
    // The CRT can reorder equal keys. Take the linear shortcut only
    // when every adjacent comparison has the same strict ordering.
    if let [first, second, ..] = records {
        let direction = compare(first, second);
        if !direction.is_eq()
            && records[1..]
                .windows(2)
                .all(|pair| compare(&pair[0], &pair[1]) == direction)
        {
            if direction.is_gt() {
                records.reverse();
            }
            return;
        }
    }
    let depth = 2 * records.len().checked_ilog2().unwrap_or(0);
    quicksort(records, &compare, depth);
}

fn quicksort<T>(records: &mut [T], compare: &impl Fn(&T, &T) -> Ordering, depth: u32) {
    if records.len() <= 8 {
        for last in (1..records.len()).rev() {
            let mut greatest = 0;
            for index in 1..=last {
                if compare(&records[index], &records[greatest]).is_gt() {
                    greatest = index;
                }
            }
            records.swap(greatest, last);
        }
        return;
    }
    if depth == 0 {
        // Keep worst-case running time bounded on adversarial input.
        records.sort_unstable_by(compare);
        return;
    }

    let last = records.len() - 1;
    let mut pivot = records.len() / 2;
    for (left, right) in [(0, pivot), (0, last), (pivot, last)] {
        if compare(&records[left], &records[right]).is_gt() {
            records.swap(left, right);
        }
    }

    // The left scan skips records equal to the pivot. Keep track of the
    // pivot if a swap moves it. At the end, skip the group of equal records
    // between the two halves so we don't sort them again.
    let (mut left, mut right) = (1, last - 1);
    loop {
        while left <= last && !compare(&records[left], &records[pivot]).is_gt() {
            left += 1;
        }
        while right > pivot && compare(&records[right], &records[pivot]).is_gt() {
            right -= 1;
        }
        if left > right {
            break;
        }
        records.swap(left, right);
        if pivot == right {
            pivot = left;
        }
        left += 1;
        right -= 1;
    }
    while right > 0 && compare(&records[right], &records[pivot]).is_eq() {
        right -= 1;
    }
    quicksort(&mut records[..=right], compare, depth - 1);
    quicksort(&mut records[left..], compare, depth - 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monotone_runs_with_ties_keep_crt_order() {
        for reverse in [false, true] {
            for tied_at in 0..16 {
                let mut records: Vec<_> = (0..17)
                    .map(|id| (if id == tied_at + 1 { tied_at } else { id }, id))
                    .collect();
                if reverse {
                    records.reverse();
                }
                let mut expected = records.clone();
                let compare = |a: &(i32, i32), b: &(i32, i32)| a.0.cmp(&b.0);
                quicksort(&mut expected, &compare, 8);
                sort(&mut records, compare);
                assert_eq!(records, expected);
            }
        }
    }
}
