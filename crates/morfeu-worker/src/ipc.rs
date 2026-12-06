//! Servidor IPC do worker: socket Unix, uma linha de JSON por mensagem (ARCHITECTURE §4.2).

use std::io::{ErrorKind, Read};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use morfeu_proto::ipc::{decode_line, Command, LineBuffer, Reply, WorkerMessage};

use crate::shared::{lock, Shared};

/// Abre o socket (permissão 0600) e atende clientes até o encerramento.
///
/// # Errors
/// Falha ao criar o socket.
pub fn serve(path: &Path, sh: Arc<Shared>) -> std::io::Result<JoinHandle<()>> {
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    std::thread::Builder::new()
        .name("ipc-accept".into())
        .spawn(move || {
            while !sh.shutdown.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if let Err(e) = attach(stream, &sh) {
                            eprintln!("morfeu-worker: cliente IPC recusado: {e}");
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(e) => {
                        eprintln!("morfeu-worker: erro no accept IPC: {e}");
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
            }
        })
}

fn attach(stream: UnixStream, sh: &Arc<Shared>) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;
    let writer = stream.try_clone()?;
    lock(&sh.clients).push(writer);
    // estado atual para quem acabou de chegar
    sh.broadcast(
        None,
        &WorkerMessage::Event(morfeu_proto::ipc::Event::State {
            state: sh.state(),
            reason: None,
        }),
    );
    let sh = Arc::clone(sh);
    std::thread::Builder::new()
        .name("ipc-client".into())
        .spawn(move || read_loop(stream, &sh))?;
    Ok(())
}

fn read_loop(mut stream: UnixStream, sh: &Arc<Shared>) {
    let mut lb = LineBuffer::default();
    let mut buf = [0u8; 4096];
    while !sh.shutdown.load(Ordering::SeqCst) {
        let n = match stream.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(_) => return,
        };
        for line in lb.push(&buf[..n]) {
            let reply = match line
                .map_err(|e| e.to_string())
                .and_then(|l| decode_line::<Command>(&l).map_err(|e| e.to_string()))
            {
                Ok(env) => (env.id.clone(), handle(&env.body, sh)),
                Err(msg) => (
                    None,
                    Reply::Error {
                        code: "BAD_MESSAGE".into(),
                        message: msg,
                    },
                ),
            };
            sh.broadcast(reply.0, &WorkerMessage::Reply(reply.1));
        }
    }
}

fn handle(cmd: &Command, sh: &Shared) -> Reply {
    match *cmd {
        Command::Ping => Reply::Pong,
        Command::Shutdown => {
            sh.shutdown.store(true, Ordering::SeqCst);
            Reply::Ok
        }
        Command::EmulateInput { present } => {
            if sh.emulation {
                sh.emulated_input.store(present, Ordering::SeqCst);
                Reply::Ok
            } else {
                Reply::Error {
                    code: "NOT_ALLOWED".into(),
                    message: "comando só existe em modo emulação".into(),
                }
            }
        }
        Command::AddOutput { .. }
        | Command::RemoveOutput { .. }
        | Command::UpdateOutput { .. }
        | Command::SetOutputEnabled { .. } => Reply::Error {
            code: "NOT_IMPLEMENTED".into(),
            message: "saídas a quente entram no marco M8".into(),
        },
        Command::Splice { .. } => Reply::Error {
            code: "NOT_IMPLEMENTED".into(),
            message: "SCTE-35 entra no marco M9".into(),
        },
    }
}
