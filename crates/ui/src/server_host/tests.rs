use super::*;

#[core::prelude::v1::test]
fn text_is_replaced_only_where_it_is_clear() {
    let r = |t: &str, o: &str, n: &str, all| replaced(t, o, n, all);
    assert_eq!(r("a b a", "b", "c", false).unwrap(), "a c a");
    assert!(r("a b a", "a", "c", false).unwrap_err().contains("2 times"));
    assert_eq!(r("a b a", "a", "c", true).unwrap(), "c b c");
    assert!(r("a", "x", "y", false).is_err() && r("a", "", "y", false).is_err());
    assert!(r("a", "a", "a", false).is_err());
    // Claude writes plain line ends; the file keeps its own.
    let dos = r("one\r\ntwo\r\n", "one\ntwo", "1\n2\n3", false);
    assert_eq!(dos.unwrap(), "1\r\n2\r\n3\r\n");
}

#[core::prelude::v1::test]
fn a_change_can_be_taken_back() {
    let old: String = (0..60).map(|i| format!("line {i}\n")).collect();
    let new = old
        .replace("line 5\n", "LINE 5\nmore\n")
        .replace("line 50\n", "");
    let c = change("/srv/a", Some(&old), &new);
    assert!(!c.created && c.original.as_deref() == Some(old.as_str()));
    assert_eq!(c.hunks.len(), 2, "{:#?}", c.hunks);
    let back = c.hunks[0].revert_in(&new).unwrap();
    assert_eq!(c.hunks[1].revert_in(&back).unwrap(), old);

    let c = change("/srv/n", None, "x\ny\n");
    assert!(c.created && c.diff == ["+x", "+y"] && c.hunks.len() == 1);
}

#[core::prelude::v1::test]
fn a_file_is_shown_in_parts() {
    assert_eq!(numbered("a\nb\n", 1, 10), "     1\ta\n     2\tb\n");
    let part = numbered("a\nb\nc\n", 2, 1);
    assert!(part.starts_with("     2\tb\n(there are 3 lines; read on with offset 3)"));
    assert_eq!(numbered("a\n", 5, 1), "(the file has only 1 lines)");
    let long = numbered(&"x".repeat(LINE + 5), 1, 1);
    assert!(long.ends_with("x…\n") && long.len() < LINE + 20);
}

fn host(session: Session, folder: &str, panes: Vec<(String, PathBuf)>) -> Host {
    Host {
        session: Arc::new(session),
        folder: folder.into(),
        path: String::new(),
        seen: Mutex::default(),
        turns: Semaphore::new(AT_ONCE),
        shells: Mutex::default(),
        panes: Arc::new(Mutex::new(panes)),
    }
}

fn nowhere() -> Session {
    let target = remote::Target::parse("nobody@127.0.0.1:1").unwrap();
    Session::new(target, remote::control_dir(&std::env::temp_dir()))
}

#[tokio::test]
async fn files_of_a_pane_are_here_and_nothing_else_is() {
    let d = std::env::temp_dir().join(format!("sennit-pane-files-{}", std::process::id()));
    std::fs::create_dir_all(d.join("lab")).unwrap();
    std::fs::write(d.join("lab/main.py"), "x = 1\n").unwrap();
    std::fs::write(d.join("secret"), "s").unwrap();
    let h = host(nowhere(), "/srv/app", vec![("lab".into(), d.join("lab"))]);
    let done = h.edit("pane:lab/main.py", "1", "2", false).await.unwrap();
    // It is no change on the server.
    assert!(done.change.is_none());
    assert_eq!(
        std::fs::read_to_string(d.join("lab/main.py")).unwrap(),
        "x = 2\n"
    );
    for bad in [
        "pane:lab/../secret",
        "pane:lab",
        "pane:other/main.py",
        "pane:lab//etc/passwd",
    ] {
        assert!(h.read(bad, 1, 10).await.is_err(), "{bad}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(d.join("secret"), d.join("lab/link")).unwrap();
        assert!(h.read("pane:lab/link", 1, 10).await.is_err());
        assert!(h.write("pane:lab/link", "x".into()).await.is_err());
    }
    std::fs::remove_dir_all(&d).unwrap();
}

#[tokio::test]
async fn without_a_connection_nothing_runs_here() {
    let ssh = std::process::Command::new("ssh").arg("-V").output();
    if ssh.is_err() {
        return;
    }
    let file = std::env::temp_dir().join(format!("sennit-ran-here-{}", std::process::id()));
    let h = host(nowhere(), "/", Vec::new());
    let command = format!("touch {}", file.display());
    let answer = h.run(command, Duration::from_secs(5)).await.unwrap_err();
    assert!(answer.starts_with(LOST), "{answer:?}");
    let answer = h.write(&file.to_string_lossy(), "x".into()).await;
    assert!(answer.unwrap_err().starts_with(LOST));
    assert!(!file.exists());
}

mod live;
