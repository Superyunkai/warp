use super::*;
use std::fs;

#[tokio::test]
#[ignore = "requires a disposable SSH ControlMaster and writable SFTP home"]
async fn multiplexed_session() -> Result<()> {
    let socket = std::env::var_os("WARP_TEST_SSH_SOCKET").context("Set WARP_TEST_SSH_SOCKET")?;
    let client = Client::connect(&Target::Socket(socket.into())).await?;
    let (home, _) = client.list(".").await?;
    let file = child_path(&home, &format!("warp-test-{}", Uuid::new_v4()))?;
    client.save_text(&file, None, "test").await?;
    let text = client.text(&file).await;
    client.remove(&file, false).await?;
    assert_eq!(text?, "test");
    Ok(())
}

#[test]
fn host_changes_persist_without_clobbering_another_window() -> Result<()> {
    use library::{Library, Profile};
    let root = tempfile::tempdir()?;
    let path = root.path().join("hosts.json");
    let empty = Library::load(&path)?;
    let mut library = empty.clone();
    library.dual_pane = true;
    library.open_on_start = true;
    library.commands.push(library::Snippet {
        id: Uuid::new_v4(),
        name: "List".into(),
        command: "ls {{arg}}".into(),
        group: "Tools".into(),
        favorite: true,
        host: "me@dev".into(),
    });
    library.hosts.push(Profile {
        id: Uuid::new_v4(),
        name: "Dev".into(),
        address: "me@dev".into(),
        port: Some(2222),
        group: "Test".into(),
        favorite: true,
    });
    library.save(&path, &empty)?;
    assert_eq!(Library::load(&path)?.hosts[0].ssh()?, "ssh -p 2222 me@dev");
    assert!(empty.save(&path, &empty).is_err());
    let mut malicious = library.clone();
    malicious.hosts[0].address = "-oProxyCommand=evil".into();
    assert!(malicious.hosts[0].ssh().is_err());
    assert!(malicious.save(&path, &library).is_err());
    assert_eq!(Library::load(&path)?, library);
    Ok(())
}

#[test]
fn remote_entries_cannot_escape_local_destination() {
    assert!(child_path("/", "..").is_err());
    assert!(child_path("/tmp", "../escape").is_err());
    assert!(child_path("/tmp", "C:\\escape").is_err());
    assert_eq!(child_path("/", "a b.txt").unwrap(), "/a b.txt");
}

#[tokio::test]
#[ignore = "requires OpenSSH sftp-server"]
async fn openssh_file_lifecycle() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut server = Command::new(
        std::env::var_os("SFTP_SERVER").unwrap_or_else(|| "/usr/libexec/sftp-server".into()),
    );
    server.current_dir(root.path());
    let client = Client::start(server).await?;
    client.mkdir("folder").await?;
    client.save_text("folder/config", None, "one").await?;
    client
        .save_text("folder/config", Some("one"), "two")
        .await?;
    assert!(
        client
            .save_text("folder/config", Some("one"), "conflict")
            .await
            .is_err()
    );
    assert_eq!(client.text("folder/config").await?, "two");
    client.remove("folder/config", false).await?;
    let (path, entries) = client.list(".").await?;
    assert_eq!(entries[0].name, "folder");
    assert!(entries[0].directory);
    let local = root.path().join("local");
    let bytes = vec![42; 400_000];
    fs::write(&local, &bytes)?;
    let remote = child_path(&path, "test 文件")?;
    client
        .transfer(&local, &remote, true, CancellationToken::new(), |_, _| {})
        .await?;
    client.rename(&remote, "folder/renamed").await?;
    let downloaded = root.path().join("copy");
    client
        .transfer(
            &downloaded,
            "folder/renamed",
            false,
            CancellationToken::new(),
            |_, _| {},
        )
        .await?;
    assert_eq!(fs::read(&downloaded)?, bytes);
    fs::write(&local, "keep")?;
    assert!(
        client
            .transfer(
                &local,
                "folder/renamed",
                false,
                CancellationToken::new(),
                |_, _| {}
            )
            .await
            .is_err()
    );
    assert_eq!(fs::read(&local)?, b"keep");
    assert!(
        client
            .transfer(
                &local,
                "folder/renamed",
                true,
                CancellationToken::new(),
                |_, _| {}
            )
            .await
            .is_err()
    );
    assert_eq!(fs::read(root.path().join("folder/renamed"))?, bytes);
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(
        client
            .transfer(&local, "folder/cancelled", true, cancel, |_, _| {})
            .await
            .is_err()
    );
    client.remove("folder/renamed", false).await?;
    client.remove("folder", true).await?;
    assert_eq!(client.list(".").await?.1.len(), 2);
    Ok(())
}
