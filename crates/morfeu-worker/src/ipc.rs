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
    let mut writer = stream.try_clone()?;
    // alarmes já abertos, só para quem chegou (a API reiniciou e reconectou): sem isso
    // ela não saberia de condições que começaram antes
    for ((code, output_id), message) in lock(&sh.alarms).iter() {
        let ev = WorkerMessage::Event(morfeu_proto::ipc::Event::Channel {
            kind: "alarm_raised".into(),
            data: serde_json::json!({"code": code, "output_id": output_id, "value": null,
                                     "message": message, "replay": true}),
        });
        if let Ok(line) =
            morfeu_proto::ipc::encode_line(&morfeu_proto::ipc::Envelope::new(None, ev))
        {
            use std::io::Write as _;
            writer.write_all(&line)?;
        }
    }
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

fn handle(cmd: &Command, sh: &Arc<Shared>) -> Reply {
    match cmd {
        Command::Ping => Reply::Pong,
        Command::SetCaptionsAlarm { absence_alarm_s } => {
            let presence = lock(&sh.captions).clone();
            match presence {
                Some(p) => {
                    p.set_alarm(*absence_alarm_s, sh);
                    Reply::Ok
                }
                None => Reply::Error {
                    code: "NOT_SUPPORTED".into(),
                    message: "este canal não acompanha legenda".into(),
                },
            }
        }
        Command::Shutdown => {
            sh.shutdown.store(true, Ordering::SeqCst);
            Reply::Ok
        }
        Command::EmulateInput { present }
        | Command::EmulateCaptions { present }
        | Command::EmulateAudio { present } => {
            if sh.emulation {
                let flag = match cmd {
                    Command::EmulateInput { .. } => &sh.emulated_input,
                    Command::EmulateCaptions { .. } => &sh.emulated_captions,
                    _ => &sh.emulated_audio,
                };
                flag.store(*present, Ordering::SeqCst);
                Reply::Ok
            } else {
                Reply::Error {
                    code: "NOT_ALLOWED".into(),
                    message: "comando só existe em modo emulação".into(),
                }
            }
        }
        Command::AddOutput { output, secrets } => with_outputs(sh, |o| {
            o.merge_secrets(secrets);
            o.add(output, sh)
        }),
        Command::RemoveOutput { output_id } => with_outputs(sh, |o| o.remove(output_id, sh)),
        Command::UpdateOutput { output, secrets } => with_outputs(sh, |o| {
            o.merge_secrets(secrets);
            o.update(output, sh)
        }),
        Command::SetOutputEnabled { output_id, enabled } => {
            with_outputs(sh, |o| o.set_enabled(output_id, *enabled, sh))
        }
        Command::Splice {
            direction,
            duration_ms,
            event_id,
            preroll_ms,
            auto_return,
        } => {
            let scte = lock(&sh.scte).clone();
            match scte {
                None => Reply::Error {
                    code: "SCTE_DISABLED".into(),
                    message: "SCTE-35 não está ligado neste canal".into(),
                },
                Some(s) => match s.splice(
                    sh,
                    *direction,
                    *event_id,
                    *duration_ms,
                    *preroll_ms,
                    *auto_return,
                ) {
                    Ok(data) => Reply::Data { data },
                    Err(e) => Reply::Error {
                        code: e.code.into(),
                        message: e.message,
                    },
                },
            }
        }
    }
}

/// Saídas a quente (M8): aplica e responde `ok` ou o erro da saída.
fn with_outputs(
    sh: &Arc<Shared>,
    f: impl FnOnce(&mut crate::outputs::Outputs) -> Result<(), crate::outputs::OutputError>,
) -> Reply {
    let mut guard = lock(&sh.outputs);
    let Some(o) = guard.as_mut() else {
        return Reply::Error {
            code: "INVALID_STATE".into(),
            message: "canal ainda montando".into(),
        };
    };
    match f(o) {
        Ok(()) => Reply::Ok,
        Err(e) => Reply::Error {
            code: e.code.into(),
            message: e.message,
        },
    }
}
