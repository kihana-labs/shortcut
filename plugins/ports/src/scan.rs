//! Discovers listening TCP sockets and enriches them with process, project, and resource info.
//!
//! Everything shells out to stock macOS tools (`lsof`, `ps`) with numeric output so a full
//! scan stays well under ~150ms, and every parser is a pure function over captured text.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::detect::{self, Detection, Kind};

/// One `(pid, port)` listener merged across IPv4/IPv6 sockets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listener {
    pub pid: u32,
    pub command: String,
    pub port: u16,
    pub addresses: Vec<String>,
}

/// One row of `ps -axo pid=,ppid=,etime=,rss=,pcpu=,comm=`.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcInfo {
    pub pid: u32,
    pub ppid: u32,
    pub elapsed_secs: u64,
    pub rss_kb: u64,
    pub cpu: f32,
    pub exe: String,
}

/// A fully enriched listening port, ready to render.
#[derive(Debug, Clone, PartialEq)]
pub struct PortEntry {
    pub port: u16,
    pub pid: u32,
    pub process: String,
    pub detection: Detection,
    pub addresses: Vec<String>,
    pub exposed: bool,
    pub exe: String,
    pub args: String,
    pub cwd: Option<PathBuf>,
    pub project: Option<Project>,
    pub uptime_secs: Option<u64>,
    /// Resident memory of the process plus all of its descendants.
    pub rss_kb: u64,
    /// CPU of the process plus all of its descendants.
    pub cpu: f32,
    /// Ancestor process names, nearest first (e.g. `["zsh", "login", "Ghostty"]`).
    pub ancestors: Vec<String>,
    /// Nearest ancestor macOS app (e.g. `"Ghostty"`, `"Cursor"`).
    pub launched_from: Option<String>,
}

impl PortEntry {
    /// Stable row identifier used for list items and callbacks.
    pub fn id(&self) -> String {
        format!("{}:{}", self.pid, self.port)
    }

