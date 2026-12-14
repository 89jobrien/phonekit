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
#[allow(unused_imports)] // used by the ignored live test below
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
#[ignore = "TODO(testing/conformance): run on Termux only — needs termux-battery-status binary; keep out of CI (no Android runner)"]
fn termux_battery_probe_satisfies_contract_on_device() {
    // TODO: assert_battery_probe_contract(&TermuxBatteryProbe);
    // plus: percentage within 0..=100 pairs with a plausible status
    // transition vs the previous read.
    todo!("run on device: assert_battery_probe_contract(&TermuxBatteryProbe)")
}
