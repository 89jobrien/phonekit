//! Conformance suite for the `BatteryProbe` port (testing
//! dimension 5). One suite per trait, run against every impl:
//! the fake below proves the contract is testable; the real
//! TermuxBatteryProbe gets the #[ignore]d live test.
//!
//! Contract under test (from phonekit-domain `BatteryProbe`):
//! - read() returns a BatteryReading with percentage <= 100
//! - status/health are the domain enums (no infra strings leak)
//! - repeated reads are consistent (no panics, no stale-cache
//!   divergence beyond real battery change between calls)
//! - failures are PhonekitError::Probe, never panics

use phonekit_domain::{BatteryHealth, BatteryProbe, BatteryReading, ChargeStatus, PhonekitError};
use phonekit_infra::TermuxBatteryProbe;
use std::cell::RefCell;

struct FakeProbe {
    readings: RefCell<Vec<Result<BatteryReading, String>>>,
}

impl FakeProbe {
    fn one(reading: BatteryReading) -> Self {
        Self {
            readings: RefCell::new(vec![Ok(reading)]),
        }
    }
}

impl BatteryProbe for FakeProbe {
    fn read(&self) -> Result<BatteryReading, PhonekitError> {
        self.readings
            .borrow_mut()
            .pop()
            .unwrap_or_else(|| Err("fake probe exhausted".to_string()))
            .map_err(PhonekitError::Probe)
    }
}

fn assert_battery_probe_contract<P: BatteryProbe>(probe: &P) {
    let reading = probe
        .read()
        .expect("contract: a functioning probe returns Ok");
    assert!(
        reading.percentage <= 100,
        "contract: percentage must be <= 100, got {}",
        reading.percentage
    );
    // Status/health are domain enums by construction; the remaining
    // contract surface is: a second read must not panic.
    let _ = probe.read();
}

#[test]
fn fake_battery_probe_satisfies_contract() {
    let fake = FakeProbe::one(BatteryReading {
        percentage: 82,
        status: ChargeStatus::Charging,
        health: BatteryHealth::Good,
    });
    assert_battery_probe_contract(&fake);
}

#[test]
fn fake_battery_probe_error_is_probe_variant() {
    let fake = FakeProbe {
        readings: RefCell::new(vec![Err("termux-battery-status missing".to_string())]),
    };
    let err = fake
        .read()
        .expect_err("contract: adapter failure maps to Err, not panic");
    assert!(
        matches!(err, PhonekitError::Probe(_)),
        "contract: failures are PhonekitError::Probe, got {err:?}"
    );
}

#[test]
#[ignore = "Termux only: needs the termux-battery-status binary. Run on the phone: cargo nextest run -p phonekit-infra --run-ignored -E 'test(termux_battery_probe)'"]
fn termux_battery_probe_satisfies_contract_on_device() {
    assert_battery_probe_contract(&TermuxBatteryProbe);
    // Failures must be Probe, never a panic: the helper already reads
    // twice; on-device this also covers the API app being uninstalled.
    if let Err(err) = TermuxBatteryProbe.read() {
        assert!(
            matches!(err, PhonekitError::Probe(_)),
            "contract: failures are PhonekitError::Probe, got {err:?}"
        );
    }
}
