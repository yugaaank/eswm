use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

pub fn start() -> mpsc::SyncSender<()> {
    let (tx, rx) = mpsc::sync_channel(1);
    let dir = crate::log_dir();
    let result = std::thread::Builder::new()
        .name("eswm-watchdog".into())
        .spawn(move || {
            monitor(rx, Duration::from_secs(5), || {
                if let Err(err) = capture(&dir) {
                    tracing::warn!("stall report failed: {err}");
                }
            });
        });
    if let Err(err) = result {
        tracing::warn!("watchdog unavailable: {err}");
    }
    tx
}

fn capture(dir: &Path) -> io::Result<()> {
    let pid = std::process::id();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let path = dir.join(format!("stall-{stamp}-{pid}.log"));
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    writeln!(file, "eswm main thread {pid}, Unix time {stamp}")?;
    for name in ["wchan", "syscall", "stat"] {
        match fs::read_to_string(format!("/proc/{pid}/task/{pid}/{name}")) {
            Ok(value) => writeln!(file, "{name}: {value}")?,
            Err(err) => writeln!(file, "{name}: {err}")?,
        }
    }
    file.sync_all()?;
    File::open(dir)?.sync_all()?;
    writeln!(file, "Main stack")?;
    if let Err(err) = stack(&mut file, pid) {
        writeln!(file, "eu-stack: {err}")?;
    }
    file.sync_all()?;
    writeln!(file, "GPU")?;
    let status = Command::new("/usr/bin/timeout")
        .args([
            "-s",
            "KILL",
            "3",
            "/usr/bin/nvidia-smi",
            "--query-gpu=name,memory.used,memory.total,utilization.gpu,pstate",
            "--format=csv",
        ])
        .stdout(file.try_clone()?)
        .stderr(file.try_clone()?)
        .status();
    writeln!(file, "GPU probe: {status:?}")?;
    file.sync_all()
}

fn stack(file: &mut File, pid: u32) -> io::Result<()> {
    // Make the photographer wait until Yama hands over the press pass.
    let mut helper = Command::new("/bin/sh")
        .args([
            "-c",
            "read -r go && exec /usr/bin/timeout -s KILL 4 /usr/bin/eu-stack -1 -m -b -p \"$1\"",
            "stack",
            &pid.to_string(),
        ])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(file.try_clone()?)
        .stderr(file.try_clone()?)
        .spawn()?;
    // SAFETY: scalar Linux prctl arguments. Only this child and its descendants may trace us.
    let granted =
        unsafe { libc::prctl(libc::PR_SET_PTRACER, helper.id() as libc::c_ulong, 0, 0, 0) } == 0;
    if granted {
        let _ = helper.stdin.take().unwrap().write_all(b"go\n");
    }
    let status = helper.wait();
    // SAFETY: zero removes the temporary Yama exception.
    if granted {
        unsafe {
            libc::prctl(libc::PR_SET_PTRACER, 0, 0, 0, 0);
        }
    }
    writeln!(file, "Stack probe: {}", status?)
}

fn monitor(rx: Receiver<()>, timeout: Duration, mut capture: impl FnMut()) {
    while rx.recv().is_ok() {
        loop {
            match rx.recv_timeout(timeout) {
                Ok(()) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    capture();
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "requires NVIDIA metrics and eu-stack access to this test process"]
    fn capture_stall() {
        let dir = std::env::temp_dir().join(format!("eswm-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(()).unwrap();
        let mut sender = Some(tx);
        monitor(rx, Duration::from_millis(20), || {
            capture(&dir).unwrap();
            sender.take();
        });
        let path = std::fs::read_dir(&dir)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let log = std::fs::read_to_string(&path).unwrap();
        assert!(
            log.contains("\n#0") && log.contains("memory.used") && log.contains("wchan"),
            "{log}"
        );
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
    use super::*;

    #[test]
    fn reports_once_per_stall() {
        let (tx, rx) = mpsc::sync_channel(1);
        let (report, reports) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            monitor(rx, Duration::from_millis(10), || report.send(()).unwrap())
        });
        for _ in 0..2 {
            tx.send(()).unwrap();
            reports.recv_timeout(Duration::from_secs(1)).unwrap();
            assert_eq!(
                reports.recv_timeout(Duration::from_millis(40)),
                Err(RecvTimeoutError::Timeout)
            );
        }
        drop(tx);
        worker.join().unwrap();
    }
}
