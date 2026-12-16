//! Private, single-owner stdio transport for the local workbench. No listener.
//! Requests: opcode:u8, size:u32 LE, bytes. Replies: rc:i32 LE, size:u32 LE, bytes.
use std::io::{self, Read, Write};

const LIMIT: usize = 64 * 1024 * 1024;

fn serve(mut input: impl Read, mut output: impl Write) -> io::Result<()> {
    let mut head = [0u8; 5];
    loop {
        if input.read(&mut head[..1])? == 0 {
            return Ok(());
        }
        input.read_exact(&mut head[1..])?;
        let len = u32::from_le_bytes(head[1..].try_into().unwrap()) as usize;
        if len > LIMIT {
            return Err(io::Error::other("oversized board request"));
        }
        let mut body = vec![0; len];
        input.read_exact(&mut body)?;
        let (rc, result) = boardecho_runtime::native_request(head[0], body);
        if result.len() > LIMIT {
            return Err(io::Error::other("oversized board response"));
        }
        output.write_all(&rc.to_le_bytes())?;
        output.write_all(&(result.len() as u32).to_le_bytes())?;
        output.write_all(&result)?;
        output.flush()?;
    }
}

fn main() -> io::Result<()> {
    if std::env::args().nth(1).as_deref() != Some("--stdio") {
        return Err(io::Error::other(
            "expected --stdio; start via the local bridge",
        ));
    }
    serve(io::stdin().lock(), io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn framing_and_eof() {
        let mut response = Vec::new();
        serve(&[0, 0, 0, 0, 0][..], &mut response).unwrap();
        assert_eq!(&response[8..], b"boardecho-board/1");
        assert!(serve(&[0, 1, 0, 0, 0][..], io::sink()).is_err());
        assert!(serve(&[0, 0xff, 0xff, 0xff, 0xff][..], io::sink()).is_err());
    }
}