    pub fn kind(&self) -> Kind {
        self.detection.kind
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub name: String,
    pub root: PathBuf,
    pub branch: Option<String>,
}

/// Scans every listening TCP port owned by the current user.
pub fn snapshot() -> Result<Vec<PortEntry>, String> {
    scan(None)
}

/// Scans only listeners bound to `port` (cheap enough for live previews).
pub fn snapshot_port(port: u16) -> Result<Vec<PortEntry>, String> {
    scan(Some(port))
}

fn scan(port: Option<u16>) -> Result<Vec<PortEntry>, String> {
    let filter = match port {
        Some(port) => format!("-iTCP:{port}"),
        None => "-iTCP".to_string(),
    };
    // lsof exits 1 when nothing matches, so only treat a missing binary as an error.
    let raw = run(
        "lsof",
        &["-nP", "+c", "0", &filter, "-sTCP:LISTEN", "-Fpcn"],
    )
    .ok_or_else(|| "could not run lsof".to_string())?;
    let listeners = parse_lsof_listeners(&raw);
    if listeners.is_empty() {
        return Ok(Vec::new());
    }

    let pids: Vec<String> = unique_pids(&listeners).iter().map(u32::to_string).collect();
    let pid_list = pids.join(",");

    let procs = run("ps", &["-axo", "pid=,ppid=,etime=,rss=,pcpu=,comm="])
        .map(|raw| parse_ps_table(&raw))
        .unwrap_or_default();
    let args = run("ps", &["-o", "pid=,args=", "-p", &pid_list])
        .map(|raw| parse_pid_values(&raw))
        .unwrap_or_default();
    let cwds = run("lsof", &["-a", "-nP", "-d", "cwd", "-Fn", "-p", &pid_list])
        .map(|raw| parse_lsof_cwds(&raw))
        .unwrap_or_default();

    let home = std::env::var_os("HOME").map(PathBuf::from);
    Ok(assemble(listeners, &procs, &args, &cwds, home.as_deref()))
}

/// Re-checks that `pid` still listens on `port`, guarding against PID reuse before signaling.
pub fn still_listening(pid: u32, port: u16) -> bool {
    let pid = pid.to_string();
    let port = format!("-iTCP:{port}");
    run(
        "lsof",
        &["-nP", "-a", "-p", &pid, &port, "-sTCP:LISTEN", "-t"],
    )
    .is_some_and(|out| !out.trim().is_empty())
}

/// Best-effort LAN address of this Mac (Wi-Fi first, then Ethernet, then Bonjour name).
pub fn lan_host() -> Option<String> {
    for iface in ["en0", "en1", "en2"] {
        if let Some(ip) = run("ipconfig", &["getifaddr", iface]) {
            let ip = ip.trim();
            if !ip.is_empty() {
                return Some(ip.to_string());
            }
        }
    }
    run("scutil", &["--get", "LocalHostName"])
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .map(|name| format!("{name}.local"))
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn unique_pids(listeners: &[Listener]) -> Vec<u32> {
    let mut seen = HashSet::new();
    listeners
        .iter()
        .map(|l| l.pid)
        .filter(|pid| seen.insert(*pid))
        .collect()
}

/// Joins raw scan output into sorted, enriched entries.
pub fn assemble(
    listeners: Vec<Listener>,
    procs: &HashMap<u32, ProcInfo>,
    args: &HashMap<u32, String>,
    cwds: &HashMap<u32, PathBuf>,
    home: Option<&Path>,
) -> Vec<PortEntry> {
    let children = children_map(procs);
    let mut projects: HashMap<PathBuf, Option<Project>> = HashMap::new();

    let mut entries: Vec<PortEntry> = listeners
        .into_iter()
        .map(|listener| {
            let proc_info = procs.get(&listener.pid);
            let exe = proc_info.map(|p| p.exe.clone()).unwrap_or_default();
            let args = args.get(&listener.pid).cloned().unwrap_or_default();
            let detection = detect::detect(&listener.command, &exe, &args, listener.port);
            let cwd = cwds
                .get(&listener.pid)
                .filter(|cwd| is_meaningful_cwd(cwd, home))
                .cloned();
            let project = match (&cwd, detection.kind) {
                (Some(cwd), Kind::Web | Kind::Service | Kind::Database)
                    if !is_library_path(cwd) =>
                {
                    projects
                        .entry(cwd.clone())
                        .or_insert_with(|| find_project(cwd, home))
                        .clone()
                }
                _ => None,
            };
            let (rss_kb, cpu) = tree_usage(listener.pid, procs, &children);
            let ancestors = ancestor_names(listener.pid, procs);
            let launched_from = launching_app(listener.pid, procs);
            let exposed = listener.addresses.iter().any(|a| !is_loopback(a));

            PortEntry {
                port: listener.port,
                pid: listener.pid,
                process: listener.command,
                detection,
                exposed,
                addresses: listener.addresses,
                exe,
                args,
                cwd,
                project,
                uptime_secs: proc_info.map(|p| p.elapsed_secs),
                rss_kb,
                cpu,
                ancestors,
                launched_from,
            }
        })
        .collect();

    entries.sort_by(|a, b| {
        a.kind()
            .group_rank()
            .cmp(&b.kind().group_rank())
            .then(a.port.cmp(&b.port))
            .then(a.pid.cmp(&b.pid))
    });
    entries
}

/// Parses `lsof -Fpcn` output, merging IPv4/IPv6 sockets of the same `(pid, port)`.
pub fn parse_lsof_listeners(raw: &str) -> Vec<Listener> {
    let mut merged: BTreeMap<(u32, u16), Listener> = BTreeMap::new();
    let mut pid: Option<u32> = None;
    let mut command = String::new();

    for line in raw.lines() {
        let Some((tag, value)) = split_field(line) else {
            continue;
        };
        match tag {
            'p' => {
                pid = value.parse().ok();
                command.clear();
            }
            'c' => command = value.to_string(),
            'n' => {
                let Some(pid) = pid else { continue };
                let Some((host, port)) = split_host_port(value) else {
                    continue;
                };
                let entry = merged.entry((pid, port)).or_insert_with(|| Listener {
                    pid,
                    command: command.clone(),
                    port,
                    addresses: Vec::new(),
                });
                let host = host.to_string();
                if !entry.addresses.contains(&host) {
                    entry.addresses.push(host);
                }
            }
            _ => {}
        }
    }

    merged.into_values().collect()
}

/// Parses `lsof -d cwd -Fn` output into a `pid → cwd` map.
pub fn parse_lsof_cwds(raw: &str) -> HashMap<u32, PathBuf> {
    let mut map = HashMap::new();
    let mut pid: Option<u32> = None;
    for line in raw.lines() {
        match split_field(line) {
            Some(('p', value)) => pid = value.parse().ok(),
            Some(('n', value)) => {
                if let Some(pid) = pid {
                    map.insert(pid, PathBuf::from(value));
                }
            }
            _ => {}
        }
    }
    map
}

/// Parses `ps -axo pid=,ppid=,etime=,rss=,pcpu=,comm=` (the executable path may contain spaces).
pub fn parse_ps_table(raw: &str) -> HashMap<u32, ProcInfo> {
    let mut map = HashMap::new();
    for line in raw.lines() {
        let mut rest = line.trim_start();
        let mut fields = [""; 5];
        let mut ok = true;
        for field in &mut fields {
            let Some((head, tail)) = split_word(rest) else {
                ok = false;
                break;
            };
            *field = head;
            rest = tail;
        }
        if !ok {
            continue;
        }
        let (Ok(pid), Ok(ppid)) = (fields[0].parse::<u32>(), fields[1].parse::<u32>()) else {
            continue;
        };
        map.insert(
            pid,
            ProcInfo {
                pid,
                ppid,
                elapsed_secs: parse_etime(fields[2]).unwrap_or(0),
                rss_kb: fields[3].parse().unwrap_or(0),
                cpu: fields[4].parse().unwrap_or(0.0),
                exe: rest.trim().to_string(),
            },
        );
    }
    map
}

/// Parses `ps -o pid=,<value>=` output into a `pid → value` map.
pub fn parse_pid_values(raw: &str) -> HashMap<u32, String> {
    raw.lines()
        .filter_map(|line| {
            let (pid, rest) = split_word(line.trim_start())?;
            Some((pid.parse().ok()?, rest.trim().to_string()))
        })
        .collect()
}

/// Parses `ps` elapsed time: `[[dd-]hh:]mm:ss`.
pub fn parse_etime(raw: &str) -> Option<u64> {
    let (days, clock) = match raw.split_once('-') {
        Some((d, rest)) => (d.parse::<u64>().ok()?, rest),
        None => (0, raw),
    };
    let parts: Vec<u64> = clock
        .split(':')
        .map(|p| p.parse::<u64>().ok())
        .collect::<Option<_>>()?;
    let (h, m, s) = match parts.as_slice() {
        [m, s] => (0, *m, *s),
        [h, m, s] => (*h, *m, *s),
        _ => return None,
    };
    Some(days * 86_400 + h * 3_600 + m * 60 + s)
}

fn split_field(line: &str) -> Option<(char, &str)> {
    let mut chars = line.chars();
    let tag = chars.next()?;
    Some((tag, chars.as_str()))
}

fn split_word(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    match s.find(char::is_whitespace) {
        Some(idx) => Some((&s[..idx], &s[idx..])),
        None => Some((s, "")),
    }
}

/// Splits `127.0.0.1:3000`, `*:5000`, or `[::1]:8080` into host and port.
fn split_host_port(value: &str) -> Option<(&str, u16)> {
    let (host, port) = value.rsplit_once(':')?;
    let port = port.parse().ok()?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    Some((host, port))
}

pub fn is_loopback(host: &str) -> bool {
    host == "::1" || host == "localhost" || host.starts_with("127.")
}

fn is_meaningful_cwd(cwd: &Path, home: Option<&Path>) -> bool {
    cwd != Path::new("/") && Some(cwd) != home
}

/// App support / container data folders are never a user's project.
fn is_library_path(path: &Path) -> bool {
    path.components().any(|c| c.as_os_str() == "Library")
}

fn children_map(procs: &HashMap<u32, ProcInfo>) -> HashMap<u32, Vec<u32>> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for proc_info in procs.values() {
        if proc_info.pid != proc_info.ppid {
            children
                .entry(proc_info.ppid)
                .or_default()
                .push(proc_info.pid);
        }
    }
    children
}

fn tree_usage(
    root: u32,
    procs: &HashMap<u32, ProcInfo>,
    children: &HashMap<u32, Vec<u32>>,
) -> (u64, f32) {
    let mut rss = 0;
    let mut cpu = 0.0;
    let mut seen = HashSet::new();
    let mut stack = vec![root];
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) {
            continue;
        }
        if let Some(info) = procs.get(&pid) {
            rss += info.rss_kb;
            cpu += info.cpu;
        }
        if let Some(kids) = children.get(&pid) {
            stack.extend(kids);
        }
    }
    (rss, cpu)
}

