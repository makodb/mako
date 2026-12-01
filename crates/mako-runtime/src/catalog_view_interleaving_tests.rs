use super::*;

#[test]
fn publication_between_owner_captures_cancels_the_mixed_cut() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [open(&disks[0].0, 0), open(&disks[1].0, 1)];
    let armed = Arc::new(AtomicBool::new(false));
    let inject = armed.clone();
    let (captured_tx, captured_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
    let service = nodes[1].service.clone();
    let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
        let hold = matches!(&message, Message::Participant(r) if matches!(&r.action,
            Action::CatalogView { operation: Operation::Capture, .. }))
            && inject.swap(false, Ordering::AcqRel);
        if hold {
            // Owner0 has replied, but owner1 has not captured yet. A wrong
            // capture/check-per-owner loop could already have checked owner0.
            captured_tx.send(()).unwrap();
            let release = release_rx.clone();
            let service = service.clone();
            // Release the RPC reactor while another transaction publishes.
            std::thread::spawn(move || {
                release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
                service.dispatch(message, respond);
            });
        } else {
            service.dispatch(message, respond);
        }
    })
    .unwrap();
    let mut client = nodes[0].client(0, BTreeMap::from([(1, proxy.address().to_owned())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_catalog_read_view(scopes()).unwrap();
    let first = captured(tx.capture_catalog_view(scope()).unwrap());
    let id = tx.id();
    std::thread::scope(|threads| {
        let publish_nodes = &nodes;
        let publisher = threads.spawn(move || {
            captured_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            publish(publish_nodes, b"published-between-captures");
            release_tx.send(()).unwrap();
        });
        armed.store(true, Ordering::Release);
        assert_eq!(
            tx.capture_catalog_view(scope()).unwrap(),
            CatalogCapture::Blocked
        );
        publisher.join().unwrap();
    });
    assert!(!armed.load(Ordering::Acquire));
    assert_eq!(tx.id(), id);
    let later = captured(tx.capture_catalog_view(scope()).unwrap());
    for owner in 0..2 {
        assert_eq!(
            tx.get_catalog_view(&first, &target(owner), b"db/a")
                .unwrap()
                .as_deref(),
            Some(b"base".as_slice())
        );
        assert_eq!(
            tx.get_catalog_view(&later, &target(owner), b"db/a")
                .unwrap()
                .as_deref(),
            Some(b"published-between-captures".as_slice())
        );
    }
    tx.commit().unwrap();
    for node in &nodes {
        assert_eq!(node.store.writer_claims.reader_count(), 0);
    }
    proxy.shutdown();
}
