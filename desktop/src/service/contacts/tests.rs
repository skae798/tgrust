use super::*;
fn page(response: api::Response) -> api::ContactPage {
    let api::Response::Contacts { page, .. } = response else {
        panic!()
    };
    page
}
#[tokio::test]
async fn filtering_refresh_and_external_contact_opening_keep_their_account_and_snapshot() {
    let service = Arc::new(Service::new(true));
    service.connect("demo").await.unwrap();
    service.connect("demo-work").await.unwrap();
    let first = page(
        service
            .contacts_page("demo", ("0", "1"), false, "", None, 0)
            .await
            .unwrap(),
    );
    assert_eq!(first.total, 3);
    let filtered = page(
        service
            .contacts_page(
                "demo",
                ("0", "1"),
                false,
                "СОКОЛОВА Анна",
                Some(&first.snapshot),
                0,
            )
            .await
            .unwrap(),
    );
    assert_eq!(filtered.total, 1);
    assert_eq!(filtered.contacts[0].chat.id, "10");
    let phone = page(
        service
            .contacts_page(
                "demo",
                ("0", "1"),
                false,
                "+000 (000) 000-10",
                Some(&first.snapshot),
                0,
            )
            .await
            .unwrap(),
    );
    assert_eq!(phone.total, 1);
    assert!(
        service
            .resolve_contact("demo-work", ("0", "1"), &first.snapshot, 10)
            .await
            .is_err()
    );
    assert!(
        service
            .resolve_contact("demo", ("0", "1"), &first.snapshot, 99999)
            .await
            .is_err()
    );
    let api::Response::ContactTarget { contact, .. } = service
        .resolve_contact("demo", ("0", "1"), &first.snapshot, 10)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(contact.chat.can_write);
    let api::Response::HistoryWindow { .. } = service
        .history_window("demo", 10_i64.into(), api::WindowQuery::Open)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        service
            .contacts_page("demo", ("0", "1"), true, "", Some(&first.snapshot), 0)
            .await
            .is_err()
    );
    let refreshed = page(
        service
            .contacts_page("demo", ("0", "1"), true, "", None, 0)
            .await
            .unwrap(),
    );
    assert_ne!(refreshed.snapshot, first.snapshot);
    assert!(
        service
            .resolve_contact("demo", ("0", "1"), &first.snapshot, 10)
            .await
            .is_err()
    );
    assert!(
        service
            .contacts_page("demo", ("0", "1"), false, "", Some(&refreshed.snapshot), 4)
            .await
            .is_err()
    );
    service.restart_login("demo").await.unwrap();
    assert!(
        service
            .contacts_page("demo", ("0", "1"), false, "", None, 0)
            .await
            .is_err()
    );
}
#[tokio::test]
async fn long_contact_pages_filter_unavailable_rows_and_never_expose_another_accounts_fixture() {
    let service = Arc::new(Service::new(true));
    service.connect("demo").await.unwrap();
    service.connect("demo-work").await.unwrap();
    service.demo_contacts("demo").await.unwrap();
    let first = page(
        service
            .contacts_page("demo", ("0", "1"), false, "", None, 0)
            .await
            .unwrap(),
    );
    assert_eq!(first.total, 264);
    assert_eq!(first.contacts.len(), 50);
    let mut ids: HashSet<String> = first.contacts.iter().map(|c| c.chat.id.clone()).collect();
    let mut next = first.next;
    while let Some(offset) = next {
        let result = page(
            service
                .contacts_page("demo", ("0", "1"), false, "", Some(&first.snapshot), offset)
                .await
                .unwrap(),
        );
        for contact in result.contacts {
            assert!(ids.insert(contact.chat.id));
        }
        next = result.next;
    }
    assert_eq!(ids.len(), 264);
    let anna = page(
        service
            .contacts_page(
                "demo",
                ("0", "1"),
                false,
                "@DEMO_ANNA",
                Some(&first.snapshot),
                0,
            )
            .await
            .unwrap(),
    );
    assert_eq!(anna.total, 1);
    let unavailable = page(
        service
            .contacts_page("demo", ("0", "1"), false, "ZZZ", Some(&first.snapshot), 0)
            .await
            .unwrap(),
    );
    assert_eq!(unavailable.total, 1);
    assert!(!unavailable.contacts[0].available);
    assert!(
        service
            .resolve_contact("demo", ("0", "1"), &first.snapshot, 9000)
            .await
            .is_err()
    );
    let other = page(
        service
            .contacts_page("demo-work", ("0", "1"), false, "", None, 0)
            .await
            .unwrap(),
    );
    assert_eq!(other.total, 3);
    service.restart_login("demo").await.unwrap();
    let session = service.session("demo", false).await.unwrap();
    assert!(session.contacts.get(&first.snapshot).is_err());
}
#[tokio::test]
async fn old_visible_pages_renew_evicted_avatar_capabilities_without_expanding_the_media_cache() {
    let service = Arc::new(Service::new(true));
    service.connect("demo").await.unwrap();
    let session = service.authorized("demo").await.unwrap();
    let template = demo::contacts().remove(0);
    let contacts = (1..=2100)
        .map(|id| {
            let mut contact = template.clone();
            contact.id = id;
            contact.avatar = Some(model::Avatar {
                peer: id,
                photo: id,
                dc: 0,
            });
            contact
        })
        .collect();
    let gate = session.contacts.begin(0, 1).unwrap();
    let id = session.contacts.issue().unwrap();
    let snapshot = id.to_string();
    session
        .contacts
        .store(&gate, id, Arc::new(contacts))
        .unwrap();
    let first = page(
        service
            .contacts_page("demo", ("0", "1"), false, "", Some(&snapshot), 0)
            .await
            .unwrap(),
    );
    let old = first.contacts[0].chat.avatar.clone().unwrap();
    for offset in (50..2100).step_by(50) {
        service
            .contacts_page("demo", ("0", "1"), false, "", Some(&snapshot), offset)
            .await
            .unwrap();
    }
    assert!(
        service
            .media
            .source("demo", session.connection, &old)
            .is_err()
    );
    let renewed = page(
        service
            .contacts_page("demo", ("0", "1"), false, "", Some(&snapshot), 0)
            .await
            .unwrap(),
    );
    let fresh = renewed.contacts[0].chat.avatar.as_ref().unwrap();
    assert_ne!(fresh, &old);
    assert!(
        service
            .media
            .source("demo", session.connection, fresh)
            .is_ok()
    );
    assert!(
        service
            .media
            .source("demo-work", session.connection, fresh)
            .is_err()
    );
}
#[tokio::test]
async fn closing_contacts_drops_a_pending_network_future_and_fences_a_delayed_start() {
    let service = Arc::new(Service::new(true));
    service.connect("demo").await.unwrap();
    let session = service.authorized("demo").await.unwrap();
    service.cancel_contacts("demo", "0", "2").await.unwrap();
    assert!(
        service
            .contacts_page("demo", ("0", "2"), false, "", None, 0)
            .await
            .is_err()
    );
    assert!(
        service
            .contacts_page("demo", ("0", "1"), false, "", None, 0)
            .await
            .is_err()
    );
    let gate = session.contacts.begin(0, 3).unwrap();
    let (mut sender, receiver) = tokio::sync::oneshot::channel::<()>();
    let owned = session.clone();
    let work = tokio::spawn(async move {
        gate.run(&owned, async {
            receiver.await?;
            Ok(())
        })
        .await
    });
    tokio::task::yield_now().await;
    service.cancel_contacts("demo", "0", "3").await.unwrap();
    assert!(work.await.unwrap().is_err());
    sender.closed().await;
    assert!(session.contacts.gate(0, 3).is_err());
    assert!(
        service
            .contacts_page("demo", ("0", "4"), false, "", None, 0)
            .await
            .is_ok()
    );
}
#[tokio::test]
async fn renderer_reloads_reuse_counters_but_cannot_cancel_a_newer_native_scope() {
    let service = Arc::new(Service::new(true));
    service.connect("demo").await.unwrap();
    let connection = service.authorized("demo").await.unwrap().connection;
    let api::Response::Startup {
        search_scope: Some(first),
        ..
    } = service.startup().await.unwrap()
    else {
        panic!()
    };
    service
        .contacts_page("demo", (&first, "100"), false, "", None, 0)
        .await
        .unwrap();
    let api::Response::Startup {
        search_scope: Some(next),
        ..
    } = service.startup().await.unwrap()
    else {
        panic!()
    };
    let current = page(
        service
            .contacts_page("demo", (&next, "1"), false, "", None, 0)
            .await
            .unwrap(),
    );
    service
        .cancel_contacts("demo", &first, "101")
        .await
        .unwrap();
    assert!(
        service
            .contacts_page("demo", (&first, "102"), false, "", None, 0)
            .await
            .is_err()
    );
    assert!(
        service
            .contacts_page(
                "demo",
                (&next, "1"),
                false,
                "anna",
                Some(&current.snapshot),
                0
            )
            .await
            .is_ok()
    );
    assert_eq!(
        service.authorized("demo").await.unwrap().connection,
        connection
    );
    let cleanup = api::Request::CancelContacts {
        account: "demo".into(),
        scope: next,
        request: "1".into(),
    };
    assert!(cleanup.local_cleanup());
    assert_eq!(cleanup.connection_account(), Some("demo"));
}
#[test]
fn newer_loads_fence_late_snapshots_and_old_refreshes_do_not_destroy_the_current_snapshot() {
    let catalog = Catalog::default();
    let gate = catalog.begin(0, 1).unwrap();
    let one = catalog.issue().unwrap();
    let two = catalog.issue().unwrap();
    catalog
        .store(&gate, two, Arc::new(demo::contacts()))
        .unwrap();
    assert!(catalog.store(&gate, one, Arc::new(vec![])).is_err());
    assert_eq!(catalog.get(&two.to_string()).unwrap().len(), 3);
    catalog.issue().unwrap();
    assert_eq!(catalog.get(&two.to_string()).unwrap().len(), 3);
    let in_flight = catalog.issue().unwrap();
    catalog.begin(0, 2).unwrap();
    assert!(catalog.store(&gate, in_flight, Arc::new(vec![])).is_err());
    catalog.clear();
    assert!(catalog.get(&two.to_string()).is_err());
    assert!(catalog.store(&gate, two, Arc::new(vec![])).is_err());
    for invalid in ["0", "01", "-1", "18446744073709551616"] {
        assert!(catalog.get(invalid).is_err());
    }
}