fn parent_chain(pid: u32, procs: &HashMap<u32, ProcInfo>) -> Vec<&ProcInfo> {
    let mut chain = Vec::new();
    let mut seen = HashSet::from([pid]);
    let mut current = procs.get(&pid).map(|p| p.ppid);
    while let Some(ppid) = current {
        if ppid <= 1 || !seen.insert(ppid) || chain.len() >= 12 {
            break;
        }
        let Some(info) = procs.get(&ppid) else { break };
        chain.push(info);
        current = Some(info.ppid);
    }
    chain
}

fn ancestor_names(pid: u32, procs: &HashMap<u32, ProcInfo>) -> Vec<String> {
    parent_chain(pid, procs)
        .into_iter()
        .take(4)
        .map(|p| display_process_name(&p.exe))
        .collect()
}

fn launching_app(pid: u32, procs: &HashMap<u32, ProcInfo>) -> Option<String> {
    parent_chain(pid, procs)
        .into_iter()
        .find_map(|p| detect::app_bundle_name(&p.exe))
}

/// `"/bin/zsh"` → `"zsh"`, `"-zsh"` (login shell) → `"zsh"`, `".../Ghostty.app/..."` → `"Ghostty"`.
fn display_process_name(exe: &str) -> String {
    if let Some(app) = detect::app_bundle_name(exe) {
        return app;
    }
    exe.rsplit('/')
        .next()
        .unwrap_or(exe)
        .trim_start_matches('-')
        .to_string()
}

