//! Control another computer's RdpGuard over SSH.
//!
//! The client runs Windows' own `ssh.exe`, which starts `rdpguard.exe relay` on the server. The relay
//! forwards request lines to the service pipe there. Both ways a line is `<id> <json>`, so a slow
//! request does not hold up the others. There is no RdpGuard network listener and no crypto of ours.

use crate::ipc::{Request, Response};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::Duration;

/// The command-line argument that starts the server side.
pub const RELAY_ARG: &str = "relay";
/// Holds the password for one `ssh.exe`, which starts this program as its SSH_ASKPASS helper.
pub const ASKPASS_ENV: &str = "RDPGUARD_ASKPASS";
/// The service's own copy: only administrators can run it, and it always matches the running service.
/// Unquoted on purpose (no spaces). Through cmd, which expands the variable even when the server's SSH
/// shell was changed to PowerShell.
const RELAY_COMMAND: &str = r"cmd /c %ProgramData%\RdpGuard\service\rdpguard.exe relay";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const HELLO_TIMEOUT: Duration = Duration::from_secs(30);
const REPLY_TIMEOUT: Duration = Duration::from_secs(150);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- target

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub user: String,
}

impl Target {
    /// `host` is a name or an address, optionally with `:port`. Both fields end up on a command line,
    /// so anything that could read as an option is refused.
    pub fn parse(host: &str, user: &str) -> Result<Target> {
        let host = host.trim().to_ascii_lowercase();
        let (host, port) = match host.split_once(':') {
            // More than one ':' is a bare IPv6 address.
            Some((h, p)) if !p.contains(':') => (h.to_string(), p.parse().ok().filter(|p| *p != 0).context("Invalid port.")?),
            _ => (host, 22),
        };
        let ok = |c: char| c.is_ascii_alphanumeric() || ".-_:%".contains(c);
        if host.is_empty() || host.starts_with('-') || !host.chars().all(ok) {
            bail!("Invalid computer name or address.");
        }
        let user = user.trim();
        if user.is_empty() || user.starts_with('-') || user.chars().any(|c| c.is_control() || c == '"') {
            bail!("Invalid user name.");
        }
        Ok(Target { host, port, user: user.into() })
    }

    /// `host` or `host:port`, as typed.
    pub fn address(&self) -> String {
        if self.port == 22 { self.host.clone() } else { format!("{}:{}", self.host, self.port) }
    }

    /// The name OpenSSH uses for this server in a known_hosts file.
    fn known_name(&self) -> String {
        if self.port == 22 { self.host.clone() } else { format!("[{}]:{}", self.host, self.port) }
    }
}

// ---------------------------------------------------------------- per-user files

fn user_dir() -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
    let dir = PathBuf::from(base).join("RdpGuard");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The last server connected to (never its password).
pub fn last_target() -> Option<Target> {
    serde_json::from_str(&std::fs::read_to_string(user_dir().ok()?.join("remote.json")).ok()?).ok()
}

pub fn remember(t: &Target) -> Result<()> {
    Ok(std::fs::write(user_dir()?.join("remote.json"), serde_json::to_string(t)?)?)
}

// ---------------------------------------------------------------- server identity

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    Known,
    New,
    /// The saved key differs: a reinstalled server, or someone posing as it.
    Changed,
}

#[derive(Debug, Clone)]
pub struct HostKey {
    pub trust: Trust,
    pub fingerprint: String,
    name: String,
    line: String,
}

/// Windows' own OpenSSH tool by full path: this process is elevated, so PATH is not searched.
fn tool(name: &str) -> Result<Command> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let exe = PathBuf::from(root).join(r"System32\OpenSSH").join(name);
    if !exe.is_file() {
        bail!("The Windows OpenSSH Client is not installed ({} is missing).", exe.display());
    }
    let mut c = Command::new(exe);
    c.creation_flags(CREATE_NO_WINDOW);
    Ok(c)
}

