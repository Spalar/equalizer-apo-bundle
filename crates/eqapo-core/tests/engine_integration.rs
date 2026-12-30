//! Engine rollback, faults, and exact prior-state comparisons.

use eqapo_core::config::{parse_config, Band, BandMode, EqConfig};
use eqapo_core::registry::{ApoMode, TroubleshootingFlags};
use eqapo_core::sim::{Fault, Fixture, SimEngine};

fn prior_engine() -> SimEngine {
    let engine = SimEngine::new();
    engine.load_fixture(Fixture::Prior).unwrap();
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
    let snap = engine.snapshot();
    let text = snap.stringify();
    assert!(text.contains("Preamp: -4.0 dB"));
    assert!(text.contains("Include: custom.txt"));
    let ai04 = snap.get("registry").unwrap().get("AI-04").unwrap();
    assert_eq!(ai04.get("owner").unwrap().as_str(), Some("TrustedInstaller"));
    assert_eq!(ai04.get("acl").unwrap().as_str(), Some("admin-write"));
    let values = ai04.get("values").unwrap();
    assert_eq!(
        values.get("{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},1").unwrap().as_str(),
        Some("{AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA}")
    );
    assert_eq!(
        values.get("{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},2").unwrap().as_str(),
        Some("{BBBBBBBB-BBBB-BBBB-BBBB-BBBBBBBBBBBB}")
    );
    assert_eq!(
        values.get("{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},5").unwrap(),
        &eqapo_core::json::Json::Null
    );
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
fn wizard_rejects_duplicate_starts_and_restores_original_state() {
    let engine = prior_engine();
    let before = comparable(&engine);
    engine.wizard_action("start", Some("AI-04")).unwrap();
    engine.put_tray(Some(true), None).unwrap();
    let active = engine.snapshot();
    let devices = engine.devices();
    let devices = devices.get("devices").unwrap().as_arr().unwrap();
    for (id, attached) in [("AI-04", true), ("AI-01", false)] {
        let device = devices.iter().find(|d| d.get("id").unwrap().as_str() == Some(id)).unwrap();
        assert_eq!(device.get("attached").unwrap().as_bool(), Some(attached));
    }
    for id in ["AI-01", "AI-04"] {
        let err = engine.wizard_action("start", Some(id)).unwrap_err();
        assert!(err.message().contains("already active"));
        assert_eq!(engine.snapshot(), active);
    }
    engine.wizard_action("cancel", None).unwrap();
    assert_eq!(comparable(&engine), before);
    engine.wizard_action("start", Some("AI-01")).unwrap();
    engine.wizard_action("confirm_heard", None).unwrap();
    engine.wizard_action("start", Some("AI-04")).unwrap();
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
    engine.wizard_action("start", Some("AI-04")).unwrap();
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

fn wizard_phase(engine: &SimEngine) -> Option<String> {
    engine
        .snapshot()
        .get("wizard")
        .and_then(|w| w.get("phase"))
        .and_then(|p| p.as_str())
        .map(str::to_string)
}

fn tray_bypass(engine: &SimEngine) -> bool {
    engine
        .get_tray()
        .get("bypass")
        .and_then(|v| v.as_bool())
        .unwrap()
}

fn eq_enabled(engine: &SimEngine) -> bool {
    engine
        .get_eq()
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap()
}

fn assert_pre_wizard_restored(engine: &SimEngine, before: &str, config: &[u8]) {
    assert_eq!(comparable(engine), before);
    assert_eq!(engine.config_bytes(), config);
    let snap = engine.snapshot();
    assert_eq!(
        snap.get("services")
            .unwrap()
            .get("Audiosrv")
            .unwrap()
            .as_bool(),
        Some(true)
    );
    assert_eq!(tray_bypass(engine), !eq_enabled(engine));
    assert_eq!(wizard_phase(engine).as_deref(), Some("failed"));
    assert!(!matches!(
        wizard_phase(engine).as_deref(),
        Some("bypass") | Some("eq")
    ));
}

fn wizard_fault_on_start(fault: Fault, expected: eqapo_core::audio_service::AudioError) {
    let engine = prior_engine();
    let before = comparable(&engine);
    let config = engine.config_bytes();
    engine.inject_fault(fault).unwrap();
    let err = engine.wizard_action("start", Some("AI-04")).unwrap_err();
    assert_eq!(err, expected);
    if fault == Fault::ServiceLock {
        assert_eq!(engine.lock_attempts(), 3);
    }
    assert_pre_wizard_restored(&engine, &before, &config);
}

fn wizard_fault_on_mode_advance(fault: Fault, expected: eqapo_core::audio_service::AudioError) {
    let engine = prior_engine();
    let before = comparable(&engine);
    let config = engine.config_bytes();
    engine.wizard_action("start", Some("AI-04")).unwrap();
    engine.inject_fault(fault).unwrap();
    let err = engine.wizard_action("report_not_heard", None).unwrap_err();
    assert_eq!(err, expected);
    if fault == Fault::ServiceLock {
        assert_eq!(engine.lock_attempts(), 3);
    }
    assert_pre_wizard_restored(&engine, &before, &config);
}

#[test]
fn wizard_uac_cancel_on_start_restores_and_marks_failed() {
    wizard_fault_on_start(
        Fault::UacCancel,
        eqapo_core::audio_service::AudioError::UacCancelled,
    );
}

#[test]
fn wizard_service_lock_on_start_restores_and_marks_failed() {
    wizard_fault_on_start(
        Fault::ServiceLock,
        eqapo_core::audio_service::AudioError::ServiceLocked,
    );
}

#[test]
fn wizard_write_failure_on_start_restores_and_marks_failed() {
    wizard_fault_on_start(
        Fault::WriteFailure,
        eqapo_core::audio_service::AudioError::WriteFailure,
    );
}

#[test]
fn wizard_uac_cancel_on_mode_advance_restores_and_marks_failed() {
    wizard_fault_on_mode_advance(
        Fault::UacCancel,
        eqapo_core::audio_service::AudioError::UacCancelled,
    );
}

#[test]
fn wizard_service_lock_on_mode_advance_restores_and_marks_failed() {
    wizard_fault_on_mode_advance(
        Fault::ServiceLock,
        eqapo_core::audio_service::AudioError::ServiceLocked,
    );
}

#[test]
fn wizard_write_failure_on_mode_advance_restores_and_marks_failed() {
    wizard_fault_on_mode_advance(
        Fault::WriteFailure,
        eqapo_core::audio_service::AudioError::WriteFailure,
    );
}

fn bypass_during_wizard(engine: &SimEngine) {
    engine.wizard_action("start", Some("AI-04")).unwrap();
    engine.put_tray(Some(true), None).unwrap();
    assert!(tray_bypass(engine));
    assert!(!eq_enabled(engine));
}

#[test]
fn wizard_cancel_after_tray_bypass_restores_tray_and_eq() {
    let engine = prior_engine();
    bypass_during_wizard(&engine);
    engine.wizard_action("cancel", None).unwrap();
    assert!(!tray_bypass(&engine));
    assert!(eq_enabled(&engine));
    assert_eq!(tray_bypass(&engine), !eq_enabled(&engine));
}

#[test]
fn wizard_fault_after_tray_bypass_restores_tray_and_eq() {
    let engine = prior_engine();
    bypass_during_wizard(&engine);
    engine.inject_fault(Fault::WriteFailure).unwrap();
    let err = engine.wizard_action("report_not_heard", None).unwrap_err();
    assert_eq!(err, eqapo_core::audio_service::AudioError::WriteFailure);
    assert!(!tray_bypass(&engine));
    assert!(eq_enabled(&engine));
    assert_eq!(wizard_phase(&engine).as_deref(), Some("failed"));
    assert_eq!(tray_bypass(&engine), !eq_enabled(&engine));
}

#[test]
fn wizard_cancel_restores_pre_wizard_tray_bypass() {
    let engine = prior_engine();
    engine.put_tray(Some(true), None).unwrap();
    assert!(tray_bypass(&engine));
    assert!(!eq_enabled(&engine));
    engine.wizard_action("start", Some("AI-04")).unwrap();
    engine.put_tray(Some(false), None).unwrap();
    assert!(!tray_bypass(&engine));
    engine.wizard_action("cancel", None).unwrap();
    assert!(tray_bypass(&engine));
    assert!(!eq_enabled(&engine));
    assert_eq!(tray_bypass(&engine), !eq_enabled(&engine));
}

#[test]
fn put_tray_bypass_success_syncs_eq_and_config() {
    let engine = prior_engine();
    let before = engine.config_bytes();
    engine.put_tray(Some(true), None).unwrap();
    assert!(tray_bypass(&engine));
    assert!(!eq_enabled(&engine));
    assert_ne!(engine.config_bytes(), before);
    let parsed = parse_config(&String::from_utf8(engine.config_bytes()).unwrap());
    assert!(!parsed.enabled);
}

#[test]
fn put_tray_write_failure_leaves_tray_eq_and_config_unchanged() {
    let engine = prior_engine();
    let before_config = engine.config_bytes();
    let before_bypass = tray_bypass(&engine);
    let before_enabled = eq_enabled(&engine);
    engine.inject_fault(Fault::WriteFailure).unwrap();
    let err = engine.put_tray(Some(true), None).unwrap_err();
    assert_eq!(err, eqapo_core::audio_service::AudioError::WriteFailure);
    assert_eq!(tray_bypass(&engine), before_bypass);
    assert_eq!(eq_enabled(&engine), before_enabled);
    assert_eq!(engine.config_bytes(), before_config);
    assert_eq!(tray_bypass(&engine), !eq_enabled(&engine));
}

#[test]
fn put_tray_write_failure_leaves_launch_at_startup_unchanged() {
    let engine = prior_engine();
    let before_launch = engine
        .get_tray()
        .get("launch_at_startup")
        .and_then(|v| v.as_bool())
        .unwrap();
    engine.inject_fault(Fault::WriteFailure).unwrap();
    let err = engine.put_tray(Some(true), Some(true)).unwrap_err();
    assert_eq!(err, eqapo_core::audio_service::AudioError::WriteFailure);
    assert!(!tray_bypass(&engine));
    assert!(eq_enabled(&engine));
    assert_eq!(
        engine
            .get_tray()
            .get("launch_at_startup")
            .and_then(|v| v.as_bool()),
        Some(before_launch)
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

#[test]
fn wizard_start_faults_fail_cleanly_and_restore_state() {
    for (fault, expected) in [
        (Fault::UacCancel, eqapo_core::audio_service::AudioError::UacCancelled),
        (Fault::ServiceLock, eqapo_core::audio_service::AudioError::ServiceLocked),
        (Fault::WriteFailure, eqapo_core::audio_service::AudioError::WriteFailure),
        (Fault::EndpointRemoved, eqapo_core::audio_service::AudioError::EndpointRemoved),
    ] {
        let engine = prior_engine();
        let before = comparable(&engine);
        engine.inject_fault(fault).unwrap();
        let err = engine.wizard_action("start", Some("AI-04")).unwrap_err();
        assert_eq!(err, expected, "start fault {fault:?}");
        let snap = engine.snapshot();
        let wizard = snap.get("wizard").unwrap();
        assert_eq!(wizard.get("phase").unwrap().as_str(), Some("failed"), "start fault {fault:?}");
        assert!(wizard.get("error").unwrap().as_str().is_some(), "start fault {fault:?}");
        assert_eq!(comparable(&engine), before, "start fault {fault:?}");
        assert!(engine.wizard_action("confirm_heard", None).is_err());
        assert!(engine.wizard_action("cancel", None).is_err());
    }
}

#[test]
fn wizard_advance_faults_rollback_pre_wizard_and_mark_failed() {
    for (fault, expected) in [
        (Fault::UacCancel, eqapo_core::audio_service::AudioError::UacCancelled),
        (Fault::ServiceLock, eqapo_core::audio_service::AudioError::ServiceLocked),
        (Fault::WriteFailure, eqapo_core::audio_service::AudioError::WriteFailure),
        (Fault::EndpointRemoved, eqapo_core::audio_service::AudioError::EndpointRemoved),
    ] {
        let engine = prior_engine();
        let before = comparable(&engine);
        engine.wizard_action("start", Some("AI-04")).unwrap();
        engine.inject_fault(fault).unwrap();
        let err = engine.wizard_action("report_not_heard", None).unwrap_err();
        assert_eq!(err, expected, "advance fault {fault:?}");
        let snap = engine.snapshot();
        let wizard = snap.get("wizard").unwrap();
        assert_eq!(wizard.get("phase").unwrap().as_str(), Some("failed"), "advance fault {fault:?}");
        assert!(wizard.get("error").unwrap().as_str().is_some(), "advance fault {fault:?}");
        assert_eq!(comparable(&engine), before, "advance fault {fault:?}");
        assert!(engine.wizard_action("confirm_heard", None).is_err());
        assert!(engine.wizard_action("cancel", None).is_err());
    }
}

#[test]
fn wizard_trial_id_survives_fixture_reset() {
    let engine = prior_engine();
    let first = engine.wizard_action("start", Some("AI-04")).unwrap();
    let first_id = first.get("trial_id").unwrap().as_f64().unwrap();
    engine.load_fixture(Fixture::Default).unwrap();
    let second = engine.wizard_action("start", Some("AI-04")).unwrap();
    let second_id = second.get("trial_id").unwrap().as_f64().unwrap();
    assert_ne!(first_id, second_id);
    assert_eq!(second.get("phase").unwrap().as_str(), Some("eq"));
}

#[test]
fn tray_bypass_write_failure_keeps_tray_and_eq_in_sync() {
    let engine = prior_engine();
    let before_bytes = engine.config_bytes();
    let before_tray = engine.get_tray();
    let before_eq = engine.get_eq();
    engine.inject_fault(Fault::WriteFailure).unwrap();

    let err = engine.put_tray(Some(true), Some(true)).unwrap_err();
    assert_eq!(err, eqapo_core::audio_service::AudioError::WriteFailure);
    assert_eq!(engine.config_bytes(), before_bytes);
    assert_eq!(engine.get_tray(), before_tray);
    assert_eq!(engine.get_eq(), before_eq);
}

#[test]
fn wizard_rejects_invalid_and_capture_ids_without_corrupting_active_trial() {
    let engine = prior_engine();
    let idle = engine.snapshot();
    let oversized = "d".repeat(257);

    assert_eq!(
        engine.wizard_action("start", None).unwrap_err(),
        eqapo_core::audio_service::AudioError::DeviceNotFound
    );
    assert_eq!(
        engine.wizard_action("start", Some("")).unwrap_err(),
        eqapo_core::audio_service::AudioError::DeviceNotFound
    );
    assert_eq!(
        engine.wizard_action("start", Some("NOPE")).unwrap_err(),
        eqapo_core::audio_service::AudioError::DeviceNotFound
    );
    assert!(engine
        .wizard_action("start", Some(&oversized))
        .unwrap_err()
        .message()
        .contains("too long"));
    assert!(engine
        .wizard_action("start", Some("MIC-01"))
        .unwrap_err()
        .message()
        .contains("playback device"));
    assert_eq!(engine.snapshot(), idle);

    engine.wizard_action("start", Some("AI-04")).unwrap();
    let active = engine.snapshot();

    assert_eq!(
        engine.wizard_action("start", None).unwrap_err(),
        eqapo_core::audio_service::AudioError::DeviceNotFound
    );
    assert_eq!(
        engine.wizard_action("start", Some("")).unwrap_err(),
        eqapo_core::audio_service::AudioError::DeviceNotFound
    );
    assert_eq!(
        engine.wizard_action("start", Some("NOPE")).unwrap_err(),
        eqapo_core::audio_service::AudioError::DeviceNotFound
    );
    assert!(engine
        .wizard_action("start", Some(&oversized))
        .unwrap_err()
        .message()
        .contains("too long"));
    assert!(engine
        .wizard_action("start", Some("MIC-01"))
        .unwrap_err()
        .message()
        .contains("playback device"));
    assert_eq!(engine.snapshot(), active);

    engine.wizard_action("report_not_heard", None).unwrap();
    let saved = engine.wizard_action("confirm_heard", None).unwrap();
    assert_eq!(saved.get("phase").unwrap().as_str(), Some("saved"));
    assert_eq!(saved.get("mode").unwrap().as_str(), Some("SfxEfx"));
}

#[test]
fn wizard_cancel_and_exhaustion_remove_stale_pre_attach_config() {
    // 1) Wizard cancel on unattached device must not leave stale pre-attach-<id>.cfg on disk.
    let engine = prior_engine();
    engine.wizard_action("start", Some("AI-04")).unwrap();
    engine.wizard_action("cancel", None).unwrap();

    let mut edited = EqConfig::flat_15();
    edited.preamp = 5.0;
    engine.put_eq(edited).unwrap();
    let edited_bytes = engine.config_bytes();
    let edited_text = String::from_utf8(edited_bytes.clone()).unwrap();
    assert!(edited_text.contains("Preamp: 5.0 dB"));
    assert!(edited_text.contains("Include: custom.txt"));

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
            ApoMode::LfxGfx,
            TroubleshootingFlags::default(),
            false,
        )
        .unwrap();
    assert_eq!(engine.config_bytes(), edited_bytes);

    // 2) Wizard exhaustion on unattached device must also remove stale pre-attach-<id>.cfg.
    engine.wizard_action("start", Some("AI-04")).unwrap();
    engine.wizard_action("report_not_heard", None).unwrap();
    engine.wizard_action("report_not_heard", None).unwrap();
    engine.wizard_action("report_not_heard", None).unwrap();

    let mut edited2 = EqConfig::flat_15();
    edited2.preamp = 6.0;
    engine.put_eq(edited2).unwrap();
    let edited2_bytes = engine.config_bytes();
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
    assert_eq!(engine.config_bytes(), edited2_bytes);

    // 3) Already-attached device keeps its original pre-attach snapshot across wizard cancel.
    let engine = prior_engine();
    let original_bytes = engine.config_bytes();
    engine
        .apply(
            "AI-04",
            ApoMode::LfxGfx,
            TroubleshootingFlags::default(),
            true,
        )
        .unwrap();
    let mut mid = EqConfig::flat_15();
    mid.preamp = 2.0;
    engine.put_eq(mid).unwrap();
    engine.wizard_action("start", Some("AI-04")).unwrap();
    engine.wizard_action("cancel", None).unwrap();
    assert!(String::from_utf8(engine.config_bytes())
        .unwrap()
        .contains("Preamp: 2.0 dB"));
    engine
        .apply(
            "AI-04",
            ApoMode::LfxGfx,
            TroubleshootingFlags::default(),
            false,
        )
        .unwrap();
    assert_eq!(engine.config_bytes(), original_bytes);
}

#[test]
fn tray_bypass_restores_reloaded_curve_on_repeated_toggles() {
    for mode in [BandMode::Band15, BandMode::Band31, BandMode::Variable] {
        let engine = prior_engine();
        let mut cfg = EqConfig {
            mode,
            preamp: -4.5,
            bands: vec![],
            ..EqConfig::flat_15()
        };
        cfg.clamp();
        cfg.bands[0].gain = 3.5;
        if mode == BandMode::Variable {
            cfg.bands.push(Band::clamped(2500.0, -2.5, 2.25));
        }
        engine.put_eq(cfg.clone()).unwrap();
        let active = engine.config_bytes();
        for _ in 0..2 {
            engine.put_tray(Some(true), None).unwrap();
            let text = String::from_utf8(engine.config_bytes()).unwrap();
            assert!(text.contains("Include: custom.txt"));
            assert!(text.lines().any(|l| l == "Preamp: 0.0 dB"));
            assert!(!text.lines().any(|l| l.starts_with("GraphicEQ:") || l.starts_with("Filter:")));
            assert_eq!(text.matches("# EqApoSaved ").count(), if mode == BandMode::Variable { 3 } else { 2 });
            let reloaded = parse_config(&text);
            cfg.enabled = false;
            assert_eq!(reloaded, cfg);
            engine.put_eq(reloaded).unwrap();
            engine.put_tray(Some(false), None).unwrap();
            assert_eq!(engine.config_bytes(), active);
            cfg.enabled = true;
            assert_eq!(parse_config(std::str::from_utf8(&active).unwrap()), cfg);
        }
    }
}

#[test]
fn eq_json_checks_supplied_band_counts_before_write() {
    use eqapo_core::{json, sim::eq_from_json};

    let engine = prior_engine();
    let mut cfg = EqConfig::flat_15();
    cfg.enabled = false;
    cfg.bands[0].gain = 5.0;
    engine.put_eq(cfg).unwrap();
    let before = engine.config_bytes();
    for (mode, counts) in [("Band15", [0, 1, 14, 16, 31]), ("Band31", [0, 1, 30, 32, 64])] {
        for count in counts {
            let bands = vec![r#"{"freq":200,"gain":3}"#; count].join(",");
            let raw = format!(r#"{{"mode":"{mode}","bands":[{bands}]}}"#);
            let result = eq_from_json(&json::parse(&raw).unwrap());
            assert!(result.is_err(), "{mode} {count}");
            assert_eq!(engine.config_bytes(), before);
        }
    }
    for (raw, count) in [(r#"{"preamp":-2.0}"#, 15), (r#"{"mode":"Band31"}"#, 31)] {
        let cfg = eq_from_json(&json::parse(raw).unwrap()).unwrap();
        assert_eq!(cfg.bands.len(), count);
        assert!(cfg.bands.iter().all(|b| b.gain == 0.0));
    }
    for count in 1..=65 {
        let bands = vec![r#"{"freq":200,"gain":3}"#; count].join(",");
        let raw = format!(r#"{{"mode":"Variable","bands":[{bands}]}}"#);
        let result = eq_from_json(&json::parse(&raw).unwrap());
        assert_eq!(result.map(|cfg| cfg.bands.len()).ok(), (count <= 64).then_some(count));
    }
}
