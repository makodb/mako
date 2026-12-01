use super::*;

pub(super) fn confirm(actor: &mut Actor<'_>, descriptor: &Descriptor) {
    assert_eq!(
        actor.view(descriptor, Operation::Capture).unwrap(),
        ViewReply::Admission(CaptureAdmission::Admitted)
    );
    let ViewReply::Check(facts) = actor.view(descriptor, Operation::Check).unwrap() else {
        panic!("catalog facts")
    };
    assert!(facts.is_current());
    assert_eq!(
        actor.view(descriptor, Operation::Confirm).unwrap(),
        ViewReply::Done
    );
}

#[test]
fn cancelled_captures_leave_native_alias_capacity_for_confirmed_views() {
    let disk = Disk::new();
    let node = open(&disk.0, 0);
    let mut actor = Actor::new(&node);
    // Neither checking nor canceling a capture may bind it permanently to the
    // native frame. Exercise more rounds than that frame can retain aliases.
    for serial in 1..=2 * MAX_VIEWS as u64 {
        let descriptor = Descriptor::new(serial, scope()).unwrap();
        assert_eq!(
            actor.view(&descriptor, Operation::Capture).unwrap(),
            ViewReply::Admission(CaptureAdmission::Admitted)
        );
        let ViewReply::Check(facts) = actor.view(&descriptor, Operation::Check).unwrap() else {
            panic!("catalog facts")
        };
        assert!(facts.is_current());
        assert_eq!(
            actor.view(&descriptor, Operation::Cancel).unwrap(),
            ViewReply::Done
        );
    }
    let descriptor = Descriptor::new(2 * MAX_VIEWS as u64 + 1, scope()).unwrap();
    confirm(&mut actor, &descriptor);
    let ViewReply::Point { value, .. } = actor
        .view(
            &descriptor,
            Operation::Get {
                access: access(),
                key: b"db/a".to_vec(),
            },
        )
        .unwrap()
    else {
        panic!("catalog point")
    };
    assert_eq!(value.as_deref(), Some(b"base".as_slice()));
    actor.call(Action::Abort).unwrap();
    assert_eq!(node.store.writer_claims.reader_count(), 0);
    // Completion must release the bound native handle and its physical pin.
    // Keeping the idle participant alive must not consume capture capacity.
    let mut pins = Vec::new();
    for _ in 0..MAX_VIEWS {
        pins.push(node.store.database.capture_read_view().unwrap());
    }
}

#[test]
fn repeated_confirmation_preserves_each_alias_base_after_publication() {
    let disk = Disk::new();
    let nodes = [open(&disk.0, 0)];
    let mut actor = Actor::new(&nodes[0]);
    let first = Descriptor::new(1, scope()).unwrap();
    confirm(&mut actor, &first);
    publish(&nodes, b"later");
    for _ in 0..MAX_VIEWS {
        assert_eq!(
            actor.view(&first, Operation::Confirm).unwrap(),
            ViewReply::Done
        );
    }
    let second = Descriptor::new(2, scope()).unwrap();
    confirm(&mut actor, &second);
    for (descriptor, expected) in [(&first, b"base".as_slice()), (&second, b"later".as_slice())] {
        let ViewReply::Point { value, .. } = actor
            .view(
                descriptor,
                Operation::Get {
                    access: access(),
                    key: b"db/a".to_vec(),
                },
            )
            .unwrap()
        else {
            panic!("catalog point")
        };
        assert_eq!(value.as_deref(), Some(expected));
    }
    actor.call(Action::Abort).unwrap();
    assert_eq!(nodes[0].store.writer_claims.reader_count(), 0);
}
