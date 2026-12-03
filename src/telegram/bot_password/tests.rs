use super::*;
use crate::model::{BotButton, BotButtonAction, BotButtonStyle, BotMarkup};
use grammers_client::tl::Serializable;

// Telegram's public 2048-bit DH prime, also used in grammers-crypto tests.
const PRIME: &[u8] = &[
    0xc7, 0x1c, 0xae, 0xb9, 0xc6, 0xb1, 0xc9, 0x4, 0x8e, 0x6c, 0x52, 0x2f, 0x70, 0xf1, 0x3f, 0x73,
    0x98, 0xd, 0x40, 0x23, 0x8e, 0x3e, 0x21, 0xc1, 0x49, 0x34, 0xd0, 0x37, 0x56, 0x3d, 0x93, 0xf,
    0x48, 0x19, 0x8a, 0xa, 0xa7, 0xc1, 0x40, 0x58, 0x22, 0x94, 0x93, 0xd2, 0x25, 0x30, 0xf4, 0xdb,
    0xfa, 0x33, 0x6f, 0x6e, 0xa, 0xc9, 0x25, 0x13, 0x95, 0x43, 0xae, 0xd4, 0x4c, 0xce, 0x7c, 0x37,
    0x20, 0xfd, 0x51, 0xf6, 0x94, 0x58, 0x70, 0x5a, 0xc6, 0x8c, 0xd4, 0xfe, 0x6b, 0x6b, 0x13, 0xab,
    0xdc, 0x97, 0x46, 0x51, 0x29, 0x69, 0x32, 0x84, 0x54, 0xf1, 0x8f, 0xaf, 0x8c, 0x59, 0x5f, 0x64,
    0x24, 0x77, 0xfe, 0x96, 0xbb, 0x2a, 0x94, 0x1d, 0x5b, 0xcd, 0x1d, 0x4a, 0xc8, 0xcc, 0x49, 0x88,
    0x7, 0x8, 0xfa, 0x9b, 0x37, 0x8e, 0x3c, 0x4f, 0x3a, 0x90, 0x60, 0xbe, 0xe6, 0x7c, 0xf9, 0xa4,
    0xa4, 0xa6, 0x95, 0x81, 0x10, 0x51, 0x90, 0x7e, 0x16, 0x27, 0x53, 0xb5, 0x6b, 0xf, 0x6b, 0x41,
    0xd, 0xba, 0x74, 0xd8, 0xa8, 0x4b, 0x2a, 0x14, 0xb3, 0x14, 0x4e, 0xe, 0xf1, 0x28, 0x47, 0x54,
    0xfd, 0x17, 0xed, 0x95, 0xd, 0x59, 0x65, 0xb4, 0xb9, 0xdd, 0x46, 0x58, 0x2d, 0xb1, 0x17, 0x8d,
    0x16, 0x9c, 0x6b, 0xc4, 0x65, 0xb0, 0xd6, 0xff, 0x9c, 0xa3, 0x92, 0x8f, 0xef, 0x5b, 0x9a, 0xe4,
    0xe4, 0x18, 0xfc, 0x15, 0xe8, 0x3e, 0xbe, 0xa0, 0xf8, 0x7f, 0xa9, 0xff, 0x5e, 0xed, 0x70, 0x5,
    0xd, 0xed, 0x28, 0x49, 0xf4, 0x7b, 0xf9, 0x59, 0xd9, 0x56, 0x85, 0xc, 0xe9, 0x29, 0x85, 0x1f,
    0xd, 0x81, 0x15, 0xf6, 0x35, 0xb1, 0x5, 0xee, 0x2e, 0x4e, 0x15, 0xd0, 0x4b, 0x24, 0x54, 0xbf,
    0x6f, 0x4f, 0xad, 0xf0, 0x34, 0xb1, 0x4, 0x3, 0x11, 0x9c, 0xd8, 0xe3, 0xb9, 0x2f, 0xcc, 0x5b,
];

fn parameters() -> Parameters {
    Parameters {
        salt1: b"synthetic-salt-1".to_vec(),
        salt2: b"synthetic-salt-2".to_vec(),
        p: PRIME.to_vec(),
        g: 3,
        b: vec![0x11; 256],
        id: 12,
    }
}

fn request(password: bool) -> BotCallbackRequest {
    BotCallbackRequest {
        target: 7.into(),
        message: 21,
        row: 0,
        column: 0,
        keyboard: BotMarkup::Inline {
            force_reply: false,
            rows: vec![vec![BotButton {
                text: "Вымышленное действие".into(),
                style: BotButtonStyle::Default,
                icon: None,
                action: BotButtonAction::Callback {
                    data: vec![0, 255, 3],
                    requires_password: password,
                },
            }]],
        },
    }
}

