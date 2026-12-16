use super::{S3GdbServer, PACKET_SIZE};
use crate::debug::gdb::format_rsp_packet;
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
};

impl S3GdbServer<'_> {
    pub fn serve_tcp_loop(&mut self, bind_addr: &str, once: bool) -> Result<(), String> {
        let listener =
            TcpListener::bind(bind_addr).map_err(|e| format!("gdb bind {bind_addr}: {e}"))?;
        eprintln!(
            "[gdb] listening on {}",
            listener.local_addr().map_err(|e| e.to_string())?
        );
        self.serve_listener(&listener, once)
    }

    pub fn serve_listener(&mut self, listener: &TcpListener, once: bool) -> Result<(), String> {
        loop {
            let (socket, _) = listener.accept().map_err(|e| format!("gdb accept: {e}"))?;
            self.state.detached = false;
            self.state.no_ack = false;
            self.state.cont_core = None;
            self.state.running = None;
            let result = self.serve(socket);
            self.state.breakpoints.clear();
            self.machine.breakpoints(&[])?;
            if let Err(e) = result {
                if e.kind() != io::ErrorKind::UnexpectedEof {
                    if once {
                        return Err(format!("gdb session: {e}"));
                    }
                    eprintln!("[gdb] client disconnected: {e}");
                }
            }
            if once || self.state.quit {
                return Ok(());
            }
        }
    }

    fn serve(&mut self, mut socket: TcpStream) -> io::Result<()> {
        socket.set_nodelay(true)?;
        let mut reader = BufReader::new(socket.try_clone()?);
        let mut last_reply = String::new();
        let mut byte = [0];
        while !self.state.detached && !self.state.quit {
            reader.read_exact(&mut byte)?;
            let mut body = Vec::new();
            match byte[0] {
                b'-' if !self.state.no_ack => {
                    socket.write_all(last_reply.as_bytes())?;
                    continue;
                }
                3 => body.push(3),
                b'$' => {
                    let mut sum = 0u8;
                    loop {
                        reader.read_exact(&mut byte)?;
                        if byte[0] == b'#' {
                            break;
                        }
                        if body.len() == PACKET_SIZE {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "oversize GDB packet",
                            ));
                        }
                        body.push(byte[0]);
                        sum = sum.wrapping_add(byte[0]);
                    }
                    let mut checksum = [0; 2];
                    reader.read_exact(&mut checksum)?;
                    let valid = std::str::from_utf8(&checksum)
                        .ok()
                        .and_then(|s| u8::from_str_radix(s, 16).ok())
                        == Some(sum);
                    if !self.state.no_ack {
                        socket.write_all(if valid { b"+" } else { b"-" })?;
                    }
                    if !valid {
                        continue;
                    }
                }
                _ => continue,
            }
            // The buffered reader may already hold Ctrl-C from the same TCP
            // segment. Use that same reader in nonblocking mode during execution.
            let mut polling = false;
            let reply = self.dispatch(&body, &mut || {
                if !polling {
                    reader.get_ref().set_nonblocking(true)?;
                    polling = true;
                }
                interrupt(&mut reader)
            });
            if polling {
                reader.get_ref().set_nonblocking(false)?;
            }
            if let Some(payload) = reply? {
                last_reply = format_rsp_packet(&payload);
                socket.write_all(last_reply.as_bytes())?;
            }
        }
        Ok(())
    }
}

fn interrupt(reader: &mut BufReader<TcpStream>) -> io::Result<bool> {
    loop {
        match reader.fill_buf() {
            Ok([]) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok([3, ..]) => {
                reader.consume(1);
                return Ok(true);
            }
            Ok([b'+', ..]) => reader.consume(1),
            Ok(_) => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}