/// `SHA256:…` of a public key line.
pub fn fingerprint(key: &str) -> Result<String> {
    let mut child = tool("ssh-keygen.exe")?
        .args(["-l", "-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    // Dropping stdin at the end of the statement is the end of input ssh-keygen waits for.
    child.stdin.take().context("no stdin")?.write_all(format!("{}\n", key.trim()).as_bytes())?;
    let out = child.wait_with_output()?;
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .find(|w| w.starts_with("SHA256:"))
        .map(str::to_string)
        .context("ssh-keygen could not read the server key")
}

fn trust_of(known_hosts: &str, name: &str, line: &str) -> Trust {
    let of_host = |l: &&str| l.split_whitespace().next() == Some(name);
    match known_hosts.lines().find(of_host) {
        None => Trust::New,
        Some(l) if l.split_whitespace().eq(line.split_whitespace()) => Trust::Known,
        Some(_) => Trust::Changed,
    }
}

/// A path as an ssh `-o` value: quoted for spaces, `%` escaped (ssh expands it).
fn known_hosts_option(path: &std::path::Path) -> String {
    format!("UserKnownHostsFile=\"{}\"", path.display().to_string().replace('\\', "/").replace('%', "%%"))
}

/// Ask the server for its key and compare it with the saved one. No password is involved: ssh saves
/// the key to a scratch file and then has no sign-in method left to try. (`ssh-keyscan` would be the
/// obvious tool, but the one in Windows cannot talk to current servers: "unsupported KEX method".)
pub fn host_key(t: &Target) -> Result<HostKey> {
    let scratch = user_dir()?.join(format!("key-{}", uuid::Uuid::new_v4().simple()));
    let out = tool("ssh.exe")?
        .args(["-T", "-F", "none", "-p", &t.port.to_string(), "-l", &t.user])
        .args(["-o", &known_hosts_option(&scratch), "-o", "GlobalKnownHostsFile=none"])
        .args(["-o", "StrictHostKeyChecking=accept-new", "-o", "HashKnownHosts=no", "-o", "HostKeyAlgorithms=ssh-ed25519"])
        .args(["-o", "ConnectTimeout=10", "-o", "BatchMode=yes", "-o", "PreferredAuthentications=none"])
        .args([&t.host, "exit"])
        .stdin(Stdio::null())
        .output()?;
    let text = std::fs::read_to_string(&scratch).unwrap_or_default();
    let _ = std::fs::remove_file(&scratch);
    let key = text.lines().find_map(|l| l.split_once(char::is_whitespace)).map(|(_, key)| key.trim()).with_context(|| {
        let why = String::from_utf8_lossy(&out.stderr);
        format!("No SSH server answered at {}: {}", t.address(), why.lines().last().unwrap_or("").trim())
    })?;
    let name = t.known_name();
    let line = format!("{name} {key}");
    let known = std::fs::read_to_string(user_dir()?.join("known_hosts")).unwrap_or_default();
    Ok(HostKey { trust: trust_of(&known, &name, &line), fingerprint: fingerprint(key)?, name, line })
}

/// Save the key the user approved, replacing an older one of the same server.
pub fn trust(k: &HostKey) -> Result<()> {
    let path = user_dir()?.join("known_hosts");
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<&str> = old.lines().filter(|l| l.split_whitespace().next() != Some(k.name.as_str())).collect();
    lines.push(&k.line);
    Ok(std::fs::write(path, lines.join("\n") + "\n")?)
}

// ---------------------------------------------------------------- client

#[derive(Serialize, Deserialize)]
struct Hello {
    rdpguard_relay: u32,
    version: String,
    computer: String,
}

/// Replies still waited for, by request id. None once the connection is gone.
type Pending = Mutex<Option<HashMap<u64, mpsc::Sender<String>>>>;

/// A live connection. Dropping it ends the SSH session.
pub struct Conn {
    pub target: Target,
    pub computer: String,
    /// RdpGuard version on the server.
    pub version: String,
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    pending: Arc<Pending>,
    next_id: AtomicU64,
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.close();
    }
}

/// Make `c` (an OpenSSH tool) take its password from this program instead of a terminal.
fn use_askpass(c: &mut Command, password: &str) -> Result<()> {
    c.env("SSH_ASKPASS", std::env::current_exe()?).env("SSH_ASKPASS_REQUIRE", "force").env("DISPLAY", "rdpguard");
    c.env(ASKPASS_ENV, password);
    Ok(())
}

/// Sign in and start the relay. An empty password means "use my SSH key". The server's key must
/// already be trusted (`host_key` + `trust`); ssh checks it again before the password is sent.
pub fn connect(t: &Target, password: &str) -> Result<Conn> {
    let mut c = tool("ssh.exe")?;
    // No user config: a proxy or a forwarding set there must not apply here.
    c.args(["-T", "-F", "none", "-p", &t.port.to_string(), "-l", &t.user]);
    for o in [
        known_hosts_option(&user_dir()?.join("known_hosts")).as_str(),
        "GlobalKnownHostsFile=none",
        "StrictHostKeyChecking=yes",
        "HostKeyAlgorithms=ssh-ed25519",
        "ConnectTimeout=10",
        "ServerAliveInterval=5",
        "ServerAliveCountMax=3",
        "ClearAllForwardings=yes",
        "NumberOfPasswordPrompts=1",
    ] {
        c.args(["-o", o]);
    }
    if password.is_empty() {
        c.args(["-o", "BatchMode=yes"]);
    } else {
        c.args(["-o", "PreferredAuthentications=password,keyboard-interactive"]);
        use_askpass(&mut c, password)?;
    }
    c.arg(&t.host).arg(RELAY_COMMAND);
    let conn = start(c, t.clone())?;
    // Fails here, with the reason, when the service on the server is not running.
    conn.call(&Request::Status).context("RdpGuard on the server did not answer")?;
    Ok(conn)
}

/// Run `cmd` (ssh, or a relay directly in demo mode) and wait for the relay's greeting.
pub fn start(mut cmd: Command, target: Target) -> Result<Conn> {
    cmd.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().context("starting ssh")?;
    let stdin = child.stdin.take().context("no stdin")?;
    let stdout = child.stdout.take().context("no stdout")?;
    let mut stderr = child.stderr.take().context("no stderr")?;
    let errors = std::thread::spawn(move || {
        // Keep the start (where ssh says what failed), then drain so ssh never blocks on a full pipe.
        let mut text = Vec::new();
        let _ = (&mut stderr).take(8 * 1024).read_to_end(&mut text);
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        String::from_utf8_lossy(&text).into_owned()
    });
    let pending: Arc<Pending> = Arc::new(Mutex::new(Some(HashMap::new())));
    let (hello_tx, hello_rx) = mpsc::channel();
    let replies = pending.clone();
    std::thread::spawn(move || {
        let mut lines = BufReader::new(stdout).lines().map_while(std::io::Result::ok);
        // The server's shell may print something of its own first.
        let hello = lines.by_ref().take(50).find_map(|l| serde_json::from_str::<Hello>(&l).ok());
        let greeted = hello.is_some();
        let _ = hello_tx.send(hello);
        if greeted {
            for line in lines {
                let Some((id, json)) = line.split_once(' ') else { continue };
                let Ok(id) = id.parse::<u64>() else { continue };
                let waiter = lock(&replies).as_mut().and_then(|p| p.remove(&id));
                if let Some(tx) = waiter {
                    let _ = tx.send(json.to_string());
                }
            }
        }
        // Dropping the senders fails every request still waiting.
        *lock(&replies) = None;
    });
    match hello_rx.recv_timeout(HELLO_TIMEOUT) {
        Ok(Some(h)) => Ok(Conn {
            target,
            computer: h.computer,
            version: h.version,
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            pending,
            next_id: AtomicU64::new(1),
        }),
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            let text = errors.join().unwrap_or_default();
            let text = text.trim();
            bail!("{}", if text.is_empty() { "The server did not answer." } else { text })
        }
    }
}

