//! Local transport for voter output. A connected Unix socket ties both
//! endpoints to kernel credentials. Fresh challenges bind both PIDs and
//! roles to the private key replicated with the current election.
use super::*;
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use rustix::net::{
    self, RecvAncillaryBuffer, RecvAncillaryMessage, SendAncillaryBuffer, SendAncillaryMessage,
};
use std::{
    fs::File,
    io::{IoSlice, IoSliceMut, Read, Write},
    mem::MaybeUninit,
    os::{fd::AsFd, linux::net::SocketAddrExt, unix::net::SocketAddr},
};

pub(super) fn address(endpoint: std::net::SocketAddr) -> io::Result<SocketAddr> {
    SocketAddr::from_abstract_name(format!(
        "mako.output.v1.{}.{}",
        rustix::process::geteuid().as_raw(),
        endpoint
    ))
}

fn denied() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "unauthorized output peer")
}

fn nonce() -> io::Result<[u8; 32]> {
    let mut bytes = [0; 32];
    SystemRandom::new().fill(&mut bytes).map_err(|_| denied())?;
    Ok(bytes)
}

fn challenge(stream: &UnixStream, server: bool) -> io::Result<Vec<u8>> {
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let peer = net::sockopt::socket_peercred(stream)?;
    if peer.uid != rustix::process::geteuid() {
        return Err(denied());
    }
    let mine = std::process::id();
    let other = peer.pid.as_raw_pid() as u32;
    let (client, primary) = if server { (other, mine) } else { (mine, other) };
    let mut bytes = b"mako.output.v1".to_vec();
    bytes.extend_from_slice(&client.to_le_bytes());
    bytes.extend_from_slice(&primary.to_le_bytes());
    Ok(bytes)
}

