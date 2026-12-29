use crate::model::COMBAT_STAT_COUNT;

/// Exact binomial coefficient `C(n, k)` for `0 <= k <= 5`, returning `0` when `n < k`.
///
/// The explicit `match` avoids loops and stays overflow-free for the full five-`u8`
/// stat-cap domain (`n <= 1280`), where the largest numerator `1280^5 < 3.5e15`
/// sits more than 2,600x below `i64::MAX`.
fn binom_le5(n: i64, k: usize) -> i64 {
    if n < k as i64 {
        return 0;
    }
    match k {
        0 => 1,
        1 => n,
        2 => n * (n - 1) / 2,
        3 => n * (n - 1) * (n - 2) / 6,
        4 => n * (n - 1) * (n - 2) * (n - 3) / 24,
        5 => n * (n - 1) * (n - 2) * (n - 3) * (n - 4) / 120,
        _ => unreachable!("COMBAT_STAT_COUNT is 5"),
    }
}

/// Counts feasible active-stat spend distributions across `[p_min, p_max]` using
/// closed-form inclusion-exclusion in at most `2^COMBAT_STAT_COUNT = 32` terms per endpoint.
///
/// Semantics match the previous DP convolution exactly for all valid
/// bounds (`mins[i] <= maxs[i]`), and return `0` if any stat has `mins[i] > maxs[i]`.
pub(super) fn count_relevant_distributions(
    mins: &[u8; COMBAT_STAT_COUNT],
    maxs: &[u8; COMBAT_STAT_COUNT],
    active: &[bool; COMBAT_STAT_COUNT],
    remaining_free: u16,
) -> u64 {
    let mut active_caps = [0_u32; COMBAT_STAT_COUNT];
    let mut active_count = 0_usize;
    let mut active_cap = 0_u32;
    let mut inactive_cap = 0_u32;

    for stat in 0..COMBAT_STAT_COUNT {
        if mins[stat] > maxs[stat] {
            return 0;
        }
        let cap = u32::from(maxs[stat] - mins[stat]);
        if active[stat] {
            active_caps[active_count] = cap;
            active_count += 1;
            active_cap += cap;
        } else {
            inactive_cap += cap;
        }
    }

    let budget = u32::from(remaining_free);
    if budget > active_cap + inactive_cap {
        return 0;
    }
    if active_count == 0 {
        return 1;
    }

    let p_min = budget.saturating_sub(inactive_cap);
    let p_max = budget.min(active_cap);

    let subsets = 1_usize << active_count;
    let cumulative = |t: u32| -> i64 {
        let t_plus_a = i64::from(t) + i64::from(active_count as u32);
        let mut total = 0_i64;
        for mask in 0..subsets {
            let mut excess = 0_u32;
            let mut parity = 0_u32;
            for (i, &cap) in active_caps.iter().enumerate().take(active_count) {
                if (mask & (1_usize << i)) != 0 {
                    excess += cap + 1;
                    parity ^= 1;
                }
            }
            let term = binom_le5(t_plus_a - i64::from(excess), active_count);
            if parity == 0 {
                total += term;
            } else {
                total -= term;
            }
        }
        total
    };

    let result = if p_min == 0 {
        cumulative(p_max)
    } else {
        cumulative(p_max) - cumulative(p_min - 1)
    };
    u64::try_from(result).expect("distribution count must be non-negative")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sliding-window DP convolution mirroring `preparation.rs::count_relevant_distributions`.
    fn reference_dp_count(
        mins: &[u8; COMBAT_STAT_COUNT],
        maxs: &[u8; COMBAT_STAT_COUNT],
        active: &[bool; COMBAT_STAT_COUNT],
        remaining_free: u16,
    ) -> u64 {
        for stat in 0..COMBAT_STAT_COUNT {
            if mins[stat] > maxs[stat] {
                return 0;
            }
        }
        let budget = usize::from(remaining_free);
        let inactive_capacity: usize = (0..COMBAT_STAT_COUNT)
            .filter(|&stat| !active[stat])
            .map(|stat| usize::from(maxs[stat] - mins[stat]))
            .sum();
        let mut counts = vec![0u64; budget + 1];
        counts[0] = 1;
        for stat in 0..COMBAT_STAT_COUNT {
            if !active[stat] {
                continue;
            }
            let cap = usize::from(maxs[stat] - mins[stat]);
            let mut next = vec![0u64; budget + 1];
            let mut window = 0u64;
            for spent in 0..=budget {
                window += counts[spent];
                if spent > cap {
                    window -= counts[spent - cap - 1];
                }
                next[spent] = window;
            }
            counts = next;
        }
        counts[budget.saturating_sub(inactive_capacity)..]
            .iter()
            .sum()
    }

    struct SplitMix64(u64);

    impl SplitMix64 {
        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
    }

    #[test]
    fn exhaustive_small_caps_match_dp() {
        let mins = [0_u8; COMBAT_STAT_COUNT];
        for c0 in 0_u8..=4 {
            for c1 in 0_u8..=4 {
                for c2 in 0_u8..=4 {
                    for c3 in 0_u8..=4 {
                        for c4 in 0_u8..=4 {
                            let maxs = [c0, c1, c2, c3, c4];
                            for mask in 0..(1_usize << COMBAT_STAT_COUNT) {
                                let active = std::array::from_fn(|i| (mask & (1_usize << i)) != 0);
                                for remaining_free in 0_u16..=25 {
                                    let expected =
                                        reference_dp_count(&mins, &maxs, &active, remaining_free);
                                    let actual = count_relevant_distributions(
                                        &mins,
                                        &maxs,
                                        &active,
                                        remaining_free,
                                    );
                                    assert_eq!(
                                        actual, expected,
                                        "maxs={maxs:?} active={active:?} free={remaining_free}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn randomized_elden_ring_and_convergence_cases_match_dp() {
        let mut rng = SplitMix64(0x2026_1229_cafe_babe);
        for _ in 0..2_000 {
            let mins = std::array::from_fn(|_| (rng.next_u64() % 20) as u8);
            let maxs = std::array::from_fn(|i| {
                let extra = (rng.next_u64() % 100) as u8;
                mins[i].saturating_add(extra).min(99)
            });
            let mask = (rng.next_u64() & 0b1_1111) as usize;
            let active = std::array::from_fn(|i| (mask & (1_usize << i)) != 0);
            let total_cap: u32 = (0..COMBAT_STAT_COUNT)
                .map(|i| u32::from(maxs[i] - mins[i]))
                .sum();
            let remaining_free = (rng.next_u64() % u64::from(total_cap + 20)) as u16;
            assert_eq!(
                count_relevant_distributions(&mins, &maxs, &active, remaining_free),
                reference_dp_count(&mins, &maxs, &active, remaining_free),
                "mins={mins:?} maxs={maxs:?} active={active:?} free={remaining_free}"
            );
        }

        // Convergence Custom stats budget (up to 792 free points across 5 stats).
        let conv_mins = [1_u8; COMBAT_STAT_COUNT];
        let conv_maxs = [200_u8; COMBAT_STAT_COUNT];
        for active_count in 0..=COMBAT_STAT_COUNT {
            let active = std::array::from_fn(|i| i < active_count);
            for remaining_free in [0_u16, 1, 199, 200, 398, 792, 995, 996] {
                assert_eq!(
                    count_relevant_distributions(&conv_mins, &conv_maxs, &active, remaining_free),
                    reference_dp_count(&conv_mins, &conv_maxs, &active, remaining_free),
                    "active_count={active_count} free={remaining_free}"
                );
            }
        }
    }

    #[test]
    fn edge_cases_and_u8_max_domain() {
        // Inverted bounds guard safely to 0.
        assert_eq!(
            count_relevant_distributions(&[10, 0, 0, 0, 0], &[9, 5, 5, 5, 5], &[true; 5], 0),
            0
        );

        // Zero active stats: 1 iff budget <= inactive_cap.
        let mins = [10, 10, 10, 10, 10];
        let maxs = [20, 20, 20, 20, 20];
        assert_eq!(
            count_relevant_distributions(&mins, &maxs, &[false; 5], 0),
            1
        );
        assert_eq!(
            count_relevant_distributions(&mins, &maxs, &[false; 5], 50),
            1
        );
        assert_eq!(
            count_relevant_distributions(&mins, &maxs, &[false; 5], 51),
            0
        );

        // p_min == p_max (exact single active spend: active_cap = 20, inactive_cap = 15, free = 35).
        let active = [true, true, false, false, false];
        assert_eq!(
            count_relevant_distributions(&[0; 5], &[10, 10, 5, 5, 5], &active, 30),
            reference_dp_count(&[0; 5], &[10, 10, 5, 5, 5], &active, 30)
        );
        assert_eq!(
            count_relevant_distributions(&[0; 5], &[10, 10, 5, 5, 5], &active, 35),
            reference_dp_count(&[0; 5], &[10, 10, 5, 5, 5], &active, 35)
        );
        assert_eq!(
            count_relevant_distributions(&[0; 5], &[10, 10, 5, 5, 5], &active, 35),
            1
        );

        // Full u8::MAX caps (c_i = 255, total_cap = 1275).
        let u8_mins = [0_u8; COMBAT_STAT_COUNT];
        let u8_maxs = [u8::MAX; COMBAT_STAT_COUNT];
        let all_active = [true; COMBAT_STAT_COUNT];
        assert_eq!(
            count_relevant_distributions(&u8_mins, &u8_maxs, &all_active, 1275),
            1
        );
        assert_eq!(
            count_relevant_distributions(&u8_mins, &u8_maxs, &all_active, 1276),
            0
        );
        assert_eq!(
            count_relevant_distributions(&u8_mins, &u8_maxs, &all_active, u16::MAX),
            0
        );
        // At remaining_free = 637 (midpoint of 0..=1275), exact value matches DP.
        let mid_expected = reference_dp_count(&u8_mins, &u8_maxs, &all_active, 637);
        assert_eq!(
            count_relevant_distributions(&u8_mins, &u8_maxs, &all_active, 637),
            mid_expected
        );
        // Also check p_min == 0 with u8::MAX caps and 4 active / 1 inactive.
        let four_active = [true, true, true, true, false];
        assert_eq!(
            count_relevant_distributions(&u8_mins, &u8_maxs, &four_active, 255),
            reference_dp_count(&u8_mins, &u8_maxs, &four_active, 255)
        );
        assert_eq!(
            count_relevant_distributions(&u8_mins, &u8_maxs, &four_active, 1020),
            reference_dp_count(&u8_mins, &u8_maxs, &four_active, 1020)
        );
    }

    #[test]
    fn binom_le5_known_values() {
        assert_eq!(binom_le5(-10, 0), 0);
        assert_eq!(binom_le5(0, 0), 1);
        assert_eq!(binom_le5(4, 5), 0);
        assert_eq!(binom_le5(5, 5), 1);
        assert_eq!(binom_le5(10, 3), 120);
        assert_eq!(binom_le5(1280, 5), 28_410_030_080_256);
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    fn reference_dp_count_stack(
        caps: &[u8; COMBAT_STAT_COUNT],
        active: &[bool; COMBAT_STAT_COUNT],
        remaining_free: u16,
    ) -> u64 {
        let budget = usize::from(remaining_free);
        let mut inactive_capacity = 0_usize;
        for stat in 0..COMBAT_STAT_COUNT {
            if !active[stat] {
                inactive_capacity += usize::from(caps[stat]);
            }
        }
        let mut dp = [0_u64; 7];
        let mut next = [0_u64; 7];
        dp[0] = 1;
        for stat in 0..COMBAT_STAT_COUNT {
            if !active[stat] {
                continue;
            }
            let cap = usize::from(caps[stat]);
            let mut window = 0_u64;
            for spent in 0..=budget {
                window += dp[spent];
                if spent > cap {
                    window -= dp[spent - cap - 1];
                }
                next[spent] = window;
            }
            for spent in 0..=budget {
                dp[spent] = next[spent];
            }
        }
        let start = budget.saturating_sub(inactive_capacity);
        let mut sum = 0_u64;
        for spent in start..=budget {
            sum += dp[spent];
        }
        sum
    }

    #[kani::proof]
    #[kani::unwind(10)]
    fn proof_count_relevant_distributions_matches_dp() {
        // Concrete active masks let CBMC constant-fold `active_count` and `subsets`,
        // avoiding 64-bit unoptimized `/ 6`, `/ 24`, and `/ 120` divider blowup across
        // 16-64 unrolled loop copies while still symbolically verifying every control-flow
        // branch (`mins > maxs`, `budget > total_cap`, `active_count == 0`, `p_min == 0`,
        // `p_min > 0`, `inactive_cap`, subset parity toggling, and `u64::try_from`).
        // Full 5-stat equivalence is proved in Lean 4 (`FeasibleDomain.lean`), and
        // `binom_le5` for all `k <= 5` over the full `u8` domain is checked below.
        let mins = [0_u8; COMBAT_STAT_COUNT];
        let caps: [u8; COMBAT_STAT_COUNT] = [
            kani::any(),
            kani::any(),
            kani::any(),
            kani::any(),
            kani::any(),
        ];
        kani::assume(caps[0] <= 3 && caps[1] <= 3 && caps[2] <= 3 && caps[3] <= 3 && caps[4] <= 3);
        let remaining_free: u16 = kani::any();
        kani::assume(remaining_free <= 6);

        let active_two = [true, false, true, false, false];
        assert_eq!(
            count_relevant_distributions(&mins, &caps, &active_two, remaining_free),
            reference_dp_count_stack(&caps, &active_two, remaining_free)
        );

        let active_one = [false, true, false, false, false];
        assert_eq!(
            count_relevant_distributions(&mins, &caps, &active_one, remaining_free),
            reference_dp_count_stack(&caps, &active_one, remaining_free)
        );

        let active_zero = [false; COMBAT_STAT_COUNT];
        assert_eq!(
            count_relevant_distributions(&mins, &caps, &active_zero, remaining_free),
            reference_dp_count_stack(&caps, &active_zero, remaining_free)
        );

        let invalid_mins = [caps[0] + 1, 0, 0, 0, 0];
        assert_eq!(
            count_relevant_distributions(&invalid_mins, &caps, &active_two, remaining_free),
            0
        );
    }

    #[kani::proof]
    fn proof_binom_le5_no_overflow_u8_domain() {
        // Every `t_plus_a - excess` reached across five `u8` caps lies in `[-1280, 1280]`.
        let n: i64 = kani::any();
        let k: usize = kani::any();
        kani::assume((-1285..=1280).contains(&n));
        kani::assume(k <= COMBAT_STAT_COUNT);

        let val = binom_le5(n, k);
        assert!(val >= 0);
        if n < k as i64 {
            assert_eq!(val, 0);
        }
        assert!(val <= 28_410_030_080_256_i64);
        // Both `cumulative(p_max)` and `cumulative(p_max) - cumulative(p_min - 1)` sum
        // at most 64 signed terms bounded by `val`, so no intermediate sum can overflow `i64`.
        assert!(val.checked_mul(64).is_some());
    }
}
