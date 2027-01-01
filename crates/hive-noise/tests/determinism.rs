//! The same arguments give the same bits everywhere (ADRs 0019 and 0058): this
//! checks the committed hashes of `fingerprint` on native; the gate
//! `worldgen-wasm` checks them in WebAssembly.

mod fingerprint;

use std::fmt::Write as _;

use fingerprint::CASES;

#[test]
fn every_case_has_its_committed_hash() {
    // All the mismatches at once, with the values a deliberate change commits.
    let mut wrong = String::new();
    for case in CASES {
        let found = case.hash();
        if found != case.expected {
            writeln!(
                wrong,
                "{}: {found:#018x}, committed {:#018x}",
                case.name, case.expected
            )
            .expect("writing to a string");
        }
    }
    assert!(
        wrong.is_empty(),
        "the noise changed, and with it every world made of it:\n{wrong}"
    );
}

/// A grid of zeros, or two alike, would pin nothing of its settings.
#[test]
fn every_case_varies_and_no_two_are_alike() {
    for (i, case) in CASES.iter().enumerate() {
        let (low, high) = case
            .values()
            .fold((f64::MAX, f64::MIN), |(low, high), value| {
                (low.min(value), high.max(value))
            });
        assert!(
            high - low > 0.05 && low >= -1.0 && high <= 1.0,
            "{}: {low} to {high}",
            case.name
        );
        for other in &CASES[..i] {
            assert_ne!(
                case.expected, other.expected,
                "{} and {}",
                case.name, other.name
            );
        }
    }
}
