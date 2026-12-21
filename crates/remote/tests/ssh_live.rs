//! End-to-end over a real ssh connection. Ignored by default: it needs a
//! reachable test server. Set REMOTE_TEST_PORT, REMOTE_TEST_KEY (private key
//! path) and REMOTE_TEST_KNOWN (a scratch known_hosts file), then run
//! `cargo test -p remote --test ssh_live -- --ignored`.
use remote::{RemoteError, Session, Target};
use std::path::PathBuf;

#[tokio::test]
#[ignore = "needs a test ssh server, see the file header"]
async fn full_cycle_over_ssh() {
    let port = std::env::var("REMOTE_TEST_PORT").expect("REMOTE_TEST_PORT");
    let key = std::env::var("REMOTE_TEST_KEY").expect("REMOTE_TEST_KEY");
    let known = std::env::var("REMOTE_TEST_KNOWN").expect("REMOTE_TEST_KNOWN");
    let user = std::env::var("USER").expect("USER");
    let work =
        PathBuf::from(std::env::var("REMOTE_TEST_DIR").expect("REMOTE_TEST_DIR")).join("cycle");
    std::fs::create_dir_all(&work).unwrap();
    let control = std::env::temp_dir().join(format!("sennit-ssh-live-{}", std::process::id()));
    std::fs::create_dir_all(&control).unwrap();

    let target = Target::parse(&format!("{user}@127.0.0.1:{port}")).unwrap();
    let s = Session::new(target.clone(), control.clone()).with_ssh_args(
        [
            "-o",
            "StrictHostKeyChecking=no",
            "-o",
            &format!("UserKnownHostsFile={known}"),
            "-o",
            &format!("IdentityFile={key}"),
            "-o",
            "IdentitiesOnly=yes",
        ]
        .map(String::from)
        .to_vec(),
    );

    assert!(!s.is_connected().await, "nothing connected yet");
    // The server's login shell may be fish: scripts must still run (they go through `sh -s`).
    let home = s.home().await.unwrap();
    assert!(home.starts_with('/'));
    assert!(
        s.is_connected().await,
        "the first command leaves a master running"
    );
    let d = work.to_string_lossy().into_owned();
    s.create_dir(&format!("{d}/it's a dir")).await.unwrap();
    let f = format!("{d}/it's a dir/note.txt");
    s.create_file(&f).await.unwrap();
    assert_eq!(s.create_file(&f).await, Err(RemoteError::Exists));
    let (_, stamp) = s.read_file(&f, 1000).await.unwrap();
    let stamp = s
        .write_file(&f, "héllo wörld\nline 2\n".as_bytes(), Some(&stamp))
        .await
        .unwrap();
    let (data, again) = s.read_file(&f, 1000).await.unwrap();
    assert_eq!(String::from_utf8(data).unwrap(), "héllo wörld\nline 2\n");
    assert_eq!(stamp, again);
    // Change it behind our back, then a stale save must be refused.
    std::fs::write(&f, "changed elsewhere!!").unwrap();
    assert_eq!(
        s.write_file(&f, b"mine", Some(&stamp)).await,
        Err(RemoteError::Conflict)
    );
    std::fs::write(&f, "alpha\nneedle here\n").unwrap();
    let (hits, cut) = s
        .search(&d, "NEEDLE", Default::default(), 10)
        .await
        .unwrap();
    assert!(!cut && hits.len() == 1 && hits[0].line == 1, "{hits:?}");
    let list = s.list_dir(&format!("{d}/it's a dir")).await.unwrap();
    assert_eq!(list.len(), 1);
    s.rename(&f, &format!("{d}/it's a dir/renamed.txt"))
        .await
        .unwrap();
    s.delete(&format!("{d}/it's a dir")).await.unwrap();
    assert!(!work.join("it's a dir").exists());
    let err = s.resolve_dir("/nonexistent/x").await.unwrap_err();
    assert!(err.to_string().contains("no such folder"), "{err}");
    // A server that needs a login we cannot give non-interactively reports NotConnected.
    let bad = Session::new(
        Target::parse(&format!("{user}@127.0.0.1:1")).unwrap(),
        control,
    );
    assert!(matches!(
        bad.home().await,
        Err(RemoteError::NotConnected(_))
    ));
    s.disconnect().await.unwrap();
    assert!(!s.is_connected().await, "disconnected");
    s.disconnect().await.unwrap(); // closing twice is fine
                                   // A host that logs in without prompts recovers by itself on the next operation.
    assert!(s.home().await.is_ok(), "reconnects on its own");
    assert!(s.is_connected().await);
    assert_eq!(s.check().await, remote::Check::Ready);
    s.disconnect().await.unwrap();
    let _ = std::fs::remove_dir_all(&work);
}

/// Needs `sshfs` and a test server with the sftp subsystem enabled (same env as above).
#[tokio::test]
#[ignore = "needs sshfs and a test ssh server, see the file header"]
async fn mounts_a_remote_folder_with_sshfs() {
    if !remote::sshfs_available() {
        eprintln!("sshfs is not installed: skipping");
        return;
    }
    let port = std::env::var("REMOTE_TEST_PORT").expect("REMOTE_TEST_PORT");
    let key = std::env::var("REMOTE_TEST_KEY").expect("REMOTE_TEST_KEY");
    let known = std::env::var("REMOTE_TEST_KNOWN").expect("REMOTE_TEST_KNOWN");
    let user = std::env::var("USER").expect("USER");
    let work =
        PathBuf::from(std::env::var("REMOTE_TEST_DIR").expect("REMOTE_TEST_DIR")).join("mount");
    let data = std::env::temp_dir().join(format!("sennit-mount-live-{}", std::process::id()));
    let control = data.join("ssh-control");
    std::fs::create_dir_all(&control).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("hello.txt"), "from the server\n").unwrap();

    let s = Session::new(
        Target::parse(&format!("{user}@127.0.0.1:{port}")).unwrap(),
        control,
    )
    .with_ssh_args(
        [
            "-o",
            "StrictHostKeyChecking=no",
            "-o",
            &format!("UserKnownHostsFile={known}"),
            "-o",
            &format!("IdentityFile={key}"),
            "-o",
            "IdentitiesOnly=yes",
        ]
        .map(String::from)
        .to_vec(),
    );
    let root = work.to_string_lossy().into_owned();
    let mp = s.mount_point(&data, &root);
    s.mount(&root, &mp).await.unwrap();
    assert!(remote::is_mounted(&mp));
    // Reads see the server's files; writes through the mount land on the server.
    assert_eq!(
        std::fs::read_to_string(mp.join("hello.txt")).unwrap(),
        "from the server\n"
    );
    std::fs::write(mp.join("agent.txt"), "written by the agent\n").unwrap();
    let (data_back, _) = s
        .read_file(&format!("{root}/agent.txt"), 1000)
        .await
        .unwrap();
    assert_eq!(data_back, b"written by the agent\n");
    // Mounting again replaces the mount instead of stacking.
    s.mount(&root, &mp).await.unwrap();
    remote::unmount(&mp);
    assert!(!remote::is_mounted(&mp));
    s.disconnect().await.unwrap();
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir_all(&data);
}
