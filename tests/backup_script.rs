use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

fn script(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

struct Run {
    out: std::process::Output,
    stored: bool,
    restic_calls: String,
}

fn run_backup(tag: &str, dump_body: &str, repo_exists: bool) -> Run {
    run_backup_with(tag, "mariadb-dump", dump_body, repo_exists)
}

fn run_backup_with(tag: &str, dump_name: &str, dump_body: &str, repo_exists: bool) -> Run {
    let dir = std::env::temp_dir().join(format!("pgw-backup-script-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let stored = dir.join("stored.sql");
    let calls = dir.join("calls.log");
    script(&dir, dump_name, dump_body);
    let cat_config = if repo_exists { "exit 0" } else { "exit 1" };
    script(
        &dir,
        "restic",
        &format!(
            "echo \"$@\" >> {calls}\ncase \"$1\" in\n  backup) cat > {stored} ;;\n  cat) {cat_config} ;;\n  *) exit 0 ;;\nesac",
            calls = calls.display(),
            stored = stored.display(),
        ),
    );
    let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
    let out = Command::new(format!("{}/scripts/backup.sh", env!("CARGO_MANIFEST_DIR")))
        .env("PATH", path)
        .env("DUMP_BIN", dir.join(dump_name))
        .env("DB_NAME", "gateway")
        .env("RESTIC_REPOSITORY", "s3:example/none")
        .env("RESTIC_PASSWORD", "x")
        .env("RESTIC_FORGET_ARGS", "--keep-daily 14 --keep-weekly 8")
        .output()
        .unwrap();
    let run = Run {
        out,
        stored: stored.exists(),
        restic_calls: fs::read_to_string(&calls).unwrap_or_default(),
    };
    let _ = fs::remove_dir_all(&dir);
    run
}

const GOOD_DUMP: &str = "echo 'create table t (a int);'; echo '-- Dump completed on now'";

#[test]
fn restic_backup_stores_a_complete_dump() {
    let run = run_backup("good", GOOD_DUMP, true);
    assert!(
        run.out.status.success(),
        "{}",
        String::from_utf8_lossy(&run.out.stderr)
    );
    assert!(run.stored);
}

#[test]
fn restic_backup_never_stores_a_truncated_dump() {
    let run = run_backup("truncated", "echo 'create table t (a int);'; exit 2", true);
    assert!(!run.out.status.success());
    assert!(!run.stored, "a partial dump was handed to restic");
}

#[test]
fn restic_backup_initialises_a_missing_repository() {
    let run = run_backup("init", GOOD_DUMP, false);
    assert!(run.out.status.success());
    assert!(run.restic_calls.lines().any(|l| l == "init"));
    let existing = run_backup("noinit", GOOD_DUMP, true);
    assert!(!existing.restic_calls.lines().any(|l| l == "init"));
}

#[test]
fn restic_backup_applies_the_retention_policy_after_the_snapshot() {
    let run = run_backup("forget", GOOD_DUMP, true);
    let calls: Vec<&str> = run.restic_calls.lines().collect();
    let backup = calls.iter().position(|l| l.starts_with("backup")).unwrap();
    let forget = calls.iter().position(|l| l.starts_with("forget")).unwrap();
    assert!(backup < forget);
    assert!(calls[forget].contains("--keep-daily 14 --keep-weekly 8"));
    assert!(calls[forget].contains("--tag payment-gateway"));
    assert!(calls[backup].contains("--host payment-gateway"));
    assert!(calls[forget].contains("--host payment-gateway"));
}

const MYSQL_DUMP: &str = "case \"$1\" in --help) echo '  --column-statistics Add an ANALYZE TABLE statement'; exit 0 ;; esac
case \" $* \" in *' --column-statistics=0 '*) ;; *) echo \"Unknown table 'COLUMN_STATISTICS' in information_schema (1109)\" >&2; exit 2 ;; esac
echo 'create table t (a int);'; echo '-- Dump completed on now'";

const MARIADB_DUMP: &str = "case \"$1\" in --help) echo '  --single-transaction'; exit 0 ;; esac
case \" $* \" in *' --column-statistics'*) echo \"unknown variable 'column-statistics=0'\" >&2; exit 7 ;; esac
echo 'create table t (a int);'; echo '-- Dump completed on now'";

#[test]
fn mysql_client_dump_of_a_mariadb_server_skips_column_statistics() {
    let run = run_backup_with("mysqldump", "mysqldump", MYSQL_DUMP, true);
    assert!(
        run.out.status.success(),
        "{}",
        String::from_utf8_lossy(&run.out.stderr)
    );
    assert!(run.stored);
}

#[test]
fn mariadb_dump_is_not_given_the_mysql_only_flag() {
    let run = run_backup_with("mariadbdump", "mariadb-dump", MARIADB_DUMP, true);
    assert!(
        run.out.status.success(),
        "{}",
        String::from_utf8_lossy(&run.out.stderr)
    );
    assert!(run.stored);
}

struct FakeGateway {
    url: String,
    requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

fn fake_gateway() -> FakeGateway {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let requests: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let seen = requests.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut buf = vec![0u8; 8192];
            let mut got = 0;
            loop {
                let n = stream.read(&mut buf[got..]).unwrap_or(0);
                got += n;
                let text = String::from_utf8_lossy(&buf[..got]).to_string();
                let complete = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    body.len() >= len
                });
                if n == 0 || complete {
                    break;
                }
            }
            seen.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&buf[..got]).to_string());
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
        }
    });
    FakeGateway { url, requests }
}