impl Conn {
    pub fn alive(&self) -> bool {
        lock(&self.pending).is_some()
    }

    /// End the SSH session now; requests still waiting fail.
    pub fn close(&self) {
        let mut child = lock(&self.child);
        let _ = child.kill();
        let _ = child.wait();
    }

    /// Like `ipc::call_ok`, on the server.
    pub fn call(&self, req: &Request) -> Result<Response> {
        let lost = || anyhow!("The connection to {} was lost.", self.target.host);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        lock(&self.pending).as_mut().ok_or_else(lost)?.insert(id, tx);
        let line = format!("{id} {}\n", serde_json::to_string(req)?);
        {
            let mut w = lock(&self.stdin);
            w.write_all(line.as_bytes()).and_then(|()| w.flush()).map_err(|_| lost())?;
        }
        let reply = rx.recv_timeout(REPLY_TIMEOUT).map_err(|e| match e {
            mpsc::RecvTimeoutError::Disconnected => lost(),
            mpsc::RecvTimeoutError::Timeout => {
                if let Some(p) = lock(&self.pending).as_mut() {
                    p.remove(&id);
                }
                anyhow!("The server did not answer in time.")
            }
        })?;
        match serde_json::from_str(&reply).context("The server runs a different RdpGuard version")? {
            Response::Error(e) => bail!(e),
            r => Ok(r),
        }
    }
}

// ---------------------------------------------------------------- server side

fn send_line(out: &Mutex<impl Write>, line: &str) -> std::io::Result<()> {
    let mut o = lock(out);
    writeln!(o, "{line}")?;
    o.flush()
}