#[test]
fn password_and_ordinary_callbacks_cannot_be_substituted_or_retargeted() {
    let request = request(true);
    let payload = super::super::bot_controls::callback_payload;
    assert_eq!(
        payload(&request, &request.keyboard, true).unwrap(),
        vec![0, 255, 3]
    );
    assert!(payload(&request, &request.keyboard, false).is_err());
    let mut replaced = request.clone();
    let BotMarkup::Inline { rows, .. } = &mut replaced.keyboard else {
        unreachable!()
    };
    rows[0][0].action = BotButtonAction::CopyText("Вымышленное действие".into());
    assert!(payload(&request, &replaced.keyboard, true).is_err());
    replaced = request.clone();
    replaced.column = 2;
    assert!(payload(&replaced, &request.keyboard, true).is_err());
    replaced = request.clone();
    replaced.message = 0;
    assert!(payload(&replaced, &request.keyboard, true).is_err());
    let ordinary = self::request(false);
    assert!(payload(&ordinary, &ordinary.keyboard, true).is_err());
    assert!(payload(&ordinary, &ordinary.keyboard, false).is_ok());
}

#[test]
fn malformed_srp_parameters_and_empty_password_are_rejected() {
    for g in [0, 1, 8, -1] {
        let mut p = parameters();
        p.g = g;
        assert!(p.validate_shape().is_err());
    }
    let mut p = parameters();
    p.p.clear();
    assert!(p.validate_shape().is_err());
    let mut p = parameters();
    p.p[0] = 1;
    assert!(p.validate_shape().is_err());
    let mut p = parameters();
    p.p[255] &= 0xfe;
    assert!(p.validate_shape().is_err());
    for b in [Vec::new(), vec![0; 256], vec![1; 257], PRIME.to_vec()] {
        let mut p = parameters();
        p.b = b;
        assert!(p.validate_shape().is_err());
    }
    assert!(
        parameters()
            .proof(CloudPassword::new(String::new()))
            .is_err()
    );
    let mut composite = parameters();
    composite.p = vec![0xff; 256];
    assert!(
        composite
            .proof(CloudPassword::new("fictional-password".into()))
            .is_err()
    );
}

#[test]
fn srp_request_has_fresh_public_values_and_preserves_binary_callback_data() {
    let secret = "fictional-password";
    let one = parameters()
        .proof(CloudPassword::new(secret.into()))
        .unwrap();
    let two = parameters()
        .proof(CloudPassword::new(secret.into()))
        .unwrap();
    let enums::InputCheckPasswordSrp::Srp(first) = &one else {
        panic!("Missing SRP proof")
    };
    let enums::InputCheckPasswordSrp::Srp(second) = &two else {
        panic!("Missing second SRP proof")
    };
    assert_eq!(first.srp_id, 12);
    assert_eq!(first.a.len(), 256);
    assert_eq!(first.m1.len(), 32);
    assert_ne!(first.a, second.a);
    assert_ne!(first.m1, second.m1);
    let request = request(true);
    let call = callback_request(
        &request,
        types::InputPeerUser {
            user_id: 7,
            access_hash: 1,
        }
        .into(),
        vec![0, 255, 3],
        one,
    );
    assert_eq!(call.msg_id, 21);
    assert_eq!(call.data, Some(vec![0, 255, 3]));
    assert!(call.password.is_some());
    assert!(!call.game);
    assert!(
        !call
            .to_bytes()
            .windows(secret.len())
            .any(|part| part == secret.as_bytes())
    );
}

#[test]
fn cancelling_a_caller_does_not_release_the_running_cpu_job_or_admit_queued_work() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let pool = Arc::new(Semaphore::new(1));
        let (started, ready) = tokio::sync::oneshot::channel();
        let (finished, done) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel();
        let task = tokio::spawn(blocking(pool.clone(), move || {
            let _ = started.send(());
            held.recv_timeout(std::time::Duration::from_secs(5))
                .context("Fixture release missing")?;
            let _ = finished.send(());
            Ok(())
        }));
        tokio::time::timeout(std::time::Duration::from_secs(2), ready)
            .await
            .unwrap()
            .unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(pool.available_permits(), 0);
        assert!(blocking(pool.clone(), || Ok(())).await.is_err());
        release.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), done)
            .await
            .unwrap()
            .unwrap();
        let permit = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            pool.clone().acquire_owned(),
        )
        .await
        .unwrap()
        .unwrap();
        drop(permit);
        assert!(blocking(pool, || Ok(())).await.is_ok());
    });
}