fn receive_nonce(mut stream: &UnixStream) -> io::Result<[u8; 32]> {
    let mut bytes = [0; 32];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

pub(super) fn authenticate_primary(mut stream: &UnixStream, key: &hmac::Key) -> io::Result<()> {
    let mut message = challenge(stream, false)?;
    let client = nonce()?;
    stream.write_all(&client)?;
    message.extend_from_slice(&client);
    message.extend_from_slice(&receive_nonce(stream)?);
    message.push(0);
    hmac::verify(key, &message, &receive_nonce(stream)?).map_err(|_| denied())?;
    message.push(1);
    stream.write_all(hmac::sign(key, &message).as_ref())
}

pub(super) fn authenticate_secondary(mut stream: &UnixStream, key: &hmac::Key) -> io::Result<()> {
    let mut message = challenge(stream, true)?;
    message.extend_from_slice(&receive_nonce(stream)?);
    let primary = nonce()?;
    message.extend_from_slice(&primary);
    message.push(0);
    stream.write_all(&primary)?;
    stream.write_all(hmac::sign(key, &message).as_ref())?;
    message.push(1);
    hmac::verify(key, &message, &receive_nonce(stream)?).map_err(|_| denied())
}

pub(super) fn send_file(stream: &UnixStream, file: File) -> io::Result<()> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let fds = [file.as_fd()];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !control.push(SendAncillaryMessage::ScmRights(&fds)) {
        return Err(invalid());
    }
    let sent = net::sendmsg(
        stream,
        &[IoSlice::new(&[1])],
        &mut control,
        net::SendFlags::NOSIGNAL,
    )?;
    if sent != 1 {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn receive_file(stream: &UnixStream) -> io::Result<File> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let mut flag = [0u8];
    let received = net::recvmsg(
        stream,
        &mut [IoSliceMut::new(&mut flag)],
        &mut control,
        net::RecvFlags::CMSG_CLOEXEC,
    )?;
    if received.bytes != 1 || flag != [1] || received.flags.contains(net::ReturnFlags::CTRUNC) {
        return Err(invalid());
    }
    let mut messages = control.drain();
    let Some(RecvAncillaryMessage::ScmRights(mut fds)) = messages.next() else {
        return Err(invalid());
    };
    let file = fds.next().ok_or_else(invalid)?;
    if fds.next().is_some() || messages.next().is_some() {
        return Err(invalid());
    }
    Ok(file.into())
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid output message")
}

pub(super) fn send(mut stream: &UnixStream, doc: &Document) -> Result<()> {
    let bytes = crate::codec::encode(doc)?;
    if bytes.len() > crate::MAX_MESSAGE_BYTES {
        return Err(Error::new(
            10334,
            "BSONObjectTooLarge",
            "secondary output metadata exceeds the message size limit",
        ));
    }
    stream.write_all(&bytes).map_err(unavailable)
}

pub(super) fn receive(mut stream: &UnixStream) -> Result<Document> {
    let mut header = [0u8; 4];
    stream.read_exact(&mut header).map_err(unavailable)?;
    let size = i32::from_le_bytes(header);
    if !(5..=crate::MAX_MESSAGE_BYTES as i32).contains(&size) {
        return Err(unavailable(invalid()));
    }
    let mut bytes = vec![0; size as usize];
    bytes[..4].copy_from_slice(&header);
    stream.read_exact(&mut bytes[4..]).map_err(unavailable)?;
    crate::codec::decode(&bytes)
}

pub(super) fn wait(stream: &UnixStream) -> Result<()> {
    use rustix::event::{poll, PollFd, PollFlags, Timespec};
    let delay = Timespec {
        tv_sec: 0,
        tv_nsec: 20_000_000,
    };
    let mut watched = [PollFd::new(stream, PollFlags::IN)];
    loop {
        crate::operation::check_wait()?;
        match poll(&mut watched, Some(&delay)) {
            Ok(0) | Err(rustix::io::Errno::INTR) => (),
            Ok(_) => return Ok(()),
            Err(error) => return Err(unavailable(error.into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::SnapshotWriter;

    #[test]
    fn output_handshake_requires_both_peers_to_use_the_current_election_key() {
        let first = hmac::Key::new(hmac::HMAC_SHA256, &[1; 32]);
        let next = hmac::Key::new(hmac::HMAC_SHA256, &[2; 32]);
        for (key, accepted) in [(&first, true), (&next, false)] {
            let (receiver, sender) = UnixStream::pair().unwrap();
            thread::scope(|scope| {
                let worker = scope.spawn(|| authenticate_secondary(&receiver, &first));
                assert_eq!(authenticate_primary(&sender, key).is_ok(), accepted);
                drop(sender);
                assert_eq!(worker.join().unwrap().is_ok(), accepted);
            });
        }
    }

    #[test]
    fn output_snapshot_crosses_the_socket_without_a_path() {
        let (receiver, sender) = UnixStream::pair().unwrap();
        let mut writer = SnapshotWriter::new().unwrap();
        writer.push(&doc! {"_id":1}).unwrap();
        writer.push(&doc! {"_id":2}).unwrap();
        let (file, count) = writer.finish().unwrap().send_output().unwrap();
        send_file(&sender, file).unwrap();
        let file = receive_file(&receiver).unwrap();
        let mut snapshot = Snapshot::receive_output(file, count).unwrap();
        assert_eq!(snapshot.page(1).unwrap(), (vec![doc! {"_id":1}], true));
        assert!(snapshot.send_output().is_err());

        let named = tempfile::NamedTempFile::new().unwrap();
        send_file(&sender, named.reopen().unwrap()).unwrap();
        assert!(Snapshot::receive_output(receive_file(&receiver).unwrap(), 0).is_err());
        assert!(Snapshot::receive_output(tempfile::tempfile().unwrap(), 1).is_err());
    }

    #[test]
    fn output_rejects_missing_and_extra_file_descriptors() {
        let (receiver, mut sender) = UnixStream::pair().unwrap();
        sender.write_all(&[1]).unwrap();
        assert!(receive_file(&receiver).is_err());
        let file = tempfile::tempfile().unwrap();
        let files = [file.as_fd(); 3];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(3))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        assert!(control.push(SendAncillaryMessage::ScmRights(&files)));
        net::sendmsg(
            &sender,
            &[IoSlice::new(&[1])],
            &mut control,
            net::SendFlags::NOSIGNAL,
        )
        .unwrap();
        assert!(receive_file(&receiver).is_err());
    }

    #[test]
    fn output_sender_disconnect_rolls_back_an_open_transaction() {
        let store = Store::in_memory().unwrap();
        let mut worker = store.attach_worker().unwrap();
        let (receiver, sender) = UnixStream::pair().unwrap();
        {
            let mut connection = None;
            let _scope = crate::operation::Connection::begin_embedded(
                &mut connection,
                &doc! {"aggregate":1,"$db":"admin"},
                0,
            )
            .unwrap();
            crate::operation::observe_output_sender(&receiver).unwrap();
            let result = store.transaction(&mut worker, |tx| {
                tx.insert("db", "sink", &doc! {"_id":1})?;
                drop(sender);
                Ok(())
            });
            assert_eq!(result.unwrap_err().code, 279);
        }
        let row = store
            .read_transaction(&mut worker, |tx| tx.get("db", "sink", &1.into()))
            .unwrap();
        assert!(row.is_none());
    }
}