/// Nearest directory carrying a project marker, named from `package.json` when available.
pub fn find_project(cwd: &Path, home: Option<&Path>) -> Option<Project> {
    const MARKERS: &[&str] = &[
        "package.json",
        "Cargo.toml",
        "pyproject.toml",
        "go.mod",
        "Gemfile",
        "composer.json",
        "mix.exs",
        "pom.xml",
        "build.gradle",
        "deno.json",
        ".git",
    ];

    let root = cwd
        .ancestors()
        .take_while(|dir| Some(*dir) != home && *dir != Path::new("/"))
        .find(|dir| MARKERS.iter().any(|m| dir.join(m).exists()))
        .unwrap_or(cwd);

    let name = package_name(root)
        .or_else(|| root.file_name().map(|n| n.to_string_lossy().into_owned()))?;
    Some(Project {
        name,
        root: root.to_path_buf(),
        branch: git_branch(root),
    })
}

fn package_name(root: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(root.join("package.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&raw).ok()?;
    json.get("name")?
        .as_str()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
}

/// Reads the current branch straight from `.git/HEAD` (supports worktrees) without spawning git.
pub fn git_branch(start: &Path) -> Option<String> {
    for dir in start.ancestors() {
        let dot_git = dir.join(".git");
        let git_dir = if dot_git.is_dir() {
            dot_git
        } else if dot_git.is_file() {
            let pointer = std::fs::read_to_string(&dot_git).ok()?;
            let target = pointer.trim().strip_prefix("gitdir:")?.trim();
            let target = PathBuf::from(target);
            if target.is_absolute() {
                target
            } else {
                dir.join(target)
            }
        } else {
            continue;
        };
        let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
        let head = head.trim();
        return match head.strip_prefix("ref: ") {
            Some(reference) => Some(
                reference
                    .strip_prefix("refs/heads/")
                    .unwrap_or(reference)
                    .to_string(),
            ),
            None => Some(head.chars().take(7).collect()),
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const LSOF: &str = "p987\ncControlCenter\nf14\nn*:7000\nf15\nn*:7000\nf16\nn*:5000\n\
p4242\ncnode\nf21\nn127.0.0.1:5173\nf22\nn[::1]:5173\np77\ncpostgres\nf5\nn[::1]:5432\nf6\nn127.0.0.1:5432\n";

    #[test]
    fn parses_and_merges_lsof_listeners() {
        let listeners = parse_lsof_listeners(LSOF);
        assert_eq!(listeners.len(), 4);
        let vite = listeners.iter().find(|l| l.port == 5173).unwrap();
        assert_eq!(vite.pid, 4242);
        assert_eq!(vite.command, "node");
        assert_eq!(vite.addresses, vec!["127.0.0.1", "::1"]);
        let airplay = listeners.iter().find(|l| l.port == 7000).unwrap();
        assert_eq!(airplay.addresses, vec!["*"]);
    }

    #[test]
    fn parses_ps_rows_with_spaces_in_executable_path() {
        let raw = "  1     0 04-01:31:00  12000   0.0 /sbin/launchd\n\
 4242   900       47:05 145000   1.5 /opt/homebrew/bin/node\n\
  900   800    02:13:00   3000   0.0 -zsh\n\
  800     1    02:13:01  90000   2.0 /Applications/Ghostty.app/Contents/MacOS/ghostty\n\
 4300  4242       47:01  10000   0.5 /Users/me/Library/Application Support/esbuild\n";
        let procs = parse_ps_table(raw);
        assert_eq!(procs.len(), 5);
        assert_eq!(procs[&4242].elapsed_secs, 47 * 60 + 5);
        assert_eq!(
            procs[&4300].exe,
            "/Users/me/Library/Application Support/esbuild"
        );

        let children = children_map(&procs);
        let (rss, cpu) = tree_usage(4242, &procs, &children);
        assert_eq!(rss, 155_000);
        assert!((cpu - 2.0).abs() < f32::EPSILON);
        assert_eq!(ancestor_names(4242, &procs), vec!["zsh", "Ghostty"]);
        assert_eq!(launching_app(4242, &procs).as_deref(), Some("Ghostty"));
    }

    #[test]
    fn parses_elapsed_time_formats() {
        assert_eq!(parse_etime("00:05"), Some(5));
        assert_eq!(parse_etime("47:05"), Some(2825));
        assert_eq!(parse_etime("02:13:00"), Some(7980));
        assert_eq!(parse_etime("3-01:00:00"), Some(3 * 86_400 + 3600));
        assert_eq!(parse_etime("bogus"), None);
    }

    #[test]
    fn parses_cwds_and_args() {
        let cwds = parse_lsof_cwds("p4242\nfcwd\nn/Users/me/dev/web\np77\nfcwd\nn/\n");
        assert_eq!(cwds[&4242], PathBuf::from("/Users/me/dev/web"));
        let args = parse_pid_values(" 4242 node /x/node_modules/.bin/vite --port 5173\n");
        assert_eq!(args[&4242], "node /x/node_modules/.bin/vite --port 5173");
    }

    #[test]
    fn assembles_sorted_entries_with_projects_and_exposure() {
        let dir = std::env::temp_dir().join(format!("ports-test-{}", std::process::id()));
        let app_dir = dir.join("acme").join("apps").join("web");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::write(app_dir.join("package.json"), r#"{"name":"@acme/web"}"#).unwrap();
        std::fs::create_dir_all(dir.join("acme").join(".git")).unwrap();
        std::fs::write(
            dir.join("acme").join(".git").join("HEAD"),
            "ref: refs/heads/feat/ports\n",
        )
        .unwrap();

        let listeners = parse_lsof_listeners(LSOF);
        let procs = parse_ps_table(
            "987 1 1-00:00:00 20000 0.1 /System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter\n\
4242 1 10:00 140000 0.4 /opt/homebrew/bin/node\n\
77 1 2:00:00 30000 0.0 /opt/homebrew/opt/postgresql@16/bin/postgres\n",
        );
        let args = HashMap::from([
            (
                4242,
                format!("node {}/node_modules/.bin/vite", app_dir.display()),
            ),
            (
                77,
                "/opt/homebrew/opt/postgresql@16/bin/postgres -D /x".to_string(),
            ),
        ]);
        let cwds = HashMap::from([(4242, app_dir.clone()), (77, PathBuf::from("/"))]);

        let entries = assemble(listeners, &procs, &args, &cwds, None);
        let ports: Vec<u16> = entries.iter().map(|e| e.port).collect();
        assert_eq!(ports, vec![5173, 5432, 5000, 7000]);

        let vite = &entries[0];
        assert_eq!(vite.detection.label, "Vite");
        assert!(!vite.exposed);
        let project = vite.project.as_ref().unwrap();
        assert_eq!(project.name, "@acme/web");
        assert_eq!(project.branch.as_deref(), Some("feat/ports"));

        assert_eq!(entries[1].detection.label, "PostgreSQL");
        assert!(entries[1].cwd.is_none());
        assert_eq!(entries[2].kind(), Kind::System);
        assert!(entries[2].exposed);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
