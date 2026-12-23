//! Controlling terminal shared by the CLI and the interactive unit probes.
//! Drain ConPTY while the child starts, including its cursor and device queries.
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::{
    io::{Read, Write},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver},
    },
    thread,
};
use vt100::{Callbacks, Parser, Screen};

// portable-pty asks ConPTY to inherit the cursor. Windows can wait for both
// these reports while attaching a child, before spawn_command has returned.
// Use the VT parser so split reads and unrelated controls are harmless.
#[derive(Default)]
pub(super) struct Startup {
    pub(super) replies: Vec<u8>,
    pub(super) complete: bool,
}

impl Callbacks for Startup {
    fn unhandled_csi(
        &mut self,
        _: &mut Screen,
        first: Option<u8>,
        second: Option<u8>,
        params: &[&[u16]],
        command: char,
    ) {
        if self.complete || first.is_some() || second.is_some() {
            return;
        }
        match (command, params) {
            // The test always starts with an empty screen at the top left.
            ('n', &[&[6]]) => self.replies.extend_from_slice(b"\x1b[1;1R"),
            ('c', &[] | &[&[0]]) => {
                self.replies.extend_from_slice(b"\x1b[?1;2c");
                self.complete = true;
            }
            _ => {}
        }
    }
}

type Input = Arc<Mutex<Box<dyn Write + Send>>>;

fn write_input(keys: &Input, bytes: &[u8]) -> std::io::Result<()> {
    let mut keys = keys.lock().unwrap();
    keys.write_all(bytes)?;
    keys.flush()
}

pub struct Pty {
    pub child: Box<dyn Child + Send + Sync>,
    pub master: Option<Box<dyn MasterPty + Send>>,
    keys: Input,
    pub output: Receiver<Vec<u8>>,
}

impl Pty {
    pub fn spawn(command: CommandBuilder, size: PtySize) -> Self {
        let pair = native_pty_system().openpty(size).unwrap();
        let mut reader = pair.master.try_clone_reader().unwrap();
        let keys = Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
        let mut startup = cfg!(windows).then(|| {
            (
                Parser::new_with_callbacks(size.rows, size.cols, 0, Startup::default()),
                Arc::clone(&keys),
            )
        });
        let (sender, output) = mpsc::channel();
        // Drain output before launching the client and until after ConPTY
        // closes. ClosePseudoConsole can block on a synchronous output pipe.
        thread::spawn(move || {
            let mut buffer = [0; 8192];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Some((parser, input)) = startup.as_mut() {
                            parser.process(&buffer[..n]);
                            let startup_state = parser.callbacks_mut();
                            if !startup_state.replies.is_empty() {
                                if write_input(input, &startup_state.replies).is_err() {
                                    break;
                                }
                                startup_state.replies.clear();
                            }
                            if startup_state.complete || !parser.screen().contents().is_empty() {
                                startup = None;
                            }
                        }
                        if sender.send(buffer[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        });
        let child = pair.slave.spawn_command(command).unwrap();
        drop(pair.slave);
        Self {
            child,
            master: Some(pair.master),
            keys,
            output,
        }
    }

    pub fn send(&self, bytes: &[u8]) {
        write_input(&self.keys, bytes).unwrap();
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        // A failed assertion must not strand a process waiting for a keypress.
        if self.child.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
