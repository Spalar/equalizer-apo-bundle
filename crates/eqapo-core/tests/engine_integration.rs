//! Engine rollback, faults, and exact prior-state comparisons.

use eqapo_core::config::{parse_config, EqConfig};
use eqapo_core::registry::{ApoMode, TroubleshootingFlags};
use eqapo_core::sim::{Fault, Fixture, SimEngine};

fn prior_engine() -> SimEngine {
    let engine = SimEngine::new();
    engine.load_fixture(Fixture::Prior).unwrap();
    engine.seed_config_bytes(
        b"# EqApoModern enabled=true mode=Band15 preset=prior\nPreamp: -4.0 dB\nGraphicEQ: 25.0 0.0; 40.0 0.0; 63.0 0.0; 100.0 0.0; 160.0 0.0; 250.0 0.0; 400.0 0.0; 630.0 0.0; 1000.0 0.0; 1600.0 0.0; 2500.0 0.0; 4000.0 0.0; 6300.0 0.0; 10000.0 0.0; 16000.0 0.0\nInclude: custom.txt\n",
    );
    engine
}

fn comparable(engine: &SimEngine) -> String {
    let snap = engine.snapshot();
    let mut obj = snap.clone();
    if let Some(map) = obj.as_obj_mut() {
        map.remove("trace");
        map.remove("faults");
        map.remove("wizard");
    }
    obj.stringify()
}

#[test]
fn prior_fixture_seeds_clsids_owner_acl_and_config() {
    let engine = prior_engine();
    let snap = engine.snapshot().stringify();
    assert!(snap.contains("{AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA}"));
    assert!(snap.contains("{BBBBBBBB-BBBB-BBBB-BBBB-BBBBBBBBBBBB}"));
    assert!(snap.contains("TrustedInstaller"));
    assert!(snap.contains("admin-write"));
    assert!(snap.contains("Include: custom.txt"));
    let registry = engine.snapshot();
    let ai04 = registry.get("registry").unwrap().get("AI-04").unwrap();
    let values = ai04.get("values").unwrap();
    assert!(values.get("{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},5").unwrap() == &eqapo_core::json::Json::Null
        || values.get("{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},5").is_some());
}

#[test]
fn detach_restores_exact_prior_state() {
    let engine = prior_engine();
    let before = comparable(&engine);
    engine
        .apply(
            "AI-04",
            ApoMode::SfxEfx,
            TroubleshootingFlags::default(),
            true,
        )
        .unwrap();
    engine
        .apply(
            "AI-04",
            ApoMode::SfxEfx,
            TroubleshootingFlags::default(),
            false,
        )
        .unwrap();
    assert_eq!(comparable(&engine), before);
}

#[test]
fn interruption_recovers_journaled_state() {
    let engine = prior_engine();
    let before = comparable(&engine);
    engine.interrupt_apply("AI-04").unwrap();
    engine.recover_journal().unwrap();
    assert_eq!(comparable(&engine), before);
}

#[test]
fn tampered_journal_writes_nothing() {
    let engine = prior_engine();
    engine.interrupt_apply("AI-04").unwrap();
    let after_interrupt = comparable(&engine);
    engine.set_journal_trust("user", "user-write", false);
    let err = engine.recover_journal().unwrap_err();
    assert_eq!(err, eqapo_core::audio_service::AudioError::JournalRejected);
    assert_eq!(comparable(&engine), after_interrupt);
}

#[test]
fn uac_cancel_leaves_state_unchanged() {
    let engine = prior_engine();
    let before = comparable(&engine);
    engine.inject_fault(Fault::UacCancel).unwrap();
    let err = engine
        .apply(
            "AI-04",
            ApoMode::LfxGfx,
            TroubleshootingFlags::default(),
            true,
        )
        .unwrap_err();
    assert_eq!(err, eqapo_core::audio_service::AudioError::UacCancelled);
    assert_eq!(comparable(&engine), before);
}

#[test]
fn service_lock_retries_three_times_then_rolls_back() {
    let engine = prior_engine();
    let before = comparable(&engine);
    engine.inject_fault(Fault::ServiceLock).unwrap();
    let err = engine
        .apply(
            "AI-04",
            ApoMode::SfxMfx,
            TroubleshootingFlags::default(),
            true,
        )
        .unwrap_err();
    assert_eq!(err, eqapo_core::audio_service::AudioError::ServiceLocked);
    assert_eq!(engine.lock_attempts(), 3);
    assert_eq!(comparable(&engine), before);
}

#[test]
fn wizard_cancel_restores_pre_change_state() {
    let engine = prior_engine();
    let before = comparable(&engine);
    engine.wizard_action("start", Some("AI-04")).unwrap();
    engine.wizard_action("cancel", None).unwrap();
    assert_eq!(comparable(&engine), before);
}

