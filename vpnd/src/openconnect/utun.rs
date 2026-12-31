//! On Apple platforms, `OpenConnect`'s TUN file descriptor uses a four-byte
//! address family in network byte order, even for a private datagram socket.

fn family(packet: &[u8]) -> Option<[u8; 4]> {
  match packet.first()? >> 4 {
    4 => Some(libc::AF_INET.to_be_bytes()),
    6 => Some(libc::AF_INET6.to_be_bytes()),
    _ => None,
  }
}

pub(super) fn decode(frame: &[u8]) -> Option<&[u8]> {
  let (prefix, packet) = frame.split_at_checked(4)?;
  (prefix == family(packet)?).then_some(packet)
}

pub(super) fn encode<'a>(packet: &[u8], buffer: &'a mut [u8]) -> Option<&'a [u8]> {
  let frame = buffer.get_mut(..4 + packet.len())?;
  frame[..4].copy_from_slice(&family(packet)?);
  frame[4..].copy_from_slice(packet);
  Some(frame)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn preserves_ip_headers_and_rejects_mismatched_families() {
    let mut buffer = [0; 64];
    for (first, af) in [(0x45, libc::AF_INET), (0x60, libc::AF_INET6)] {
      let packet = [first, 0, 0, 42, 1, 2, 3, 4];
      let frame = encode(&packet, &mut buffer).unwrap();
      assert_eq!(&frame[..4], &af.to_be_bytes());
      assert_eq!(decode(frame), Some(packet.as_slice()));
      buffer[4] = if first == 0x45 { 0x60 } else { 0x45 };
      assert!(decode(&buffer).is_none());
    }
    assert!(decode(&[0; 3]).is_none());
    assert!(decode(&[0; 4]).is_none());
    assert!(encode(&[0; 4], &mut buffer).is_none());
  }
}