fn run_dir_backup(tag: &str, dump_body: &str, env: &[(&str, &str)]) -> std::process::Output {
    let dir = std::env::temp_dir().join(format!("pgw-backup-report-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    script(&dir, "mariadb-dump", dump_body);
    let mut cmd = Command::new(format!("{}/scripts/backup.sh", env!("CARGO_MANIFEST_DIR")));
    cmd.env_remove("GATEWAY_URL")
        .env_remove("GATEWAY_ADMIN_TOKEN")
        .env_remove("RESTIC_REPOSITORY")
        .env("DUMP_BIN", dir.join("mariadb-dump"))
        .env("DB_NAME", "gateway")
        .env("BACKUP_DIR", dir.join("out"));
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    out
}

fn requests_with(fake: &FakeGateway) -> Vec<String> {
    for _ in 0..50 {
        if !fake.requests.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    fake.requests.lock().unwrap().clone()
}

fn body_of(request: &str) -> serde_json::Value {
    serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[test]
fn backup_posts_an_ok_run_with_size_to_the_gateway() {
    let fake = fake_gateway();
    let out = run_dir_backup(
        "ok",
        GOOD_DUMP,
        &[
            ("GATEWAY_URL", &fake.url),
            ("GATEWAY_ADMIN_TOKEN", "tok-marker-1"),
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let reqs = requests_with(&fake);
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].starts_with("POST /admin/ops-runs "));
    assert!(
        reqs[0]
            .to_lowercase()
            .contains("authorization: bearer tok-marker-1")
    );
    let v = body_of(&reqs[0]);
    assert_eq!(v["kind"], "backup");
    assert_eq!(v["status"], "ok");
    assert!(v["size_bytes"].as_u64().unwrap() > 0);
}

#[test]
fn backup_posts_a_failed_run_without_the_token_in_the_detail() {
    let fake = fake_gateway();
    let out = run_dir_backup(
        "failed",
        "echo 'create table t (a int);'; exit 2",
        &[
            ("GATEWAY_URL", &fake.url),
            ("GATEWAY_ADMIN_TOKEN", "tok-marker-2"),
        ],
    );
    assert!(!out.status.success());
    let reqs = requests_with(&fake);
    assert_eq!(reqs.len(), 1);
    let v = body_of(&reqs[0]);
    assert_eq!(v["status"], "failed");
    assert!(v.get("size_bytes").is_none());
    assert!(
        !reqs[0]
            .split_once("\r\n\r\n")
            .unwrap()
            .1
            .contains("tok-marker-2")
    );
}

#[test]
fn backup_reports_nothing_and_still_succeeds_when_the_env_is_unset() {
    let fake = fake_gateway();
    let out = run_dir_backup("unset", GOOD_DUMP, &[]);
    assert!(out.status.success());
    let partial = run_dir_backup("partial", GOOD_DUMP, &[("GATEWAY_URL", &fake.url)]);
    assert!(partial.status.success());
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(fake.requests.lock().unwrap().is_empty());
}

#[test]
fn an_unreachable_gateway_does_not_fail_the_backup() {
    let out = run_dir_backup(
        "down",
        GOOD_DUMP,
        &[
            ("GATEWAY_URL", "http://127.0.0.1:1"),
            ("GATEWAY_ADMIN_TOKEN", "x"),
        ],
    );
    assert!(out.status.success());
}

#[test]
fn report_run_keeps_the_token_off_the_command_line_and_out_of_its_output() {
    let dir = std::env::temp_dir().join(format!("pgw-report-argv-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let argv = dir.join("argv.log");
    let mode = dir.join("mode.log");
    script(
        &dir,
        "curl",
        &format!(
            "echo \"$@\" > {argv}\nwhile [ $# -gt 0 ]; do if [ \"$1\" = --config ]; then stat -c %a \"$2\" > {mode}; cat \"$2\" >> {mode}; fi; shift; done",
            argv = argv.display(),
            mode = mode.display(),
        ),
    );
    let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
    let out = Command::new(format!(
        "{}/scripts/report-run.sh",
        env!("CARGO_MANIFEST_DIR")
    ))
    .args(["backup", "failed", "", "boom tok-marker-9 end"])
    .env("PATH", path)
    .env("GATEWAY_URL", "http://127.0.0.1:1")
    .env("GATEWAY_ADMIN_TOKEN", "tok-marker-9")
    .output()
    .unwrap();
    let argv_text = fs::read_to_string(&argv).unwrap();
    let mode_text = fs::read_to_string(&mode).unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(out.status.success());
    assert!(!argv_text.contains("tok-marker-9"), "{argv_text}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("tok-marker-9"));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("tok-marker-9"));
    assert!(mode_text.starts_with("600\n"), "{mode_text}");
    assert!(mode_text.contains("Bearer tok-marker-9"));
}

#[test]
fn report_run_posts_a_restore_drill_result() {
    let fake = fake_gateway();
    let out = Command::new(format!(
        "{}/scripts/report-run.sh",
        env!("CARGO_MANIFEST_DIR")
    ))
    .args(["restore_drill", "ok", "", "restore drill passed"])
    .env("GATEWAY_URL", &fake.url)
    .env("GATEWAY_ADMIN_TOKEN", "t")
    .output()
    .unwrap();
    assert!(out.status.success());
    let reqs = requests_with(&fake);
    assert_eq!(body_of(&reqs[0])["kind"], "restore_drill");
}