#[test]
fn device_loss_restores_and_errors() {
    let engine = prior_engine();
    let before = comparable(&engine);
    engine.inject_fault(Fault::EndpointRemoved).unwrap();
    let err = engine.wizard_action("start", Some("AI-04")).unwrap_err();
    assert_eq!(err, eqapo_core::audio_service::AudioError::EndpointRemoved);
    assert_eq!(comparable(&engine), before);
}

#[test]
fn wizard_exhaustion_restores_state() {
    let engine = prior_engine();
    let before = comparable(&engine);
    engine.wizard_action("start", Some("AI-04")).unwrap();
    engine.wizard_action("report_not_heard", None).unwrap();
    engine.wizard_action("report_not_heard", None).unwrap();
    let last = engine.wizard_action("report_not_heard", None).unwrap();
    assert_eq!(last.get("phase").unwrap().as_str(), Some("failed"));
    assert_eq!(comparable(&engine), before);
}

#[test]
fn all_modes_fail_exhausts_wizard() {
    let engine = prior_engine();
    let before = comparable(&engine);
    engine.inject_fault(Fault::AllModesFail).unwrap();
    engine.wizard_action("start", Some("AI-04")).unwrap();
    engine.wizard_action("confirm_heard", None).unwrap();
    engine.wizard_action("confirm_heard", None).unwrap();
    let last = engine.wizard_action("confirm_heard", None).unwrap();
    assert_eq!(last.get("phase").unwrap().as_str(), Some("failed"));
    assert_eq!(comparable(&engine), before);
}

#[test]
fn write_failure_leaves_old_bytes() {
    let engine = prior_engine();
    let before = engine.config_bytes();
    engine.inject_fault(Fault::WriteFailure).unwrap();
    let mut cfg = EqConfig::flat_15();
    cfg.preamp = 6.0;
    let err = engine.put_eq(cfg).unwrap_err();
    assert_eq!(err, eqapo_core::audio_service::AudioError::WriteFailure);
    assert_eq!(engine.config_bytes(), before);
}

#[test]
fn empty_and_corrupt_config_and_out_of_range_gains() {
    assert_eq!(parse_config(""), EqConfig::flat_15());
    assert_eq!(parse_config("???"), EqConfig::flat_15());
    let cfg = parse_config("Preamp: 99 dB\nGraphicEQ: 1000 45\n");
    assert_eq!(cfg.preamp, 30.0);
    assert_eq!(cfg.bands[0].gain, 30.0);
}

#[test]
fn installer_faults_and_remaining_faults_are_injectable() {
    let engine = SimEngine::new();
    engine.inject_fault(Fault::InstallerPresent).unwrap();
    let status = engine.installer_start().unwrap();
    assert_eq!(status.get("stage").unwrap().as_str(), Some("complete"));
    engine.load_fixture(Fixture::Default).unwrap();
    engine.inject_fault(Fault::InstallerFailure).unwrap();
    let failed = engine.installer_start().unwrap();
    assert_eq!(failed.get("stage").unwrap().as_str(), Some("error"));
}

#[test]
fn mode_switch_restores_unused_original_slots() {
    let engine = SimEngine::new();
    engine
        .apply(
            "AI-04",
            ApoMode::LfxGfx,
            TroubleshootingFlags::default(),
            true,
        )
        .unwrap();
    engine
        .apply(
            "AI-04",
            ApoMode::SfxEfx,
            TroubleshootingFlags::default(),
            true,
        )
        .unwrap();
    let values = engine.snapshot();
    let ai04 = values.get("registry").unwrap().get("AI-04").unwrap();
    let slots = ai04.get("values").unwrap();
    assert_eq!(
        slots
            .get("{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},1")
            .unwrap()
            .as_str(),
        Some("{11111111-1111-1111-1111-111111111111}")
    );
    assert_eq!(
        slots
            .get("{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},2")
            .unwrap()
            .as_str(),
        Some("{22222222-2222-2222-2222-222222222222}")
    );
    engine.wizard_action("start", Some("AI-01")).unwrap();
    engine.wizard_action("report_not_heard", None).unwrap();
    let values = engine.snapshot();
    let ai01 = values.get("registry").unwrap().get("AI-01").unwrap();
    let slots = ai01.get("values").unwrap();
    assert_eq!(
        slots
            .get("{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},1")
            .unwrap()
            .as_str(),
        Some("{11111111-1111-1111-1111-111111111111}")
    );
}

#[test]
fn serialized_config_writes_preserve_unrelated_lines() {
    let engine = prior_engine();
    let mut cfg = parse_config(&String::from_utf8(engine.config_bytes()).unwrap());
    cfg.bands[3].gain = 3.0;
    engine.put_eq(cfg).unwrap();
    let text = String::from_utf8(engine.config_bytes()).unwrap();
    assert!(text.contains("Include: custom.txt"));
    assert!(text.contains("100.0 3.0") || text.contains("100 3"));
}
