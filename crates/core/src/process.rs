//! Runs the bundled programs: hidden, cancellable, and never left behind.

use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::win::ProcessTree;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct Finished {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Finished {
    pub fn ok(&self) -> bool {
        self.code == 0
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

/// Runs to the end, feeding `stdin` and handing over stdout as it arrives.
/// `on_chunk` returns true to keep the chunk in `Finished::stdout`.
pub fn run_chunks(
    ctx: &Ctx,
    cmd: &mut Command,
    stdin: Option<Vec<u8>>,
    mut on_chunk: impl FnMut(&[u8]) -> Result<bool>,
) -> Result<Finished> {
    ctx.check()?;
    let program = Path::new(cmd.get_program()).to_path_buf();
    let name = program.file_name().unwrap_or_default().to_string_lossy().into_owned();
    cmd.creation_flags(CREATE_NO_WINDOW)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| Error::with(format!("{name} could not start. Reinstall the app to repair it."), e))?;
    let tree = match ProcessTree::new(&child) {
        Ok(tree) => tree,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e.into());
        }
    };

    if let (Some(data), Some(mut pipe)) = (stdin, child.stdin.take()) {
        // The program may exit before reading everything; that is its answer to give.
        std::thread::spawn(move || drop(pipe.write_all(&data)));
    }
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(16);
    if let Some(mut out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut buf = vec![0; 64 * 1024];
            while let Ok(n @ 1..) = out.read(&mut buf) {
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
    }
    let err = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut all = Vec::new();
            let mut buf = [0; 8192];
            while let Ok(n @ 1..) = e.read(&mut buf) {
                all.extend_from_slice(&buf[..n]);
                if all.len() > 256 * 1024 {
                    all.drain(..128 * 1024);
                }
            }
            String::from_utf8_lossy(&all).into_owned()
        })
    });

    let mut stdout = Vec::new();
    let mut result = Ok(());
    loop {
        if let Err(e) = ctx.check() {
            result = Err(e);
            break;
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(chunk) => match on_chunk(&chunk) {
                Ok(true) => stdout.extend_from_slice(&chunk),
                Ok(false) => {}
                Err(e) => {
                    result = Err(e);
                    break;
                }
            },
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    // stdout can close before the program ends, so keep listening for Cancel.
    while result.is_ok() {
        match child.try_wait()? {
            Some(_) => break,
            None => std::thread::sleep(Duration::from_millis(10)),
        }
        result = ctx.check();
    }
    if result.is_err() {
        tree.kill();
    }
    let status = child.wait()?;
    // Helpers that outlived the program would keep stderr open.
    tree.kill();
    let stderr = err.and_then(|t| t.join().ok()).unwrap_or_default();
    result?;
    let code = status.code().unwrap_or(-1);
    if code != 0 {
        tracing::warn!(%name, code, "program failed");
    }
    Ok(Finished { code, stdout, stderr })
}

pub fn run(ctx: &Ctx, cmd: &mut Command, stdin: Option<Vec<u8>>) -> Result<Finished> {
    run_chunks(ctx, cmd, stdin, |_| Ok(true))
}

/// Like `run`, but hands over stdout line by line.
pub fn run_lines(ctx: &Ctx, cmd: &mut Command, mut on_line: impl FnMut(&str)) -> Result<Finished> {
    let mut rest = Vec::new();
    run_chunks(ctx, cmd, None, |chunk| {
        rest.extend_from_slice(chunk);
        while let Some(end) = rest.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = rest.drain(..=end).collect();
            on_line(String::from_utf8_lossy(&line).trim_end());
        }
        Ok(true)
    })
}
