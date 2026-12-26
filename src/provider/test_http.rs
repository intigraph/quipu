//! Request reading for the hand-made HTTP servers in tests.
use std::io::Read;

/// Read one whole request: the headers, then `Content-Length` bytes of body.
///
/// A server that answers and closes after a single `read` can still have part
/// of the request on the way. The close then resets the connection, and the
/// client may lose the answer. A client that gives up early ends the read.
pub(crate) fn read_request(stream: &mut impl Read) -> String {
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    while !complete(&bytes) {
        match stream.read(&mut chunk) {
            Ok(n) if n > 0 => bytes.extend_from_slice(&chunk[..n]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn complete(bytes: &[u8]) -> bool {
    let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let length = String::from_utf8_lossy(&bytes[..end])
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, value)| value.trim().parse::<usize>().unwrap());
    bytes.len() >= end + 4 + length
}