/// `rdpguard.exe relay`: serve request lines from `input` until it ends. `exchange` sends one request
/// to the service and returns its reply line.
pub fn relay(
    input: impl BufRead,
    output: impl Write + Send + 'static,
    exchange: impl Fn(&str) -> Result<String> + Send + Sync + 'static,
) -> Result<()> {
    let hello = Hello {
        rdpguard_relay: 1,
        version: crate::VERSION.into(),
        computer: std::env::var("COMPUTERNAME").unwrap_or_default(),
    };
    let out = Arc::new(Mutex::new(output));
    send_line(&out, &serde_json::to_string(&hello)?)?;
    let exchange = Arc::new(exchange);
    let mut workers: Vec<std::thread::JoinHandle<()>> = Vec::new();
    for line in input.lines() {
        let line = line?;
        let Some((id, json)) = line.split_once(' ').filter(|(id, _)| id.parse::<u64>().is_ok()) else { continue };
        let (id, json, out, exchange) = (id.to_string(), json.to_string(), out.clone(), exchange.clone());
        workers.retain(|w| !w.is_finished());
        workers.push(std::thread::spawn(move || {
            let reply = exchange(&json)
                .unwrap_or_else(|e| serde_json::to_string(&Response::Error(format!("{e:#}"))).unwrap_or_default());
            let _ = send_line(&out, &format!("{id} {}", reply.trim()));
        }));
    }
    for w in workers {
        let _ = w.join();
    }
    Ok(())
}

/// `relay` between this process's stdin/stdout and the local service.
pub fn relay_stdio() -> Result<()> {
    relay(std::io::stdin().lock(), std::io::stdout(), |json| {
        crate::ipc::exchange(json).inspect_err(|_| {
            // Service stopped: leave, so this exe (the service's own file) can be replaced by an update.
            if crate::service::query() != crate::service::ServiceStatus::Running {
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_millis(500)); // let the error reach the client
                    std::process::exit(1);
                });
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        let t = |h, u| Target::parse(h, u).map(|t| (t.host, t.port, t.user)).ok();
        assert_eq!(t(" Server ", "admin"), Some(("server".into(), 22, "admin".into())));
        assert_eq!(t("192.168.1.5:2222", r"PC\me"), Some(("192.168.1.5".into(), 2222, r"PC\me".into())));
        assert_eq!(t("fe80::1", "a"), Some(("fe80::1".into(), 22, "a".into())));
        for (h, u) in [("", "a"), ("-oProxyCommand=x", "a"), ("a b", "a"), ("h:0", "a"), ("h:x", "a"), ("h", ""), ("h", "-x"), ("h;x", "a")] {
            assert_eq!(t(h, u), None, "{h} / {u}");
        }
    }

    /// Needs the internet: reads a public server's key and checks ssh accepts it back.
    /// Run: cargo test -p rdpguard-core live_host_key -- --ignored --nocapture
    #[test]
    #[ignore = "connects to github.com"]
    fn live_host_key() {
        let k = host_key(&Target::parse("github.com", "git").unwrap()).unwrap();
        assert_eq!(k.fingerprint, "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU", "GitHub's published key");
        assert_eq!(trust_of(&k.line, &k.name, &k.line), Trust::Known);
    }

    #[test]
    fn a_changed_key_is_never_known() {
        let file = "srv ssh-ed25519 AAAA\n[srv]:2222 ssh-ed25519 BBBB\n";
        assert_eq!(trust_of(file, "srv", "srv ssh-ed25519 AAAA"), Trust::Known);
        assert_eq!(trust_of(file, "srv", "srv ssh-ed25519 CCCC"), Trust::Changed);
        assert_eq!(trust_of(file, "[srv]:2222", "[srv]:2222 ssh-ed25519 AAAA"), Trust::Changed);
        assert_eq!(trust_of(file, "other", "other ssh-ed25519 AAAA"), Trust::New);
    }

    #[test]
    fn relay_answers_by_id_and_reports_errors() {
        #[derive(Clone, Default)]
        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl Write for Buf {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                lock(&self.0).extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let out = Buf::default();
        let input = "7 slow\nnonsense\n8 fast\n9 bad\n".as_bytes();
        relay(input, out.clone(), |j| match j {
            "slow" => {
                std::thread::sleep(Duration::from_millis(300));
                Ok("S\n".into())
            }
            "fast" => Ok("F\n".into()),
            _ => bail!("boom"),
        })
        .unwrap();
        let text = String::from_utf8(lock(&out.0).clone()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(serde_json::from_str::<Hello>(lines[0]).is_ok());
        assert_eq!(lines.len(), 4, "{text}");
        assert_eq!(lines[3], "7 S", "a slow request does not hold up the others");
        assert!(lines.contains(&"8 F"));
        assert!(lines.iter().any(|l| l.starts_with("9 ") && l.contains("boom")));
    }
}
