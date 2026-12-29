//! SFTP against the shared Docker `target` host: round trips with content
//! hashes, recursive transfers, cancel, conflicts, and a stalled terminal
//! not blocking a transfer. Skipped unless TERMPEEK_TEST_TARGET_PORT is set.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use termpeek_core::*;

macro_rules! env_or_skip {
    () => {
        match Env::get() {
            Some(e) => e,
            None => return,
        }
    };
}

fn manager() -> TransferManager {
    TransferManager::new(Arc::new(|_: &TransferStatus| {}))
}

async fn remote_sha(conn: &Connection, path: &str) -> String {
    let (out, status) = conn
        .exec_capture(&format!("sha256sum '{path}'"), 4096)
        .await
        .unwrap();
    assert_eq!(status, Some(0), "{}", String::from_utf8_lossy(&out));
    String::from_utf8_lossy(&out)
        .split_whitespace()
        .next()
        .unwrap()
        .to_string()
}

async fn sh(conn: &Connection, cmd: &str) -> String {
    let (out, status) = conn.exec_capture(cmd, 1 << 20).await.unwrap();
    assert_eq!(status, Some(0), "{cmd}: {}", String::from_utf8_lossy(&out));
    String::from_utf8_lossy(&out).into_owned()
}

fn unique(prefix: &str) -> String {
    format!(
        "/tmp/{prefix}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

async fn wait_done(mgr: &TransferManager, id: &str) -> TransferStatus {
    tokio::time::timeout(Duration::from_secs(60), mgr.wait(id))
        .await
        .expect("transfer timed out")
        .expect("transfer known")
}

#[tokio::test(flavor = "multi_thread")]
async fn list_upload_download_rename_delete_round_trip() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let Some(conn) = target_conn(&env, dir.path()).await else {
        return;
    };
    let sftp = conn.sftp().await.unwrap();
    // Same session on the second call.
    assert!(Arc::ptr_eq(&sftp, &conn.sftp().await.unwrap()));
    assert_eq!(sftp.canonicalize(".").await.unwrap(), "/home/tester");

    let base = unique("termpeek-rt");
    sftp.mkdir(&base).await.unwrap();
    assert!(sftp.mkdir(&base).await.is_err());

    let local = tempfile::tempdir().unwrap();
    let data = pseudo_random(1_500_000, 7);
    let src = local.path().join("a.bin");
    std::fs::write(&src, &data).unwrap();

    let mgr = manager();
    let ids = mgr
        .upload(sftp.clone(), vec![src.clone()], base.clone())
        .unwrap();
    let st = wait_done(&mgr, &ids[0]).await;
    assert_eq!(st.state, TransferState::Done, "{st:?}");
    assert_eq!(st.bytes_done, data.len() as u64);
    assert_eq!(st.bytes_total, Some(data.len() as u64));

    let l = sftp.list(&base).await.unwrap();
    assert_eq!(l.path, base);
    assert!(!l.truncated);
    let e = l.entries.iter().find(|e| e.name == "a.bin").unwrap();
    assert_eq!(e.kind, FileKind::File);
    assert_eq!(e.size, data.len() as u64);
    assert!(e.modified.is_some() && e.mode.is_some());
    // No temporary files left behind.
    assert_eq!(l.entries.len(), 1, "{:?}", l.entries);
    assert_eq!(
        remote_sha(&conn, &format!("{base}/a.bin")).await,
        sha256_hex(&data)
    );

    sftp.rename(&format!("{base}/a.bin"), &format!("{base}/b.bin"))
        .await
        .unwrap();
    let st = sftp.stat(&format!("{base}/b.bin")).await.unwrap();
    assert_eq!(st.size, data.len() as u64);
    assert!(sftp.stat(&format!("{base}/a.bin")).await.is_err());

    // Server mode with exec + setuid bits must not survive the download.
    sh(&conn, &format!("chmod 4755 '{base}/b.bin'")).await;
    let dl = tempfile::tempdir().unwrap();
    let ids = mgr
        .download(
            sftp.clone(),
            vec![format!("{base}/b.bin")],
            dl.path().into(),
        )
        .unwrap();
    let st = wait_done(&mgr, &ids[0]).await;
    assert_eq!(st.state, TransferState::Done, "{st:?}");
    let got = std::fs::read(dl.path().join("b.bin")).unwrap();
    assert_eq!(sha256_hex(&got), sha256_hex(&data));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(dl.path().join("b.bin"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(m & 0o7111, 0, "{m:o}");
    }
    assert_eq!(std::fs::read_dir(dl.path()).unwrap().count(), 1);

    // Non-recursive delete of a non-empty folder fails; file then folder works.
    assert!(sftp.remove(&base, false).await.is_err());
    sftp.remove(&format!("{base}/b.bin"), false).await.unwrap();
    sftp.remove(&base, false).await.unwrap();
    assert!(sftp.stat(&base).await.is_err());

    // Truncation flag.
    let many = unique("termpeek-many");
    sh(
        &conn,
        &format!("mkdir {many} && cd {many} && touch $(seq 1 30)"),
    )
    .await;
    let l = sftp.list_bounded(&many, 10).await.unwrap();
    assert!(l.truncated);
    assert_eq!(l.entries.len(), 10);
    sftp.remove(&many, true).await.unwrap();
    conn.disconnect().await.unwrap();
}

fn local_tree(root: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((d, rel)) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().to_string_lossy().into_owned();
            let r = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            let m = std::fs::symlink_metadata(e.path()).unwrap();
            if m.is_dir() {
                out.push((r.clone(), "dir".into()));
                stack.push((e.path(), r));
            } else if m.is_file() {
                out.push((r, sha256_hex(&std::fs::read(e.path()).unwrap())));
            } else {
                out.push((r, "link".into()));
            }
        }
    }
    out.sort();
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn recursive_upload_download_and_delete() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let Some(conn) = target_conn(&env, dir.path()).await else {
        return;
    };
    let sftp = conn.sftp().await.unwrap();
    let base = unique("termpeek-tree");
    sftp.mkdir(&base).await.unwrap();

    let local = tempfile::tempdir().unwrap();
    let tree = local.path().join("proj");
    std::fs::create_dir_all(tree.join("src/deep/er")).unwrap();
    std::fs::create_dir_all(tree.join("empty")).unwrap();
    std::fs::write(tree.join("README"), pseudo_random(1000, 1)).unwrap();
    std::fs::write(tree.join("src/main.rs"), pseudo_random(200_000, 2)).unwrap();
    std::fs::write(tree.join("src/deep/er/x.bin"), pseudo_random(700_001, 3)).unwrap();
    std::fs::write(local.path().join("secret.txt"), b"outside").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(local.path().join("secret.txt"), tree.join("leak")).unwrap();
        std::os::unix::fs::symlink(tree.join("README"), tree.join("src/readme-link")).unwrap();
    }

    let mgr = manager();
    let ids = mgr
        .upload(sftp.clone(), vec![tree.clone()], base.clone())
        .unwrap();
    let st = wait_done(&mgr, &ids[0]).await;
    assert_eq!(st.state, TransferState::Done, "{st:?}");
    #[cfg(unix)]
    {
        assert!(st.skipped.iter().any(|s| s.path == "leak"), "{st:?}");
        assert!(sftp.lstat(&format!("{base}/proj/leak")).await.is_err());
    }
    for f in ["README", "src/main.rs", "src/deep/er/x.bin"] {
        assert_eq!(
            remote_sha(&conn, &format!("{base}/proj/{f}")).await,
            sha256_hex(&std::fs::read(tree.join(f)).unwrap()),
            "{f}"
        );
    }
    assert_eq!(
        sftp.stat(&format!("{base}/proj/empty")).await.unwrap().kind,
        FileKind::Dir
    );

    // Server-side symlinks inside the tree: never followed on download.
    let keep = unique("termpeek-keep");
    sh(
        &conn,
        &format!(
            "mkdir {keep} && echo keep > {keep}/k && ln -s /etc/passwd {base}/proj/passwd \
             && ln -s {keep} {base}/proj/keepdir"
        ),
    )
    .await;

    let dl = tempfile::tempdir().unwrap();
    let ids = mgr
        .download(sftp.clone(), vec![format!("{base}/proj")], dl.path().into())
        .unwrap();
    let st = wait_done(&mgr, &ids[0]).await;
    assert_eq!(st.state, TransferState::Done, "{st:?}");
    let skipped: Vec<&str> = st.skipped.iter().map(|s| s.path.as_str()).collect();
    assert!(
        skipped.contains(&"passwd") && skipped.contains(&"keepdir"),
        "{skipped:?}"
    );
    let mut want = local_tree(&tree);
    want.retain(|(p, _)| p != "leak");
    #[cfg(unix)]
    {
        // The in-tree file link was uploaded as a regular file.
        for w in want.iter_mut() {
            if w.0 == "src/readme-link" {
                w.1 = sha256_hex(&std::fs::read(tree.join("README")).unwrap());
            }
        }
    }
    want.sort();
    assert_eq!(local_tree(&dl.path().join("proj")), want);

    // Recursive delete removes the link, not what it points to.
    sftp.remove(&base, true).await.unwrap();
    assert!(sftp.stat(&base).await.is_err());
    assert_eq!(sh(&conn, &format!("cat {keep}/k")).await.trim(), "keep");
    sftp.remove(&keep, true).await.unwrap();
    conn.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_mid_transfer_leaves_no_partial_files() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let Some(conn) = target_conn(&env, dir.path()).await else {
        return;
    };
    let sftp = conn.sftp().await.unwrap();
    let base = unique("termpeek-cancel");
    sh(
        &conn,
        &format!("mkdir {base} && head -c 400000000 /dev/zero > {base}/big"),
    )
    .await;

    let mgr = manager();
    let dl = tempfile::tempdir().unwrap();
    let ids = mgr
        .download(sftp.clone(), vec![format!("{base}/big")], dl.path().into())
        .unwrap();
    let id = ids[0].clone();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let s = mgr.status(&id).unwrap();
        if s.bytes_done > 1_000_000 {
            break;
        }
        assert!(!s.state.is_final(), "{s:?}");
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    mgr.cancel(&id).unwrap();
    let st = wait_done(&mgr, &id).await;
    assert_eq!(st.state, TransferState::Cancelled);
    assert!(st.bytes_done < 400_000_000);
    assert_eq!(
        std::fs::read_dir(dl.path()).unwrap().count(),
        0,
        "partial file left"
    );

    // Upload cancel: no temporary file remains on the server.
    let local = tempfile::tempdir().unwrap();
    let src = local.path().join("up.bin");
    std::fs::write(&src, vec![0u8; 150_000_000]).unwrap();
    let ids = mgr.upload(sftp.clone(), vec![src], base.clone()).unwrap();
    let id = ids[0].clone();
    loop {
        let s = mgr.status(&id).unwrap();
        if s.bytes_done > 1_000_000 {
            break;
        }
        assert!(!s.state.is_final(), "{s:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    mgr.cancel(&id).unwrap();
    assert_eq!(wait_done(&mgr, &id).await.state, TransferState::Cancelled);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let names: Vec<String> = sftp
        .list(&base)
        .await
        .unwrap()
        .entries
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names, vec!["big".to_string()]);
    sftp.remove(&base, true).await.unwrap();
    conn.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn conflict_flow_overwrite_skip_rename() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let Some(conn) = target_conn(&env, dir.path()).await else {
        return;
    };
    let sftp = conn.sftp().await.unwrap();
    let base = unique("termpeek-conflict");
    sftp.mkdir(&base).await.unwrap();
    let local = tempfile::tempdir().unwrap();
    let src = local.path().join("x.txt");
    std::fs::write(&src, b"version one").unwrap();
    let mgr = manager();

    let id = mgr
        .upload(sftp.clone(), vec![src.clone()], base.clone())
        .unwrap()[0]
        .clone();
    assert_eq!(wait_done(&mgr, &id).await.state, TransferState::Done);

    // Skip.
    let id = mgr
        .upload(sftp.clone(), vec![src.clone()], base.clone())
        .unwrap()[0]
        .clone();
    let s = mgr.wait_for(&id, TransferState::Conflict).await.unwrap();
    assert_eq!(s.state, TransferState::Conflict);
    assert_eq!(s.conflict_name.as_deref(), Some("x.txt"));
    assert!(mgr.resolve("not-an-id", ConflictChoice::Skip).is_err());
    mgr.resolve(&id, ConflictChoice::Skip).unwrap();
    assert_eq!(wait_done(&mgr, &id).await.state, TransferState::Skipped);

    // Rename.
    std::fs::write(&src, b"version two").unwrap();
    let id = mgr
        .upload(sftp.clone(), vec![src.clone()], base.clone())
        .unwrap()[0]
        .clone();
    mgr.wait_for(&id, TransferState::Conflict).await.unwrap();
    mgr.resolve(&id, ConflictChoice::Rename).unwrap();
    assert_eq!(wait_done(&mgr, &id).await.state, TransferState::Done);
    assert_eq!(
        sh(&conn, &format!("cat '{base}/x (1).txt'")).await,
        "version two"
    );
    assert_eq!(
        sh(&conn, &format!("cat '{base}/x.txt'")).await,
        "version one"
    );

    // Overwrite.
    std::fs::write(&src, b"version three").unwrap();
    let id = mgr
        .upload(sftp.clone(), vec![src.clone()], base.clone())
        .unwrap()[0]
        .clone();
    mgr.wait_for(&id, TransferState::Conflict).await.unwrap();
    assert!(mgr.resolve(&id, ConflictChoice::Overwrite).is_ok());
    assert_eq!(wait_done(&mgr, &id).await.state, TransferState::Done);
    assert_eq!(
        sh(&conn, &format!("cat '{base}/x.txt'")).await,
        "version three"
    );

    // Download conflicts.
    let dl = tempfile::tempdir().unwrap();
    std::fs::write(dl.path().join("x.txt"), b"local").unwrap();
    let remote = format!("{base}/x.txt");
    let id = mgr
        .download(sftp.clone(), vec![remote.clone()], dl.path().into())
        .unwrap()[0]
        .clone();
    mgr.wait_for(&id, TransferState::Conflict).await.unwrap();
    mgr.resolve(&id, ConflictChoice::Rename).unwrap();
    assert_eq!(wait_done(&mgr, &id).await.state, TransferState::Done);
    assert_eq!(
        std::fs::read(dl.path().join("x (1).txt")).unwrap(),
        b"version three"
    );
    assert_eq!(std::fs::read(dl.path().join("x.txt")).unwrap(), b"local");
    let id = mgr
        .download(sftp.clone(), vec![remote.clone()], dl.path().into())
        .unwrap()[0]
        .clone();
    mgr.wait_for(&id, TransferState::Conflict).await.unwrap();
    mgr.resolve(&id, ConflictChoice::Overwrite).unwrap();
    assert_eq!(wait_done(&mgr, &id).await.state, TransferState::Done);
    assert_eq!(
        std::fs::read(dl.path().join("x.txt")).unwrap(),
        b"version three"
    );
    // Cancel while waiting at the prompt.
    let id = mgr
        .download(sftp.clone(), vec![remote], dl.path().into())
        .unwrap()[0]
        .clone();
    mgr.wait_for(&id, TransferState::Conflict).await.unwrap();
    mgr.cancel(&id).unwrap();
    assert_eq!(wait_done(&mgr, &id).await.state, TransferState::Cancelled);

    sftp.remove(&base, true).await.unwrap();
    conn.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn stalled_shell_does_not_block_sftp_transfer() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let Some(conn) = target_conn(&env, dir.path()).await else {
        return;
    };
    // A shell that floods output while nobody reads it.
    let (shell, mut out) = conn.open_shell(80, 24).await.unwrap();
    shell
        .write(b"yes 0123456789abcdef0123456789abcdef0123456789abcdef\n")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;

    let sftp = conn.sftp().await.unwrap();
    let base = unique("termpeek-stall");
    sftp.mkdir(&base).await.unwrap();
    let local = tempfile::tempdir().unwrap();
    let data = pseudo_random(4_000_000, 9);
    let src = local.path().join("f.bin");
    std::fs::write(&src, &data).unwrap();
    let mgr = manager();
    let t0 = std::time::Instant::now();
    let id = mgr.upload(sftp.clone(), vec![src], base.clone()).unwrap()[0].clone();
    let st = tokio::time::timeout(Duration::from_secs(30), mgr.wait(&id))
        .await
        .expect("upload blocked by the stalled terminal")
        .unwrap();
    assert_eq!(st.state, TransferState::Done, "{st:?}");
    let dl = tempfile::tempdir().unwrap();
    let id = mgr
        .download(
            sftp.clone(),
            vec![format!("{base}/f.bin")],
            dl.path().into(),
        )
        .unwrap()[0]
        .clone();
    let st = tokio::time::timeout(Duration::from_secs(30), mgr.wait(&id))
        .await
        .expect("download blocked by the stalled terminal")
        .unwrap();
    assert_eq!(st.state, TransferState::Done, "{st:?}");
    assert_eq!(
        sha256_hex(&std::fs::read(dl.path().join("f.bin")).unwrap()),
        sha256_hex(&data)
    );
    eprintln!("transfers with a stalled terminal took {:?}", t0.elapsed());

    // The terminal fell behind, so old output was dropped with a marker.
    assert!(out.skipped_bytes() > 0);
    let mut saw_marker = false;
    for _ in 0..10_000 {
        match tokio::time::timeout(Duration::from_secs(5), out.recv()).await {
            Ok(Some(ShellEvent::Data(d))) => {
                if String::from_utf8_lossy(&d).contains("bytes of output skipped") {
                    saw_marker = true;
                    break;
                }
            }
            Ok(Some(_)) => {}
            _ => break,
        }
    }
    assert!(saw_marker);
    shell.write(&[3]).await.unwrap();
    let _ = shell.close().await;
    sftp.remove(&base, true).await.unwrap();
    conn.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn sftp_reopens_after_channel_dies() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let Some(conn) = target_conn(&env, dir.path()).await else {
        return;
    };
    let a = conn.sftp().await.unwrap();
    a.close();
    assert!(a.is_closed());
    let b = conn.sftp().await.unwrap();
    assert!(!Arc::ptr_eq(&a, &b));
    assert_eq!(b.canonicalize(".").await.unwrap(), "/home/tester");
    conn.disconnect().await.unwrap();
    assert!(conn.sftp().await.is_err());
}
